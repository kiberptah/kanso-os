//! Serialize lifecycle changes on one worker. GTK never waits for FFmpeg.
use crate::{
    capture::{Live, Timeline, Track},
    export::{self, Clip},
    sources::{Selection, Sources},
    Options,
};
use anyhow::{ensure, Result};
use std::{
    process::Command,
    thread,
    time::{Duration, Instant},
};

#[derive(Default)]
struct Session {
    selection: Selection,
    options: Options,
    buffer_mic: bool,
    replay: bool,
    live: Option<Live>,
    timeline: Timeline,
    paused: bool,
    _inhibitor: Inhibitor,
}
impl Session {
    fn hold(&mut self) {
        if let Some(live) = self.live.take() {
            self.timeline.append(live.finish(), self.replay)
        }
    }
    fn resume(&mut self) -> Result<()> {
        if !self.paused && self.live.is_none() {
            self.live = Some(Live::start(
                &self.selection,
                &self.options,
                self.replay,
                self.buffer_mic,
            )?);
        }
        Ok(())
    }
    fn lost(&mut self) -> bool {
        if let Some(live) = self.live.as_mut().filter(|_| self.replay) {
            live.retry_idle_display(&self.selection, &self.options);
            self.timeline.expire(live.since.elapsed().as_secs_f64());
        }
        self.live.as_mut().is_some_and(Live::lost_video)
    }
    fn recording_state(&self) -> (u64, bool) {
        let secs = self.timeline.duration
            + self
                .live
                .as_ref()
                .map_or(0., |l| l.since.elapsed().as_secs_f64());
        (secs as u64, self.paused)
    }
}
#[derive(Default)]
struct Inhibitor(bool);
impl Drop for Inhibitor {
    fn drop(&mut self) {
        if self.0 {
            let _ = Command::new("kanso-notifications")
                .args(["uninhibit", "--id", "kanso-media"])
                .status();
        }
    }
}

