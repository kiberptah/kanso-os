//! Data models, D-Bus property unwrapping, validation, and serial queue state
//! for `org.gnome.keyring.internal.Prompter`.

use std::collections::{HashMap, VecDeque};
use zvariant::{OwnedValue, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptType {
    Confirm,
    Password,
}

impl PromptType {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "confirm" => Ok(Self::Confirm),
            "password" => Ok(Self::Password),
            other => Err(format!("unsupported prompt type '{other}'")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptReply {
    /// Initial handshake reply (`""`) telling the caller the prompter is ready
    /// to accept `PerformPrompt`.
    Ready,
    /// User confirmed / submitted password (`"yes"`).
    Yes,
    /// User cancelled / dismissed the dialog (`"no"`).
    No,
}

impl PromptReply {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "",
            Self::Yes => "yes",
            Self::No => "no",
        }
    }
}

/// Normalized properties received in `PerformPrompt(..., properties, ...)`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PromptProperties {
    pub title: Option<String>,
    pub message: Option<String>,
    pub description: Option<String>,
    pub warning: Option<String>,
    pub password_new: bool,
    pub choice_label: Option<String>,
    pub choice_chosen: bool,
    pub caller_window: Option<String>,
    pub continue_label: Option<String>,
    pub cancel_label: Option<String>,
}

impl PromptProperties {
    /// Parse a D-Bus `a{sv}` property map, tolerating both single-wrapped
    /// `Variant<T>` (oo7 / spec) and GCR's historical double-wrapped `Variant<Variant<T>>`.
    pub fn from_dbus_map(map: &HashMap<String, OwnedValue>) -> Self {
        Self {
            title: extract_string(map.get("title")),
            message: extract_string(map.get("message")),
            description: extract_string(map.get("description")),
            warning: extract_string(map.get("warning")).filter(|s| !s.is_empty()),
            password_new: extract_bool(map.get("password-new")).unwrap_or(false),
            choice_label: extract_string(map.get("choice-label")).filter(|s| !s.is_empty()),
            choice_chosen: extract_bool(map.get("choice-chosen")).unwrap_or(false),
            caller_window: extract_string(map.get("caller-window")).filter(|s| !s.is_empty()),
            continue_label: extract_string(map.get("continue-label")).filter(|s| !s.is_empty()),
            cancel_label: extract_string(map.get("cancel-label")).filter(|s| !s.is_empty()),
        }
    }

    pub fn effective_title(&self) -> &str {
        self.title
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("Authentication Required")
    }

    pub fn effective_continue_label(&self, prompt_type: PromptType) -> &str {
        if let Some(label) = self.continue_label.as_deref().filter(|s| !s.is_empty()) {
            return label;
        }
        match prompt_type {
            PromptType::Confirm => "Continue",
            PromptType::Password if self.password_new => "Continue",
            PromptType::Password => "Unlock",
        }
    }

    pub fn effective_cancel_label(&self) -> &str {
        self.cancel_label
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("Cancel")
    }

    /// Build the `a{sv}` response property map returned in `PromptReady("yes", ...)`.
    pub fn build_reply_map(
        &self,
        choice_chosen: bool,
        password_strength: Option<i32>,
    ) -> HashMap<String, OwnedValue> {
        let mut out = HashMap::new();
        if self.choice_label.is_some() {
            out.insert("choice-chosen".to_string(), OwnedValue::from(choice_chosen));
        }
        if let Some(strength) = password_strength {
            out.insert("password-strength".to_string(), OwnedValue::from(strength));
        }
        out
    }

    /// True if this prompt looks like an initial (non-retry) unlock of the Login
    /// keyring eligible for a one-shot silent blank-password probe.
    pub fn is_silent_blank_unlock_candidate(&self, prompt_type: PromptType) -> bool {
        prompt_type == PromptType::Password
            && !self.password_new
            && self.warning.is_none()
            && self.choice_label.is_none()
    }
}

fn unwrap_value<'a>(val: &'a Value<'a>) -> &'a Value<'a> {
    let mut cur = val;
    while let Value::Value(inner) = cur {
        cur = inner.as_ref();
    }
    cur
}

