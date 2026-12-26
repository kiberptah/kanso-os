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
    automatic: bool,
    origin: f64,
    started_at: Option<std::time::SystemTime>,
    live: Option<Live>,
    profiles: Vec<String>,
    timeline: Timeline,
    paused: bool,
    _inhibitor: Inhibitor,
}
impl Session {
    fn following(&self) -> bool {
        if self.replay {
            self.automatic
        } else {
            self.options.desktop
        }
    }
    fn snapshot(&self, previous: Option<&Session>) -> Timeline {
        let mut data = self.timeline.clone();
        if let Some(previous) = previous {
            data.parts
                .splice(..0, previous.timeline.parts.iter().cloned());
        }
        data.select(self.selection.window.as_ref().map(|w| w.id.as_str()));
        data.expire(0.);
        data
    }
    fn hold(&mut self) {
        if let Some(live) = self.live.take() {
            self.profiles = live.profiles();
            self.timeline.append(live.finish(), self.replay)
        }
    }
    fn resume(&mut self) -> Result<()> {
        self.start(false)
    }
    fn start(&mut self, overlay: bool) -> Result<()> {
        if !self.paused && self.live.is_none() {
            self.live = Some(Live::start(
                &self.selection,
                &self.options,
                self.replay,
                self.buffer_mic,
                overlay,
            )?);
        }
        Ok(())
    }
    fn lost(&mut self) -> bool {
        if let Some(live) = self.live.as_mut().filter(|_| self.replay) {
            live.expire();
            live.retry_idle_display(&self.selection, &self.options);
            self.timeline.expire(live.since.elapsed().as_secs_f64());
        }
        let following = self.following();
        self.live.as_mut().is_some_and(|l| l.lost_video(following))
    }
    fn recording_state(&self) -> (u64, bool) {
        let secs = self.timeline.duration - self.origin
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
    Focus,
    Restrict,
    Enable { automatic: bool },
    Disable,
    Record,
    Region(crate::region::Region),
    Pause,
    QuickSave,
    WatchReplay,
    Preview,
    HoldReplay,
    Lock,
}
#[derive(Default, Clone)]
pub struct State {
    pub visible: bool,
    pub replay: bool,
    pub ended: Option<Selection>,
    pub suppress_pin: bool,
    pub progress: Option<(f64, f64)>,
    pub suppress_indicator: bool,
    pub profiles: Vec<String>,
    pub region: Option<[i32; 4]>,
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
    pub fn suppress_indicator(&self) -> bool {
        self.record
            .as_ref()
            .is_some_and(|r| r.options.desktop && !r.selection.clean_output)
    }
    pub fn recording_state(&self) -> Option<(u64, bool)> {
        self.record.as_ref().map(Session::recording_state)
    }
    pub fn profiles(&self) -> Vec<String> {
        self.record
            .as_ref()
            .or(self.replay.as_ref())
            .map(|r| {
                r.live
                    .as_ref()
                    .map_or_else(|| r.profiles.clone(), Live::profiles)
            })
            .unwrap_or_default()
    }
    pub fn state(&self) -> State {
        State {
            visible: self.visible,
            profiles: self.profiles(),
            replay: self.replay.is_some(),
            ended: self.ended.clone(),
            suppress_pin: self
                .record
                .as_ref()
                .or(self.replay.as_ref())
                .is_some_and(|r| (r.replay || r.options.desktop) && !r.selection.clean_overlay),
            progress: self.replay_progress(),
            suppress_indicator: self.suppress_indicator(),
            region: self
                .record
                .as_ref()
                .and_then(|r| r.options.region.as_ref().map(|area| area.logical)),
            recording: self.record.as_ref().map(Session::recording_state),
            frozen: if self.visible {
                self.held.clone()
            } else {
                Timeline::default()
            },
            fixed: self
                .record
                .as_ref()
                .or(self.replay.as_ref())
                .map(|s| s.selection.clone()),
        }
    }
    // Only filtered replay can continue across the first overlay frame.
    // The encoders may still be flushing when GTK maps the window.
    pub fn prepare_open(&mut self) {
        for session in [&mut self.replay, &mut self.record].into_iter().flatten() {
            if session.replay && session.selection.clean_overlay {
                continue;
            }
            if let Some(live) = &mut session.live {
                live.stop_producers();
            }
        }
    }
    fn show(&mut self) {
        if let Some(r) = &mut self.replay {
            if !r.selection.clean_overlay {
                r.hold();
            }
            self.held = r.snapshot(None);
        }
        if let Some(r) = &mut self.record {
            r.hold();
            if self.replay.is_some() && r.options.region.is_none() {
                self.held = r.snapshot(self.replay.as_ref());
            }
        }
        if let Some(s) = &self.ended {
            self.held.select(s.window.as_ref().map(|w| w.id.as_str()));
        }
        self.visible = true;
    }
    fn watch_replay(&mut self) -> Result<()> {
        if self.visible && self.record.is_none() {
            if let Some(r) = self.replay.as_mut().filter(|r| r.selection.clean_overlay) {
                r.start(true)?;
            }
        }
        Ok(())
    }
    fn close(&mut self) -> Result<()> {
        self.visible = false;
        self.held = Timeline::default();
        self.ended = None;
        // Let the layer surface unmap before requesting any desktop frames.
        if self.replay.as_ref().is_some_and(|r| r.live.is_none()) || self.record.is_some() {
            thread::sleep(Duration::from_millis(125));
        }
        let mut result = Ok(());
        if let Some(r) = &mut self.record {
            if let Err(e) = r.resume() {
                r.paused = true;
                result = Err(e);
            }
        }
        if let Some(r) = self.replay.as_mut().filter(|_| self.record.is_none()) {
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
        if let Some(replay) = &mut self.replay {
            if r.options.region.is_none() {
                replay.timeline.duration = r.timeline.duration;
                replay.timeline.ended_at = r.timeline.ended_at;
                replay.timeline.parts.extend(
                    r.timeline
                        .parts
                        .iter()
                        .filter(|(_, p)| p.end > r.timeline.duration - 60.)
                        .cloned(),
                );
                replay.timeline.expire(0.);
            }
            self.held = Timeline::default();
            if !self.visible {
                let _ = replay.resume();
            }
        }
        r.timeline
            .select(r.selection.window.as_ref().map(|w| w.id.as_str()));
        if !r.options.desktop {
            r.timeline.parts.retain(|(t, _)| *t != Track::Display);
        }
        let mut clip = Clip::new(&r.options, true);
        clip.started_at = r.started_at;
        clip.from = r.timeline.duration - r.origin;
        Some((std::mem::take(&mut r.timeline), clip))
    }
    // Focus probes run off the UI thread. Never rotate a manually pinned
    // window or change the display selected at the start of the session.
    pub fn focus(&mut self, mut next: Selection) -> Result<()> {
        if self.visible {
            return Ok(());
        }
        if let Some(r) = self.record.as_mut().or(self.replay.as_mut()) {
            if !r.following() {
                if r.replay {
                    return Ok(());
                }
                // A pinned game may start or stop playback after recording
                // starts. Refresh its audio without switching its video.
                next.window.clone_from(&r.selection.window);
                next.stream = next.window.as_ref().and_then(|w| {
                    next.monitors
                        .iter()
                        .find(|(id, _)| id == &w.id)
                        .map(|(_, i)| *i)
                });
            }
            next.clean_output = r.selection.clean_output;
            next.clean_overlay = r.selection.clean_overlay;
            next.display.clone_from(&r.selection.display);
            if let Some(live) = &mut r.live {
                live.follow(&next, &r.options, r.replay)?;
            }
            r.selection = next;
        }
        Ok(())
    }
    fn refresh_target(&mut self) {
        if let Some(r) = self
            .record
            .as_mut()
            .or(self.replay.as_mut())
            .filter(|r| r.following())
        {
            let mut next = Sources::foreground().unwrap_or_default();
            next.clean_output = r.selection.clean_output;
            next.clean_overlay = r.selection.clean_overlay;
            next.display.clone_from(&r.selection.display);
            next.monitors.clone_from(&r.selection.monitors);
            next.stream = next.window.as_ref().and_then(|w| {
                next.monitors
                    .iter()
                    .find(|(id, _)| id == &w.id)
                    .map(|(_, i)| *i)
            });
            r.selection = next;
        }
    }
    pub fn preview(&self, desktop: bool) -> Option<Timeline> {
        if !self.visible {
            return None;
        }
        let r = self.replay.as_ref()?;
        r.live.as_ref()?.preview(
            export::visual(desktop),
            r.selection.window.as_ref().map(|w| w.id.as_str()),
        )
    }

    pub fn replay_progress(&self) -> Option<(f64, f64)> {
        if !self.visible {
            return None;
        }
        let r = self.replay.as_ref()?;
        let live = r.live.as_ref()?;
        let seconds = |track| {
            let base = self.held.available(track);
            let Some(encoded) = live.encoded_seconds(track) else {
                return base;
            };
            let prior = if track == Track::Window {
                r.timeline.duration
            } else {
                base
            };
            (prior + encoded).min(60.)
        };
        Some((seconds(Track::Display), seconds(Track::Window)))
    }

    pub fn check_sources(&mut self) -> (bool, Option<Job>) {
        let mut lost = false;
        if let (Some(replay), Some(record)) = (&mut self.replay, &self.record) {
            replay.timeline.expire(record.recording_state().0 as f64);
        }
        if self.replay.as_mut().is_some_and(|r| {
            self.record.is_none()
                && if r.live.is_none() {
                    !self.visible
                } else {
                    r.lost()
                }
        }) {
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
        mut options: Options,
        selection: Selection,
    ) -> Result<Option<Job>> {
        // Freeze the policy for the session, including pauses and focus changes.
        if matches!(
            cmd,
            Request::AutoReplay | Request::Enable { .. } | Request::Record | Request::Region(_)
        ) {
            options.power_saving = crate::encoding::on_battery();
        }
        // Apply voice consent before resuming either clean overlay capture
        // or the ordinary background replay producers.
        if self.visible {
            if let Some(r) = &mut self.replay {
                if matches!(cmd, Request::Close | Request::WatchReplay) {
                    let saving = crate::encoding::on_battery();
                    if r.buffer_mic != options.mic
                        || r.options.quality != options.quality
                        || r.options.encoder != options.encoder
                        || r.options.pointer != options.pointer
                        || r.options.power_saving != saving
                    {
                        r.hold();
                        self.held = r.snapshot(None);
                        r.buffer_mic = options.mic;
                        r.options.quality = options.quality;
                        r.options.encoder.clone_from(&options.encoder);
                        r.options.pointer = options.pointer;
                        r.options.power_saving = saving;
                    }
                }
            }
        }
        match cmd {
            Request::Open => {
                self.refresh_target();
                if let Some(r) = self
                    .replay
                    .as_mut()
                    .filter(|r| r.selection.clean_overlay && r.automatic)
                {
                    if let Some(live) = &mut r.live {
                        // Keep the display clock even if the foreground changed
                        // between the last background focus probe and Super+G.
                        if let Err(e) = live.follow(&r.selection, &r.options, true) {
                            eprintln!("Media foreground update: {e}");
                        }
                    }
                }
                self.show();
                self.watch_replay()?;
            }
            Request::Focus => self.focus(selection)?,
            Request::Restrict => {
                if let Some(r) = &mut self.record {
                    ensure!(
                        r.options.region.is_none(),
                        "Cannot change the selected region"
                    );
                    ensure!(self.visible, "Open Media to restrict a recording");
                    ensure!(
                        r.selection.window.is_some(),
                        "No unique window. Choose a window before restricting the recording."
                    );
                    // A recording started inside Media can already have live
                    // producers. Finalize them before removing desktop footage.
                    let running = r.live.is_some();
                    r.hold();
                    let id = r.selection.window.as_ref().map(|w| w.id.as_str());
                    r.options.desktop = false;
                    r.timeline.select(id);
                    r.timeline.parts.retain(|(t, _)| *t != Track::Display);
                    r.selection.monitors.clear();
                    self.held = if self.replay.is_some() {
                        r.snapshot(self.replay.as_ref())
                    } else {
                        Timeline::default()
                    };
                    if running {
                        r.start(true).inspect_err(|_| r.paused = true)?;
                    }
                }
            }
            Request::Preview => unreachable!("preview is read by the worker"),
            Request::WatchReplay => self.watch_replay()?,
            Request::HoldReplay => {
                if self.visible && self.record.is_none() {
                    if let Some(r) = &mut self.replay {
                        r.hold();
                        self.held = r.snapshot(None);
                    }
                }
            }
            Request::Close => self.close()?,
            Request::AutoReplay => {
                // Discovery can race an open, a manual selection or a source loss.
                if !options.replay_enabled || self.visible || self.record.is_some() {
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
                if self.replay.is_none() && selection.display.is_some() {
                    let mut r = Session {
                        automatic: true,
                        buffer_mic: options.mic,
                        selection,
                        options,
                        replay: true,
                        ..Session::default()
                    };
                    r.resume()?;
                    if let Some(previous) = self.ended.take() {
                        let history = std::mem::take(&mut self.held);
                        if previous.display == r.selection.display {
                            r.timeline = history;
                        }
                    }
                    self.replay = Some(r);
                }
            }
            Request::Enable { automatic } => {
                ensure!(selection.display.is_some(), "Select a display in Settings");
                self.replay = Some(Session {
                    automatic,
                    buffer_mic: options.mic,
                    selection,
                    options,
                    replay: true,
                    ..Session::default()
                });
                self.held = Timeline::default();
                self.ended = None;
                self.watch_replay()?;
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
            Request::Record | Request::Region(_) => {
                if let Request::Region(region) = cmd {
                    ensure!(
                        self.record.is_none() && !self.visible,
                        "Region recording cancelled"
                    );
                    options.desktop = true;
                    if region.gif {
                        options.mic = false;
                        options.sound = crate::Sound::Silent;
                    }
                    options.region = Some(region);
                }
                if self.record.is_some() {
                    let job = self.stop_record();
                    self.watch_replay()?;
                    return Ok(job);
                }
                if !self.visible {
                    self.refresh_target();
                }
                let selection = if let Some(region) = &options.region {
                    Selection {
                        display: Some(region.display.clone()),
                        ..selection
                    }
                } else if self.visible {
                    selection
                } else if let Some(replay) = &self.replay {
                    replay.selection.clone()
                } else {
                    Sources::load()?.selected
                };
                ensure!(
                    if options.desktop {
                        selection.display.is_some()
                    } else {
                        selection.window.is_some()
                    },
                    "Choose the recording source in Media first"
                );
                let keep_open = self.visible && !options.close_on_record;
                ensure!(!keep_open || !options.desktop || selection.clean_overlay,
                    "Cannot exclude Media from this display. Enable Close overlay when recording starts or record an app.");
                if let Some(r) = &mut self.replay {
                    r.hold();
                    // A crop cannot supply full-display replay. Start a fresh buffer on stop.
                    if options.region.is_some() {
                        r.timeline = Timeline::default();
                    }
                }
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
                let origin = self.replay.as_ref().map_or(0., |r| r.timeline.duration);
                let mut session = Session {
                    origin,
                    started_at: Some(std::time::SystemTime::now()),
                    timeline: Timeline {
                        duration: origin,
                        ..Timeline::default()
                    },
                    selection,
                    options,
                    _inhibitor: Inhibitor(quiet),
                    ..Session::default()
                };
                if keep_open {
                    if let Err(error) = session.start(true) {
                        self.watch_replay()?;
                        return Err(error);
                    }
                    self.record = Some(session);
                } else {
                    self.record = Some(session);
                    self.close()?;
                }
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
                ensure!(
                    !self
                        .record
                        .as_ref()
                        .is_some_and(|r| r.options.region.is_some()),
                    "Replay is paused during region recording"
                );
                if !self.visible {
                    self.refresh_target();
                }
                if let Some(replay) = &mut self.replay {
                    let (r, previous) = if let Some(r) = &mut self.record {
                        (r, Some(&*replay))
                    } else {
                        (replay, None)
                    };
                    let watching = self.visible && r.live.is_some();
                    r.hold();
                    let job = (r.snapshot(previous), Clip::new(&options, false));
                    if watching {
                        self.held = job.0.clone();
                        let _ = r.start(true);
                    } else if !self.visible {
                        // A failed restart is reported on the next source check.
                        // It must not prevent saving the already captured clip.
                        let _ = r.resume();
                    }
                    return Ok(Some(job));
                } else if self.ended.is_some() {
                    let mut data = self.held.clone();
                    data.select(
                        self.ended
                            .as_ref()
                            .and_then(|s| s.window.as_ref())
                            .map(|w| w.id.as_str()),
                    );
                    return Ok(Some((data, Clip::new(&options, false))));
                } else {
                    self.show();
                    ensure!(false, "Replay is not ready. Check Media settings → Replay.")
                }
            }
        }
        Ok(None)
    }
}
pub fn render((timeline, mut clip): Job) -> Result<export::Feedback> {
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
    let text = format!(
        "Saved {}{warning}",
        path.file_name().unwrap().to_string_lossy()
    );
    Ok(export::Feedback::saved(path, text))
}

#[cfg(test)]
mod indicator_tests {
    use super::*;

    #[test]
    fn only_unfiltered_desktop_recordings_hide_the_indicator() {
        let mut engine = Engine::default();
        let mut session = Session::default();
        session.options.desktop = true;
        engine.record = Some(session);
        assert!(engine.state().suppress_indicator);
        engine.record.as_mut().unwrap().selection.clean_output = true;
        assert!(!engine.state().suppress_indicator);
        let session = engine.record.as_mut().unwrap();
        session.selection.clean_output = false;
        session.options.desktop = false;
        assert!(!engine.state().suppress_indicator);
    }
}
