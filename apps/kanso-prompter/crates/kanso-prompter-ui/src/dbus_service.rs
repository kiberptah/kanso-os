use crate::dialog::{UiCommand, UiResponse};
use futures_util::StreamExt;
use kanso_prompter_core::blank_password::has_blank_password;
use kanso_prompter_core::protocol::{
    password_strength_score, PromptProperties, PromptQueue, PromptReply, PromptSessionKey,
    PromptType,
};
use kanso_prompter_core::secret_exchange::DhKeyPair;
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{oneshot, Mutex};
use zbus::fdo::{RequestNameFlags, RequestNameReply};
use zbus::message::Header;
use zbus::names::BusName;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue};
use zbus::{interface, Connection, MatchRule, MessageStream};

pub const PROMPTER_BUS_NAME: &str = "org.gnome.keyring.SystemPrompter";
pub const PROMPTER_OBJECT_PATH: &str = "/org/gnome/keyring/Prompter";
const PROMPTER_CALLBACK_IFACE: &str = "org.gnome.keyring.internal.Prompter.Callback";
const SECRET_SERVICE_NAME: &str = "org.freedesktop.secrets";
const SECRET_SERVICE_PATH: &str = "/org/freedesktop/secrets";
const SECRET_SERVICE_IFACE: &str = "org.freedesktop.Secret.Service";
const SECRET_COLLECTION_IFACE: &str = "org.freedesktop.Secret.Collection";
const SECRET_PROMPT_IFACE: &str = "org.freedesktop.Secret.Prompt";

struct ServiceState {
    queue: PromptQueue,
    active_silent_probe: bool,
    silent_arm_until: Option<Instant>,
    last_activity: Instant,
}

impl ServiceState {
    fn new() -> Self {
        Self {
            queue: PromptQueue::default(),
            active_silent_probe: false,
            silent_arm_until: None,
            last_activity: Instant::now(),
        }
    }

    fn touch(&mut self) {
        self.last_activity = Instant::now();
    }

    fn take_silent_arm(&mut self) -> bool {
        let Some(deadline) = self.silent_arm_until else {
            return false;
        };
        if Instant::now() <= deadline {
            self.silent_arm_until = None;
            true
        } else {
            self.silent_arm_until = None;
            false
        }
    }

    fn has_active_silent_arm(&self) -> bool {
        self.silent_arm_until
            .is_some_and(|deadline| Instant::now() <= deadline)
    }
}

#[derive(Clone)]
struct PrompterBackend {
    state: Arc<Mutex<ServiceState>>,
    ui_tx: Sender<UiCommand>,
}

impl PrompterBackend {
    fn new(ui_tx: Sender<UiCommand>) -> Self {
        Self {
            state: Arc::new(Mutex::new(ServiceState::new())),
            ui_tx,
        }
    }

    fn spawn_initial_ready(&self, connection: Connection, first_session: PromptSessionKey) {
        let state = Arc::clone(&self.state);
        tokio::spawn(async move {
            let mut current = Some(first_session);
            while let Some(session) = current {
                let empty_props: HashMap<String, OwnedValue> = HashMap::new();
                let res = call_prompt_ready(
                    &connection,
                    &session.sender,
                    &session.callback_path,
                    PromptReply::Ready,
                    empty_props,
                    "",
                )
                .await;

                if let Err(err) = res {
                    eprintln!(
                        "kanso-prompter: initial PromptReady failed for {} ({}): {err}",
                        session.callback_path, session.sender
                    );
                    let mut guard = state.lock().await;
                    let (_, was_active, next) =
                        guard.queue.remove(&session.sender, &session.callback_path);
                    if was_active {
                        guard.active_silent_probe = false;
                    }
                    guard.touch();
                    current = next;
                } else {
                    break;
                }
            }
        });
    }
}

#[interface(name = "org.gnome.keyring.internal.Prompter")]
impl PrompterBackend {
    #[zbus(name = "BeginPrompting")]
    async fn begin_prompting(
        &self,
        callback: ObjectPath<'_>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> zbus::fdo::Result<()> {
        let sender = sender_from_header(&header)?;
        let session = PromptSessionKey {
            sender,
            callback_path: callback.as_str().to_string(),
        };

        let became_active = {
            let mut guard = self.state.lock().await;
            guard.touch();
            guard.queue.enqueue(session.clone())
        };

        if became_active {
            self.spawn_initial_ready(connection.clone(), session);
        }

        Ok(())
    }