fn extract_string(owned: Option<&OwnedValue>) -> Option<String> {
    let val: &Value<'_> = owned?;
    match unwrap_value(val) {
        Value::Str(s) => Some(s.as_str().to_string()),
        _ => None,
    }
}

fn extract_bool(owned: Option<&OwnedValue>) -> Option<bool> {
    let val: &Value<'_> = owned?;
    match unwrap_value(val) {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}

/// Result of validating password fields before submission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasswordValidation {
    /// Ready to submit (optional subtle informational hint, e.g. blank password note).
    Valid { hint: Option<&'static str> },
    /// Cannot submit yet (only occurs when `password_new == true` and confirmation differs).
    Mismatch,
}

/// Evaluate whether the current password inputs can be submitted.
///
/// Empty passwords are intentionally allowed so users on blank-password accounts
/// (or users opting into unencrypted keyrings) are never blocked.
pub fn validate_password_input(
    prompt_type: PromptType,
    password_new: bool,
    password: &str,
    confirm: &str,
) -> PasswordValidation {
    if prompt_type != PromptType::Password {
        return PasswordValidation::Valid { hint: None };
    }
    if password_new {
        if password != confirm {
            return PasswordValidation::Mismatch;
        }
        if password.is_empty() {
            return PasswordValidation::Valid {
                hint: Some("Leaving the password blank stores secrets unencrypted."),
            };
        }
    }
    PasswordValidation::Valid { hint: None }
}

/// Lightweight 0..=4 password strength estimate for new-keyring prompts.
pub fn password_strength_score(password: &str) -> i32 {
    if password.is_empty() {
        return 0;
    }
    let len = password.chars().count();
    let has_lower = password.chars().any(|c| c.is_ascii_lowercase());
    let has_upper = password.chars().any(|c| c.is_ascii_uppercase());
    let has_digit = password.chars().any(|c| c.is_ascii_digit());
    let has_symbol = password.chars().any(|c| !c.is_alphanumeric());
    let classes = [has_lower, has_upper, has_digit, has_symbol]
        .into_iter()
        .filter(|&x| x)
        .count();

    match (len, classes) {
        (0..=5, _) => 1,
        (6..=9, 1) => 1,
        (6..=9, _) => 2,
        (10..=13, 1..=2) => 2,
        (10..=13, _) => 3,
        (_, 1..=2) => 3,
        _ => 4,
    }
}

/// Identity of a single prompting session requested via `BeginPrompting`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptSessionKey {
    pub sender: String,
    pub callback_path: String,
}

/// Serialized queue of `BeginPrompting` sessions (at most one active dialog at a time).
#[derive(Debug, Default)]
pub struct PromptQueue {
    active: Option<PromptSessionKey>,
    waiting: VecDeque<PromptSessionKey>,
}

impl PromptQueue {
    /// Register a new callback from `BeginPrompting`.
    /// Returns `true` if this session became active immediately (caller should send
    /// the initial `PromptReady("", {}, "")`), or `false` if it was queued behind
    /// an already-active prompt (or was already tracked).
    pub fn enqueue(&mut self, key: PromptSessionKey) -> bool {
        if self.active.as_ref() == Some(&key) || self.waiting.contains(&key) {
            return false;
        }
        if self.active.is_none() {
            self.active = Some(key);
            true
        } else {
            self.waiting.push_back(key);
            false
        }
    }

    pub fn active(&self) -> Option<&PromptSessionKey> {
        self.active.as_ref()
    }

    pub fn is_idle(&self) -> bool {
        self.active.is_none() && self.waiting.is_empty()
    }

    /// Remove a session on `StopPrompting`.
    /// Returns `(removed_session, was_active, next_activated_session)`.
    pub fn remove(
        &mut self,
        sender: &str,
        callback_path: &str,
    ) -> (Option<PromptSessionKey>, bool, Option<PromptSessionKey>) {
        if self
            .active
            .as_ref()
            .is_some_and(|k| k.sender == sender && k.callback_path == callback_path)
        {
            let removed = self.active.take();
            let next = self.waiting.pop_front();
            self.active = next.clone();
            return (removed, true, next);
        }

        if let Some(pos) = self
            .waiting
            .iter()
            .position(|k| k.sender == sender && k.callback_path == callback_path)
        {
            let removed = self.waiting.remove(pos);
            return (removed, false, None);
        }

        (None, false, None)
    }