pub enum Request {
    Open,
    Close,
    AutoReplay,
    Enable(bool),
    Disable,
    Record,
    Pause,
    QuickSave,
    Lock,
}
#[derive(Default, Clone)]
pub struct State {
    pub visible: bool,
    pub replay: bool,
    pub ended: Option<Selection>,
    pub recording_display: bool,
    pub recording: Option<(u64, bool)>,
    pub frozen: Timeline,
    pub fixed: Option<Selection>,
}
#[derive(Default)]
pub struct Engine {
    visible: bool,
    replay: Option<Session>,
    record: Option<Session>,
    held: Timeline,
    ended: Option<Selection>,
    failed_window: Option<(String, Instant)>,
}
pub type Job = (Timeline, Clip);
impl Engine {
    pub fn activity(&self) -> (Option<(u64, bool)>, bool) {
        (
            self.record.as_ref().map(Session::recording_state),
            self.replay.is_some(),
        )
    }
    pub fn state(&self) -> State {
        State {
            visible: self.visible,
            replay: self.replay.is_some(),
            ended: self.ended.clone(),
            recording_display: self
                .record
                .as_ref()
                .is_some_and(|r| r.options.record_desktop),
            recording: self.record.as_ref().map(Session::recording_state),
            frozen: if self.visible {
                self.held.clone()
            } else {
                Timeline::default()
            },
            fixed: self
                .replay
                .as_ref()
                .or(self.record.as_ref())
                .map(|s| s.selection.clone()),
        }
    }
    // Stop every producer before the overlay can appear on the display.
    // The encoders may still be flushing when GTK maps the window.
    pub fn prepare_open(&mut self) {
        for session in [&mut self.replay, &mut self.record].into_iter().flatten() {
            if let Some(live) = &mut session.live {
                live.stop_producers();
            }
        }
    }
    fn show(&mut self) {
        if let Some(r) = &mut self.replay {
            r.hold();
            self.held = r.timeline.clone();
        }
        if let Some(r) = &mut self.record {
            r.hold();
        }
        self.visible = true;
    }
    fn close(&mut self) -> Result<()> {
        self.visible = false;
        self.held = Timeline::default();
        self.ended = None;
        // Let the layer surface unmap before requesting any desktop frames.
        if self.replay.is_some() || self.record.is_some() {
            thread::sleep(Duration::from_millis(125));
        }
        let mut result = Ok(());
        if let Some(r) = &mut self.record {
            if let Err(e) = r.resume() {
                r.paused = true;
                result = Err(e);
            }
        }
        if let Some(r) = &mut self.replay {
            if let Err(e) = r.resume() {
                self.end_replay();
                return Err(e);
            }
        }
        result
    }
    fn end_replay(&mut self) {
        if let Some(mut s) = self.replay.take() {
            s.hold();
            self.held = std::mem::take(&mut s.timeline);
            self.failed_window = s
                .selection
                .window
                .as_ref()
                .map(|w| (w.id.clone(), Instant::now()));
            self.ended = Some(s.selection.clone());
        }
    }
    fn stop_record(&mut self) -> Option<Job> {
        let mut r = self.record.take()?;
        r.hold();
        Some((std::mem::take(&mut r.timeline), Clip::new(&r.options, true)))
    }
    pub fn check_sources(&mut self) -> (bool, Option<Job>) {
        let mut lost = false;
        if self
            .replay
            .as_mut()
            .is_some_and(|r| !self.visible && (r.live.is_none() || r.lost()))
        {
            self.end_replay();
            lost = true;
        }
        if self.record.as_mut().is_some_and(Session::lost) {
            return (true, self.stop_record());
        }
        (lost, None)
    }
    pub fn handle(
        &mut self,
        cmd: Request,
        options: Options,
        selection: Selection,
    ) -> Result<Option<Job>> {
        // While the overlay is visible all producers are held. Apply voice
        // consent before any action that can resume a replay producer.
        if self.visible {
            if let Some(r) = &mut self.replay {
                r.buffer_mic = options.mic;
            }
        }
        match cmd {
            Request::Open => self.show(),
            Request::Close => self.close()?,
            Request::AutoReplay => {
                // Discovery can race an open, a manual selection or a source loss.
                if self.visible || self.record.is_some() {
                    return Ok(None);
                }
                // A window can stop delivering frames while its display is healthy.
                // Keep the display running and back off before trying that ID again.
                let mut selection = selection;
                if self.failed_window.as_ref().is_some_and(|(id, since)| {
                    since.elapsed() < Duration::from_secs(30)
                        && selection.window.as_ref().is_some_and(|w| w.id == *id)
                }) {
                    selection.window = None;
                    selection.stream = None;
                }
                if let Some(r) = &mut self.replay {
                    if r.selection.window.is_none()
                        && selection.window.is_some()
                        && r.selection.display == selection.display
                    {
                        // Login often precedes the first application. Preserve the
                        // desktop history while attaching the first real window.
                        r.hold();
                        r.timeline
                            .parts
                            .retain(|(track, _)| !matches!(track, Track::Window | Track::App));
                        r.selection = selection;
                        r.resume()?;
                    }
                } else if selection.display.is_some() {
                    let mut r = Session {
                        buffer_mic: options.mic,
                        selection,
                        options,
                        replay: true,
                        ..Session::default()
                    };
                    r.resume()?;
                    if let Some(previous) = self.ended.take() {
                        let mut history = std::mem::take(&mut self.held);
                        if previous.display == r.selection.display {
                            // Never concatenate two different applications.
                            if r.selection.window.is_some() {
                                history.parts.retain(|(track, _)| {
                                    !matches!(track, Track::Window | Track::App)
                                });
                            }
                            r.timeline = history;
                        }
                    }
                    self.replay = Some(r);
                }
            }
            Request::Enable(mic) => {
                ensure!(selection.display.is_some(), "Select a display in Settings");
                self.replay = Some(Session {
                    selection,
                    options,
                    replay: true,
                    buffer_mic: mic,
                    ..Session::default()
                });
                self.close()?;
            }
            Request::Disable => {
                self.replay = None;
                self.ended = None;
                self.held = Timeline::default();
            }
            Request::Lock => {
                self.failed_window = None;
                self.replay = None;
                self.ended = None;
                self.held = Timeline::default();
                self.visible = false;
                return Ok(self.stop_record());
            }
            Request::Record => {
                if self.record.is_some() {
                    return Ok(self.stop_record());
                }
                let selection = if self.visible {
                    selection
                } else if let Some(replay) = &self.replay {
                    replay.selection.clone()
                } else {
                    Sources::load()?.selected
                };
                ensure!(
                    if options.record_desktop {
                        selection.display.is_some()
                    } else {
                        selection.window.is_some()
                    },
                    "Choose the recording source in Media first"
                );
                let quiet = options.quiet
                    && Command::new("kanso-notifications")
                        .args([
                            "inhibit",
                            "--id",
                            "kanso-media",
                            "--reason",
                            "Recording video",
                        ])
                        .status()
                        .is_ok_and(|s| s.success());
                self.record = Some(Session {
                    selection,
                    options,
                    _inhibitor: Inhibitor(quiet),
                    ..Session::default()
                });
                self.close()?;
            }
            Request::Pause => {
                if let Some(r) = &mut self.record {
                    r.paused = !r.paused;
                    if r.paused {
                        r.hold()
                    } else {
                        self.close()?
                    }
                }
            }
            Request::QuickSave => {
                if let Some(r) = &mut self.replay {
                    r.hold();
                    let job = (r.timeline.clone(), Clip::new(&options, false));
                    if !self.visible {
                        // A failed restart is reported on the next source check.
                        // It must not prevent saving the already captured clip.
                        let _ = r.resume();
                    }
                    return Ok(Some(job));
                } else if self.ended.is_some() {
                    return Ok(Some((self.held.clone(), Clip::new(&options, false))));
                } else {
                    self.show();
                    ensure!(false, "Replay is not ready. Check Media settings → Replay.")
                }
            }
        }
        Ok(None)
    }
}
pub fn render((timeline, mut clip): Job) -> Result<String> {
    if !clip.recording {
        clip.from = clip
            .from
            .min(timeline.available(export::visual(clip.desktop)));
        ensure!(clip.from > clip.to, "No replay available for this source");
    }
    let (path, missing) = match timeline.movie(&clip) {
        Ok(result) => result,
        Err(error) if clip.recording && !timeline.parts.is_empty() => {
            let recovery = timeline.recover_recording();
            anyhow::bail!("Recording segments kept in {}. {error}", recovery.display())
        }
        Err(error) => return Err(error),
    };
    let warning = if missing {
        " · An audio source was unavailable"
    } else {
        ""
    };
    Ok(format!(
        "Saved {}{warning}",
        path.file_name().unwrap().to_string_lossy()
    ))
}