    #[zbus(name = "PerformPrompt")]
    async fn perform_prompt(
        &self,
        callback: ObjectPath<'_>,
        prompt_type: &str,
        properties: HashMap<String, OwnedValue>,
        exchange: &str,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> zbus::fdo::Result<()> {
        let sender = sender_from_header(&header)?;
        let cb_path = callback.as_str().to_string();
        let parsed_type = PromptType::parse(prompt_type).map_err(zbus::fdo::Error::InvalidArgs)?;
        let props = PromptProperties::from_dbus_map(&properties);
        let exchange_owned = exchange.to_string();
        let conn = connection.clone();

        enum Action {
            DismissSilent,
            RespondSilentBlank,
            ShowDialog,
            NotActive,
        }

        let action = {
            let mut guard = self.state.lock().await;
            guard.touch();
            let is_active = guard
                .queue
                .active()
                .is_some_and(|a| a.sender == sender && a.callback_path == cb_path);
            if !is_active {
                Action::NotActive
            } else if guard.active_silent_probe {
                // oo7-daemon sent a second PerformPrompt (e.g. incorrect password warning):
                // dismiss silently so an explicitly password-encrypted keyring stays locked
                // without flashing a window during login startup.
                Action::DismissSilent
            } else if props.is_silent_blank_unlock_candidate(parsed_type)
                && guard.take_silent_arm()
                && has_blank_password()
            {
                guard.active_silent_probe = true;
                Action::RespondSilentBlank
            } else {
                Action::ShowDialog
            }
        };

        match action {
            Action::NotActive => {
                return Err(zbus::fdo::Error::Failed(format!(
                    "callback '{cb_path}' is not the active prompt"
                )));
            }
            Action::DismissSilent => {
                tokio::spawn(async move {
                    let _ = call_prompt_ready(
                        &conn,
                        &sender,
                        &cb_path,
                        PromptReply::No,
                        HashMap::new(),
                        "",
                    )
                    .await;
                });
            }
            Action::RespondSilentBlank => {
                tokio::spawn(async move {
                    match build_password_exchange(&exchange_owned, b"") {
                        Ok(final_exchange) => {
                            let _ = call_prompt_ready(
                                &conn,
                                &sender,
                                &cb_path,
                                PromptReply::Yes,
                                HashMap::new(),
                                &final_exchange,
                            )
                            .await;
                        }
                        Err(err) => {
                            eprintln!("kanso-prompter: silent blank exchange failed: {err}");
                            let _ = call_prompt_ready(
                                &conn,
                                &sender,
                                &cb_path,
                                PromptReply::No,
                                HashMap::new(),
                                "",
                            )
                            .await;
                        }
                    }
                });
            }
            Action::ShowDialog => {
                let (response_tx, response_rx) = oneshot::channel();
                if self
                    .ui_tx
                    .send(UiCommand::ShowOrUpdate {
                        prompt_type: parsed_type,
                        properties: Box::new(props.clone()),
                        response_tx,
                    })
                    .is_err()
                {
                    tokio::spawn(async move {
                        let _ = call_prompt_ready(
                            &conn,
                            &sender,
                            &cb_path,
                            PromptReply::No,
                            HashMap::new(),
                            "",
                        )
                        .await;
                    });
                    return Ok(());
                }

                let state = Arc::clone(&self.state);
                tokio::spawn(async move {
                    let response = response_rx.await.unwrap_or(UiResponse::Cancelled);

                    // Only send PromptReady if this callback is still active
                    let still_active = {
                        let mut guard = state.lock().await;
                        guard.touch();
                        guard
                            .queue
                            .active()
                            .is_some_and(|a| a.sender == sender && a.callback_path == cb_path)
                    };
                    if !still_active {
                        return;
                    }

                    match response {
                        UiResponse::Cancelled => {
                            let _ = call_prompt_ready(
                                &conn,
                                &sender,
                                &cb_path,
                                PromptReply::No,
                                HashMap::new(),
                                "",
                            )
                            .await;
                        }
                        UiResponse::Accepted {
                            secret,
                            choice_chosen,
                        } => {
                            if parsed_type == PromptType::Password {
                                let pw_str = secret.as_ref().map(|s| s.as_str()).unwrap_or("");
                                let strength =
                                    props.password_new.then(|| password_strength_score(pw_str));
                                let reply_props = props.build_reply_map(choice_chosen, strength);
                                match build_password_exchange(&exchange_owned, pw_str.as_bytes()) {
                                    Ok(final_exchange) => {
                                        let _ = call_prompt_ready(
                                            &conn,
                                            &sender,
                                            &cb_path,
                                            PromptReply::Yes,
                                            reply_props,
                                            &final_exchange,
                                        )
                                        .await;
                                    }
                                    Err(err) => {
                                        eprintln!(
                                            "kanso-prompter: sx-aes-1 exchange failed: {err}"
                                        );
                                        let _ = call_prompt_ready(
                                            &conn,
                                            &sender,
                                            &cb_path,
                                            PromptReply::No,
                                            HashMap::new(),
                                            "",
                                        )
                                        .await;
                                    }
                                }
                            } else {
                                let reply_props = props.build_reply_map(choice_chosen, None);
                                let _ = call_prompt_ready(
                                    &conn,
                                    &sender,
                                    &cb_path,
                                    PromptReply::Yes,
                                    reply_props,
                                    "",
                                )
                                .await;
                            }
                        }
                    }
                });
            }
        }

        Ok(())
    }

    #[zbus(name = "StopPrompting")]
    async fn stop_prompting(
        &self,
        callback: ObjectPath<'_>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> zbus::fdo::Result<()> {
        let sender = sender_from_header(&header)?;
        let cb_path = callback.as_str().to_string();

        let (was_active, next) = {
            let mut guard = self.state.lock().await;
            guard.touch();
            let (_, was_active, next) = guard.queue.remove(&sender, &cb_path);
            if was_active {
                guard.active_silent_probe = false;
            }
            (was_active, next)
        };

        if was_active {
            let _ = self.ui_tx.send(UiCommand::Close);
        }

        let conn_done = connection.clone();
        tokio::spawn(async move {
            let _ = call_prompt_done(&conn_done, &sender, &cb_path).await;
        });

        if let Some(next_session) = next {
            self.spawn_initial_ready(connection.clone(), next_session);
        }

        Ok(())
    }
}

#[derive(Clone)]
struct KansoControlInterface {
    state: Arc<Mutex<ServiceState>>,
}

#[interface(name = "org.kanso.Prompter")]
impl KansoControlInterface {
    /// Arm a single short-lived silent empty-password unlock probe.
    /// Only succeeds when the current OS user actually has a blank login password.
    #[zbus(name = "ArmSilentBlankUnlock")]
    async fn arm_silent_blank_unlock(&self, ttl_secs: u32) -> zbus::fdo::Result<bool> {
        if !has_blank_password() {
            return Ok(false);
        }
        let clamped = u64::from(ttl_secs.clamp(1, 15));
        let mut guard = self.state.lock().await;
        guard.touch();
        guard.silent_arm_until = Some(Instant::now() + Duration::from_secs(clamped));
        Ok(true)
    }
}

fn sender_from_header(header: &Header<'_>) -> zbus::fdo::Result<String> {
    header
        .sender()
        .map(|s| s.as_str().to_string())
        .ok_or_else(|| zbus::fdo::Error::Failed("missing D-Bus sender header".into()))
}

fn build_password_exchange(peer_exchange: &str, plaintext: &[u8]) -> Result<String, String> {
    let keypair = DhKeyPair::generate().map_err(|e| e.to_string())?;
    keypair
        .respond_with_secret(peer_exchange, plaintext)
        .map_err(|e| e.to_string())
}

async fn call_prompt_ready(
    connection: &Connection,
    destination: &str,
    callback_path: &str,
    reply: PromptReply,
    properties: HashMap<String, OwnedValue>,
    exchange: &str,
) -> zbus::Result<()> {
    let dest = BusName::try_from(destination)?;
    connection
        .call_method(
            Some(&dest),
            callback_path,
            Some(PROMPTER_CALLBACK_IFACE),
            "PromptReady",
            &(reply.as_str(), properties, exchange),
        )
        .await?;
    Ok(())
}

async fn call_prompt_done(
    connection: &Connection,
    destination: &str,
    callback_path: &str,
) -> zbus::Result<()> {
    let dest = BusName::try_from(destination)?;
    connection
        .call_method(
            Some(&dest),
            callback_path,
            Some(PROMPTER_CALLBACK_IFACE),
            "PromptDone",
            &(),
        )
        .await?;
    Ok(())
}

/// Runs the D-Bus service loop on a Tokio runtime until idle timeout or termination signal.
pub async fn run_dbus_service(
    ui_tx: Sender<UiCommand>,
    idle_timeout_secs: u64,
    replace: bool,
) -> Result<(), String> {
    let backend = PrompterBackend::new(ui_tx.clone());
    let control = KansoControlInterface {
        state: Arc::clone(&backend.state),
    };

    let connection = Connection::session()
        .await
        .map_err(|e| format!("failed to connect to D-Bus session bus: {e}"))?;

    connection
        .object_server()
        .at(PROMPTER_OBJECT_PATH, backend.clone())
        .await
        .map_err(|e| format!("failed to register {PROMPTER_OBJECT_PATH}: {e}"))?;

    connection
        .object_server()
        .at(PROMPTER_OBJECT_PATH, control)
        .await
        .map_err(|e| format!("failed to register org.kanso.Prompter: {e}"))?;

    let mut flags = RequestNameFlags::AllowReplacement | RequestNameFlags::DoNotQueue;
    if replace {
        flags |= RequestNameFlags::ReplaceExisting;
    }

    let reply = connection
        .request_name_with_flags(PROMPTER_BUS_NAME, flags)
        .await
        .map_err(|e| format!("failed to request bus name {PROMPTER_BUS_NAME}: {e}"))?;

    match reply {
        RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner => {}
        RequestNameReply::Exists | RequestNameReply::InQueue => {
            return Err(format!(
                "{PROMPTER_BUS_NAME} is already owned (pass --replace to take over)"
            ));
        }
    }

    // Clean up orphaned prompts if a client disconnects unexpectedly
    let disconnect_backend = backend.clone();
    let disconnect_conn = connection.clone();
    tokio::spawn(async move {
        let Ok(rule) = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender("org.freedesktop.DBus")
            .and_then(|b| b.interface("org.freedesktop.DBus"))
            .and_then(|b| b.member("NameOwnerChanged"))
            .and_then(|b| b.arg(2, ""))
            .map(|b| b.build())
        else {
            return;
        };

        let Ok(mut stream) = MessageStream::for_match_rule(rule, &disconnect_conn, None).await
        else {
            return;
        };

        while let Some(Ok(msg)) = stream.next().await {
            let Ok((name, old_owner, new_owner)) =
                msg.body().deserialize::<(String, String, String)>()
            else {
                continue;
            };
            if !new_owner.is_empty() || name != old_owner {
                continue;
            }
            let (was_active, next) = {
                let mut guard = disconnect_backend.state.lock().await;
                let (was_active, next) = guard.queue.remove_sender(&old_owner);
                if was_active {
                    guard.active_silent_probe = false;
                    guard.touch();
                }
                (was_active, next)
            };
            if was_active {
                let _ = disconnect_backend.ui_tx.send(UiCommand::Close);
            }
            if let Some(next_session) = next {
                disconnect_backend.spawn_initial_ready(disconnect_conn.clone(), next_session);
            }
        }
    });

    // Wait for SIGINT, SIGTERM, or idle timeout
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|e| format!("failed to install SIGTERM handler: {e}"))?;
    let mut idle_tick = tokio::time::interval(Duration::from_secs(1));
    idle_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            _ = sigterm.recv() => break,
            _ = idle_tick.tick(), if idle_timeout_secs > 0 => {
                let should_exit = {
                    let guard = backend.state.lock().await;
                    guard.queue.is_idle()
                        && !guard.has_active_silent_arm()
                        && guard.last_activity.elapsed() >= Duration::from_secs(idle_timeout_secs)
                };
                if should_exit {
                    break;
                }
            }
        }
    }

    let _ = ui_tx.send(UiCommand::Shutdown);
    Ok(())
}