    /// Purge all sessions belonging to a disconnected D-Bus unique sender.
    /// Returns `(was_active_removed, next_activated_session)`.
    pub fn remove_sender(&mut self, sender: &str) -> (bool, Option<PromptSessionKey>) {
        self.waiting.retain(|k| k.sender != sender);
        if self.active.as_ref().is_some_and(|k| k.sender == sender) {
            self.active = None;
            let next = self.waiting.pop_front();
            self.active = next.clone();
            (true, next)
        } else {
            (false, None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_and_double_wrapped_dbus_properties() {
        let mut map = HashMap::new();
        map.insert(
            "title".into(),
            OwnedValue::from(zvariant::Str::from("Unlock Keyring")),
        );
        map.insert(
            "message".into(),
            OwnedValue::try_from(Value::Value(Box::new(Value::from(
                "Authentication required",
            ))))
            .unwrap(),
        );
        map.insert(
            "password-new".into(),
            OwnedValue::try_from(Value::Value(Box::new(Value::Bool(true)))).unwrap(),
        );
        map.insert("choice-chosen".into(), OwnedValue::from(true));
        map.insert("warning".into(), OwnedValue::from(zvariant::Str::from("")));
        map.insert(
            "continue-label".into(),
            OwnedValue::from(zvariant::Str::from("Unlock")),
        );

        let props = PromptProperties::from_dbus_map(&map);
        assert_eq!(props.title.as_deref(), Some("Unlock Keyring"));
        assert_eq!(props.message.as_deref(), Some("Authentication required"));
        assert!(props.password_new);
        assert!(props.choice_chosen);
        assert_eq!(props.warning, None);
        assert_eq!(props.continue_label.as_deref(), Some("Unlock"));
    }

    #[test]
    fn allows_blank_passwords_and_catches_new_password_mismatch() {
        assert_eq!(
            validate_password_input(PromptType::Password, false, "", ""),
            PasswordValidation::Valid { hint: None }
        );
        assert_eq!(
            validate_password_input(PromptType::Password, true, "", ""),
            PasswordValidation::Valid {
                hint: Some("Leaving the password blank stores secrets unencrypted.")
            }
        );
        assert_eq!(
            validate_password_input(PromptType::Password, true, "abc", "xyz"),
            PasswordValidation::Mismatch
        );
        assert_eq!(
            validate_password_input(PromptType::Password, true, "secret123", "secret123"),
            PasswordValidation::Valid { hint: None }
        );
    }

    #[test]
    fn serializes_concurrent_prompts_and_handles_disconnect() {
        let mut q = PromptQueue::default();
        let a = PromptSessionKey {
            sender: ":1.10".into(),
            callback_path: "/org/gnome/keyring/Prompt/p1".into(),
        };
        let b = PromptSessionKey {
            sender: ":1.20".into(),
            callback_path: "/org/gnome/keyring/Prompt/p2".into(),
        };
        let c = PromptSessionKey {
            sender: ":1.10".into(),
            callback_path: "/org/gnome/keyring/Prompt/p3".into(),
        };

        assert!(q.enqueue(a.clone()));
        assert!(!q.enqueue(b.clone()));
        assert!(!q.enqueue(c.clone()));
        assert_eq!(q.active(), Some(&a));

        // Sender :1.10 disconnects: both active `a` and queued `c` drop, `b` activates
        let (was_active, next) = q.remove_sender(":1.10");
        assert!(was_active);
        assert_eq!(next, Some(b.clone()));
        assert_eq!(q.active(), Some(&b));

        // Stop `b` -> queue becomes idle
        let (removed, was_active, next) = q.remove(":1.20", "/org/gnome/keyring/Prompt/p2");
        assert_eq!(removed, Some(b));
        assert!(was_active);
        assert!(next.is_none());
        assert!(q.is_idle());
    }

    #[test]
    fn strength_score_scales_sensibly() {
        assert_eq!(password_strength_score(""), 0);
        assert_eq!(password_strength_score("1234"), 1);
        assert_eq!(password_strength_score("hello123"), 2);
        assert_eq!(password_strength_score("HelloWorld12"), 3);
        assert_eq!(password_strength_score("Correct!Horse99Battery"), 4);
    }
}