/// One-shot session startup helper for users without a login password.
///
/// If the current user has a blank OS password and the default `oo7` collection
/// is locked, arms a silent blank-password unlock probe on `kanso-prompter` and
/// asks `oo7-daemon` to unlock the default collection. Brand-new or unencrypted
/// keyrings unlock silently with zero UI flash; explicitly password-encrypted
/// keyrings stay safely locked and dismiss without popping up a dialog.
pub async fn run_unlock_blank(dry_run: bool, timeout_ms: u64) -> Result<(), String> {
    if !has_blank_password() {
        if dry_run {
            println!("[DRY-RUN] skip blank-password unlock (account has a password)");
        }
        return Ok(());
    }

    if dry_run {
        println!(
            "[DRY-RUN] blank-password account detected; would check default Secret Service collection and silently unlock if unencrypted"
        );
        return Ok(());
    }

    let connection = Connection::session()
        .await
        .map_err(|e| format!("failed to connect to session bus: {e}"))?;

    // Wait briefly for oo7-daemon to own org.freedesktop.secrets on early login
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let default_path: OwnedObjectPath = loop {
        let reply = connection
            .call_method(
                Some(SECRET_SERVICE_NAME),
                SECRET_SERVICE_PATH,
                Some(SECRET_SERVICE_IFACE),
                "ReadAlias",
                &("default",),
            )
            .await;

        match reply {
            Ok(msg) => {
                let path: OwnedObjectPath = msg
                    .body()
                    .deserialize()
                    .map_err(|e| format!("failed to parse ReadAlias reply: {e}"))?;
                break path;
            }
            Err(_) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
            Err(err) => {
                eprintln!(
                    "kanso-prompter unlock-blank: org.freedesktop.secrets unavailable: {err}"
                );
                return Ok(());
            }
        }
    };

    if default_path.as_str() == "/" {
        return Ok(());
    }

    // Skip if already unlocked
    let locked_msg = connection
        .call_method(
            Some(SECRET_SERVICE_NAME),
            default_path.as_str(),
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(SECRET_COLLECTION_IFACE, "Locked"),
        )
        .await
        .map_err(|e| format!("failed to query Locked property: {e}"))?;
    let locked_val: OwnedValue = locked_msg
        .body()
        .deserialize()
        .map_err(|e| format!("failed to decode Locked property: {e}"))?;
    if bool::try_from(&locked_val).ok() == Some(false) {
        return Ok(());
    }

    // D-Bus-activate kanso-prompter and arm the one-shot silent blank unlock
    let arm_reply = connection
        .call_method(
            Some(PROMPTER_BUS_NAME),
            PROMPTER_OBJECT_PATH,
            Some("org.kanso.Prompter"),
            "ArmSilentBlankUnlock",
            &(10u32,),
        )
        .await;
    match arm_reply {
        Ok(msg) => {
            let armed: bool = msg.body().deserialize().unwrap_or(false);
            if !armed {
                return Ok(());
            }
        }
        Err(err) => {
            eprintln!("kanso-prompter unlock-blank: failed to arm silent unlock: {err}");
            return Ok(());
        }
    }

    // Request Unlock on the default collection
    let unlock_reply = connection
        .call_method(
            Some(SECRET_SERVICE_NAME),
            SECRET_SERVICE_PATH,
            Some(SECRET_SERVICE_IFACE),
            "Unlock",
            &(vec![default_path],),
        )
        .await
        .map_err(|e| format!("Unlock call failed: {e}"))?;

    let (_unlocked, prompt_path): (Vec<OwnedObjectPath>, OwnedObjectPath) = unlock_reply
        .body()
        .deserialize()
        .map_err(|e| format!("failed to parse Unlock reply: {e}"))?;

    if prompt_path.as_str() == "/" {
        return Ok(());
    }

    // Subscribe to Completed signal BEFORE invoking Prompt("")
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(SECRET_SERVICE_NAME)
        .and_then(|b| b.path(prompt_path.as_str()))
        .and_then(|b| b.interface(SECRET_PROMPT_IFACE))
        .and_then(|b| b.member("Completed"))
        .map(|b| b.build())
        .map_err(|e| format!("failed to build Completed match rule: {e}"))?;

    let mut completed_stream = MessageStream::for_match_rule(rule, &connection, None)
        .await
        .map_err(|e| format!("failed to subscribe to Prompt.Completed: {e}"))?;

    connection
        .call_method(
            Some(SECRET_SERVICE_NAME),
            prompt_path.as_str(),
            Some(SECRET_PROMPT_IFACE),
            "Prompt",
            &("",),
        )
        .await
        .map_err(|e| format!("Prompt() call failed: {e}"))?;

    // Wait cleanly for completion (unlocked or silently dismissed)
    let _ = tokio::time::timeout(Duration::from_secs(8), completed_stream.next()).await;
    Ok(())
}
