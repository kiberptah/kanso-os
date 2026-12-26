//! Capture into separate, one-second, independently decodable streams.
//! A replay wraps on disk even if the UI stalls. Stopping the producers
//! flushes partial segments before readers take ownership of the files.
use crate::{export::videos, runtime, sources::Selection, Options, Sound};
use anyhow::{ensure, Context, Result};
use std::{
    fs,
    os::unix::{fs::PermissionsExt, process::ExitStatusExt},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

pub const PCM_RATE: u64 = 48000 * 2 * 2;
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Track {
    Window,
    Display,
    App,
    System,
    Mic,
}
impl Track {
    pub fn video(self) -> bool {
        matches!(self, Self::Window | Self::Display)
    }
}

#[derive(serde::Deserialize)]
struct Profile {
    format: [u32; 3],
    encoder: String,
}

pub struct Part {
    pub(super) format: Option<[u32; 3]>,
    pub owner: Option<String>,
    dir: Arc<Mutex<Option<TempDir>>>,
    pub path: PathBuf,
    pub start: f64,
    pub end: f64,
}
impl Drop for Part {
    fn drop(&mut self) {
        if self.dir.lock().unwrap().is_some() {
            let _ = fs::remove_file(&self.path);
        }
    }
}
#[derive(Clone, Default)]
pub struct Timeline {
    pub ended_at: Option<std::time::SystemTime>,
    pub filtered: bool,
    pub duration: f64,
    pub parts: Vec<(Track, Arc<Part>)>,
}
impl Timeline {
    // Only single-owner snapshots may leave the capture engine.
    pub fn select(&mut self, window: Option<&str>) {
        self.filtered = true;
        self.parts.retain(|(track, p)| {
            !matches!(track, Track::Window | Track::App)
                || (window.is_some() && p.owner.as_deref() == window)
        });
    }
    pub fn append(&mut self, mut next: Self, rolling: bool) {
        for (_, part) in &mut next.parts {
            let p = Arc::get_mut(part).expect("freshly finalized capture");
            p.start += self.duration;
            p.end += self.duration;
        }
        self.ended_at = next.ended_at;
        self.duration += next.duration;
        self.parts.extend(next.parts);
        if rolling {
            self.expire(0.);
        }
    }
    // The current producer owns the new segments until the next hold.
    // Age the previous segments without advancing the next append offset.
    pub fn expire(&mut self, elapsed: f64) {
        let cutoff = self.duration + elapsed - 60.;
        self.parts.retain(|(_, p)| p.end > cutoff);
    }
    pub fn has(&self, t: Track) -> bool {
        self.parts.iter().any(|(k, _)| *k == t)
    }
    // A closed window may stop producing frames before the display does.
    pub(super) fn end(&self, t: Track) -> Option<f64> {
        if self.filtered && t == Track::Window && self.has(t) {
            return Some(self.duration);
        }
        self.parts
            .iter()
            .rev()
            .find(|(k, _)| *k == t)
            .map(|(_, p)| p.end)
    }
    pub fn available(&self, t: Track) -> f64 {
        let Some(end) = self.end(t) else { return 0. };
        if self.filtered && t == Track::Window {
            return end.min(60.);
        }
        let mut earliest = end;
        for (_, p) in self.parts.iter().rev().filter(|(k, _)| *k == t) {
            if p.end + 0.15 < earliest {
                break;
            }
            earliest = earliest.min(p.start);
        }
        (end - earliest).min(60.)
    }
    #[cfg(test)]
    pub(super) fn fixture(entries: &[(Track, f64, f64)]) -> Self {
        let dir = Arc::new(Mutex::new(Some(tempfile::tempdir().unwrap())));
        let mut data = Self::default();
        for &(track, start, end) in entries {
            let path = dir
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .path()
                .join(data.parts.len().to_string());
            let file = fs::File::create(&path).unwrap();
            if track.video() {
                data.duration = data.duration.max(end);
            } else {
                file.set_len(((end - start) * PCM_RATE as f64).round() as u64)
                    .unwrap();
            }
            data.parts.push((
                track,
                Arc::new(Part {
                    format: None,
                    owner: None,
                    dir: dir.clone(),
                    path,
                    start,
                    end,
                }),
            ));
        }
        data
    }
}

pub fn source(mode: &str, id: &str, (w, h, fps): (u32, u32, u32), cursor: bool) -> Command {
    let mut c = Command::new("kanso-media-capture");
    c.args([mode, id, &w.to_string(), &h.to_string(), &fps.to_string()]);
    if cursor {
        c.arg("cursor");
    }
    c
}
fn video_source(mode: &str, id: &str, o: &Options, replay: bool) -> Command {
    let mut format = o.video(replay);
    if let Some(region) = &o.region {
        format = region.video(format, o.gif_quality);
    }
    let mut cmd = source(mode, id, format, mode == "output" && o.pointer);
    if let Some(region) = &o.region {
        cmd.env(
            "KANSO_MEDIA_CROP",
            region.bounds.map(|n| n.to_string()).join(","),
        );
        if region.gif {
            cmd.env("KANSO_MEDIA_RGB", "1");
        }
    }
    o.encoder.configure(&mut cmd);
    if o.power_saving {
        cmd.env("KANSO_MEDIA_POWER_SAVE", "1");
    }
    cmd
}

struct Pipe {
    owner: Option<String>,
    stream: Option<u32>,
    offset: f64,
    kind: Track,
    producer: Child,
    encoder: Option<Child>,
    dir: Option<TempDir>,
    profile: std::cell::OnceCell<Profile>,
}
impl Pipe {
    fn start(kind: Track, mut command: Command, rolling: bool) -> Result<Self> {
        let base = if rolling {
            let path = runtime()?.join("kanso-media");
            fs::create_dir_all(&path)?;
            path
        } else {
            videos()?
        };
        let dir = tempfile::Builder::new()
            .prefix(".kanso-media-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(base)?;

        // Video is encoded and segmented in the capture helper so no
        // uncompressed frame crosses a process boundary.
        if kind.video() {
            let producer = command
                .current_dir(dir.path())
                .env(
                    "KANSO_MEDIA_ENCODE",
                    if rolling { "replay" } else { "record" },
                )
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .spawn()?;
            return Ok(Self {
                owner: None,
                stream: None,
                offset: 0.,
                kind,
                producer,
                encoder: None,
                dir: Some(dir),
                profile: Default::default(),
            });
        }
        let mut encoder = Command::new("ffmpeg");
        encoder.current_dir(dir.path()).args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "s16le",
            "-ac",
            "2",
            "-ar",
            "48000",
            "-i",
            "pipe:0",
            "-c:a",
            "copy",
            "-f",
            "segment",
            "-segment_time",
            "1",
            "-reset_timestamps",
            "1",
            "-segment_list",
            "segments.csv",
        ]);
        if rolling {
            encoder.args(["-segment_wrap", "64", "-segment_list_size", "63"]);
        }
        encoder.args(["-segment_format", "s16le", "%09d.pcm"]);
        let mut producer = command
            .stdout(Stdio::piped())
            .stdin(Stdio::null())
            .spawn()?;
        let child = encoder.stdin(producer.stdout.take().unwrap()).spawn();
        let encoder = match child {
            Ok(c) => c,
            Err(e) => {
                let _ = producer.kill();
                let _ = producer.wait();
                return Err(e.into());
            }
        };
        Ok(Self {
            owner: None,
            stream: None,
            offset: 0.,
            kind,
            producer,
            encoder: Some(encoder),
            dir: Some(dir),
            profile: Default::default(),
        })
    }
    fn profile(&self) -> Option<&Profile> {
        if !self.kind.video() {
            return None;
        }
        if self.profile.get().is_none() {
            let bytes = fs::read(self.dir.as_ref()?.path().join("encoder.json")).ok()?;
            let _ = self.profile.set(serde_json::from_slice(&bytes).ok()?);
        }
        self.profile.get()
    }
    fn finish(&mut self, result: &mut Timeline) {
        let _ = self.producer.wait();
        let deadline = Instant::now() + Duration::from_secs(4);
        while self
            .encoder
            .as_mut()
            .is_some_and(|e| matches!(e.try_wait(), Ok(None)))
            && Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(8))
        }
        let format = self.profile().map(|p| p.format);
        let dir = Arc::new(Mutex::new(self.dir.take()));
        let base = dir.lock().unwrap().as_ref().unwrap().path().to_owned();
        let listing = fs::read_to_string(base.join("segments.csv")).unwrap_or_default();
        for line in listing.lines() {
            let mut fields = line.split(',');
            let Some(name) = fields.next() else { continue };
            let (Some(start), Some(end)) = (
                fields.next().and_then(|v| v.parse::<f64>().ok()),
                fields.next().and_then(|v| v.parse::<f64>().ok()),
            ) else {
                continue;
            };
            let path = base.join(name);
            if !name.contains('/') && end > start && path.is_file() {
                let (start, end) = (start + self.offset, end + self.offset);
                if self.kind.video() {
                    result.duration = result.duration.max(end);
                }
                result.parts.push((
                    self.kind,
                    Arc::new(Part {
                        format,
                        owner: self.owner.clone(),
                        dir: dir.clone(),
                        path,
                        start,
                        end,
                    }),
                ));
            }
        }
    }
}
impl Drop for Pipe {
    fn drop(&mut self) {
        for p in std::iter::once(&mut self.producer).chain(self.encoder.iter_mut()) {
            let _ = p.kill();
            let _ = p.wait();
        }
    }
}
pub struct Live {
    completed: Timeline,
    pipes: Vec<Pipe>,
    pub since: Instant,
}
impl Live {
    // Only read finalized segments. The current slot may still be growing.
    fn latest(&self, track: Track) -> Option<(&Pipe, PathBuf, f64, f64)> {
        let pipe = self.pipes.iter().find(|p| p.kind == track)?;
        let dir = pipe.dir.as_ref()?.path();
        let csv = fs::read_to_string(dir.join("segments.csv")).ok()?;
        let mut fields = csv.lines().last()?.split(',');
        let name = fields.next()?;
        let start: f64 = fields.next()?.parse().ok()?;
        let end: f64 = fields.next()?.parse().ok()?;
        if name.contains('/') || end <= start {
            return None;
        }
        Some((pipe, dir.join(name), start + pipe.offset, end + pipe.offset))
    }

    pub fn encoded_seconds(&self, track: Track) -> Option<f64> {
        self.latest(track).map(|(_, _, _, end)| end)
    }

    // A thumbnail must never own or delete a slot in the live ring. Copy
    // just its most recent sealed segment before passing it to the decoder.
    pub fn preview(&self, track: Track, window: Option<&str>) -> Option<Timeline> {
        let (pipe, source, start, end) = self.latest(track)?;
        if track == Track::Window && (window.is_none() || pipe.owner.as_deref() != window) {
            return None;
        }
        let dir = tempfile::tempdir_in(runtime().ok()?.join("kanso-media")).ok()?;
        let path = dir.path().join("preview.mkv");
        fs::copy(source, &path).ok()?;
        let part = Part {
            format: pipe.profile().map(|p| p.format),
            owner: pipe.owner.clone(),
            dir: Arc::new(Mutex::new(Some(dir))),
            path,
            start: 0.,
            end: end - start,
        };
        Some(Timeline {
            ended_at: None,
            filtered: true,
            duration: part.end,
            parts: vec![(track, Arc::new(part))],
        })
    }

    pub fn profiles(&self) -> Vec<String> {
        self.pipes
            .iter()
            .filter_map(|p| {
                let profile = p.profile()?;
                let [_, height, fps] = profile.format;
                Some(format!(
                    "{:?} · {} · {height}p {fps} fps",
                    p.kind, profile.encoder
                ))
            })
            .collect()
    }
    pub fn start(
        s: &Selection,
        o: &Options,
        replay: bool,
        buffer_mic: bool,
        overlay: bool,
    ) -> Result<Self> {
        let mut pipes = vec![];
        ensure!(
            replay || o.desktop || s.window.is_some(),
            "Choose a window first"
        );
        if replay || o.desktop {
            let display = s.display.as_deref().context("Choose a display first")?;
            let mut cmd = video_source("output", display, o, replay);
            ensure!(!overlay || s.clean_overlay, "Overlay exclusion unavailable");
            if s.clean_overlay {
                cmd.env("KANSO_MEDIA_CLEAN_OUTPUT", "overlay");
            } else if !replay && s.clean_output {
                cmd.env("KANSO_MEDIA_CLEAN_OUTPUT", "1");
            }
            pipes.push(Pipe::start(Track::Display, cmd, replay)?);
        }
        if replay || o.sound == Sound::System {
            pipes.push(Self::audio(
                Track::System,
                "@DEFAULT_MONITOR@",
                None,
                replay,
            )?);
        }
        if if replay { buffer_mic } else { o.mic } {
            pipes.push(Self::audio(Track::Mic, "@DEFAULT_SOURCE@", None, replay)?);
        }
        let mut live = Self {
            pipes,
            since: Instant::now(),
            completed: Timeline::default(),
        };
        live.follow(s, o, replay)?;
        // Initial producers share a segment origin. Process startup time
        // under load must not become a false gap at every resume.
        for pipe in &mut live.pipes {
            pipe.offset = 0.;
        }
        Ok(live)
    }
    fn audio(kind: Track, device: &str, monitor: Option<u32>, replay: bool) -> Result<Pipe> {
        let mut cmd = Command::new("parec");
        cmd.args([
            "--raw",
            "--format=s16le",
            "--rate=48000",
            "--channels=2",
            "--latency-msec=40",
            "--client-name=Kanso Media",
            "--device",
            device,
        ]);
        cmd.args([
            "--property=node.dont-fallback=true",
            "--property=node.dont-reconnect=true",
            "--property=node.dont-move=true",
        ]);
        if let Some(id) = monitor {
            cmd.arg(format!("--monitor-stream={id}"));
        }

        Pipe::start(kind, cmd, replay)
    }
    // Rotate only the changed inputs. The display and unaffected audio clocks
    // continue running across focus changes.
    pub fn follow(&mut self, s: &Selection, o: &Options, replay: bool) -> Result<()> {
        if replay {
            self.expire();
        }
        let window = s.window.as_ref().map(|w| w.id.as_str());
        let mut monitors = if replay || o.desktop {
            s.monitors.clone()
        } else {
            vec![]
        };
        if !replay && o.sound == Sound::Silent {
            monitors.clear();
        } else if let (Some(id), Some(stream)) = (window, s.stream) {
            monitors.retain(|(w, i)| w != id && *i != stream);
            monitors.insert(0, (id.to_owned(), stream));
            monitors.truncate(4);
        }
        let mut need_window = if o.region.is_some() { None } else { window };
        let mut i = 0;
        while i < self.pipes.len() {
            let p = &mut self.pipes[i];
            let keep = match p.kind {
                Track::Window
                    if p.owner.as_deref() == window
                        && matches!(p.producer.try_wait(), Ok(None)) =>
                {
                    need_window = None;
                    true
                }
                Track::Window => false,
                Track::App => {
                    if let Some(pos) = monitors
                        .iter()
                        .position(|(w, id)| Some(w) == p.owner.as_ref() && Some(*id) == p.stream)
                    {
                        monitors.remove(pos);
                        true
                    } else {
                        false
                    }
                }
                _ => true,
            };
            if keep {
                i += 1;
                continue;
            }
            let pipe = self.pipes.remove(i);
            let finished = Self {
                pipes: vec![pipe],
                since: self.since,
                completed: Timeline::default(),
            }
            .finish();
            self.completed.parts.extend(finished.parts);
        }
        if let Some(id) = need_window {
            let mut p = Pipe::start(Track::Window, video_source("window", id, o, replay), replay)?;
            p.owner = Some(id.to_owned());
            p.offset = self.since.elapsed().as_secs_f64();
            self.pipes.push(p);
        }
        for (owner, id) in monitors {
            let mut p = Self::audio(Track::App, "@DEFAULT_MONITOR@", Some(id), replay)?;
            p.owner = Some(owner);
            p.stream = Some(id);
            p.offset = self.since.elapsed().as_secs_f64();
            self.pipes.push(p);
        }
        Ok(())
    }
    pub fn expire(&mut self) {
        self.completed.expire(self.since.elapsed().as_secs_f64());
    }
    // A sleeping display may never damage its first frame. The native
    // helper disarms SIGALRM after that frame, so this particular exit
    // cannot discard any display frames. Keep the other producers alive.
    pub fn retry_idle_display(&mut self, selection: &Selection, options: &Options) {
        let Some(display) = selection.display.as_deref() else {
            return;
        };
        let Some(pipe) = self.pipes.iter_mut().find(|p| p.kind == Track::Display) else {
            return;
        };
        if matches!(pipe.producer.try_wait(),Ok(Some(status)) if status.signal()==Some(libc::SIGALRM))
        {
            let mut cmd = video_source("output", display, options, true);
            if selection.clean_overlay {
                cmd.env("KANSO_MEDIA_CLEAN_OUTPUT", "overlay");
            }
            if let Ok(mut next) = Pipe::start(Track::Display, cmd, true) {
                next.offset = self.since.elapsed().as_secs_f64();
                *pipe = next;
            }
        }
    }
    pub fn lost_video(&mut self, following: bool) -> bool {
        self.pipes
            .iter_mut()
            .filter(|p| p.kind.video() && (!following || p.kind != Track::Window))
            .any(|p| !matches!(p.producer.try_wait(), Ok(None)))
    }
    pub fn stop_producers(&mut self) {
        for p in &mut self.pipes {
            if matches!(p.producer.try_wait(), Ok(None)) {
                // The unreaped child owns this PID. Let it finish writing the last raw frame.
                unsafe {
                    libc::kill(p.producer.id() as i32, libc::SIGTERM);
                }
            }
        }
    }
    pub fn finish(mut self) -> Timeline {
        let ended_at = std::time::SystemTime::now();
        self.stop_producers();
        let deadline = Instant::now() + Duration::from_millis(400);
        for p in &mut self.pipes {
            while matches!(p.producer.try_wait(), Ok(None)) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(4));
            }
            let _ = p.producer.kill();
        }
        let mut timeline = self.completed;
        timeline.ended_at = Some(ended_at);
        for p in &mut self.pipes {
            p.finish(&mut timeline)
        }
        timeline
            .parts
            .sort_by(|a, b| a.1.start.total_cmp(&b.1.start));
        timeline.duration = timeline
            .parts
            .iter()
            .filter(|(t, _)| t.video())
            .map(|(_, p)| p.end)
            .fold(0., f64::max);
        timeline
    }
}

// Only manual recordings enter this path. Replays must always expire. Keep
// FFmpeg's segment lists alongside the media even if the disk is full.
impl Timeline {
    pub(super) fn recover_recording(self) -> PathBuf {
        let mut destination = PathBuf::new();
        let stamp = chrono::Local::now().format("%Y-%m-%d %H-%M-%S").to_string();
        // A simultaneous replay export may still own these parts. Transfer
        // each directory once and prevent later drops from unlinking it.
        for (track, part) in self.parts {
            if let Some(mut folder) = part.dir.lock().unwrap().take() {
                folder.disable_cleanup(true);
                let path = folder.path();
                let parent = path.parent().unwrap();
                let name = parent.join(format!("Recovered {stamp} {track:?}"));
                destination = if kanso_files::move_to_new_name(path, &name).is_ok() {
                    parent.to_owned()
                } else {
                    path.to_owned()
                };
            }
        }
        destination
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    #[test]
    fn preserve_all_segments_after_a_recording_export_failure() {
        let base = tempfile::tempdir().unwrap();
        let dir = Arc::new(Mutex::new(Some(tempfile::tempdir_in(base.path()).unwrap())));
        let mut timeline = Timeline::default();
        for name in ["0.mkv", "1.mkv"] {
            let path = dir.lock().unwrap().as_ref().unwrap().path().join(name);
            fs::write(&path, name).unwrap();
            timeline.parts.push((
                Track::Window,
                Arc::new(Part {
                    format: None,
                    owner: None,
                    dir: dir.clone(),
                    path,
                    start: 0.,
                    end: 1.,
                }),
            ));
        }
        drop(dir);
        let snapshot = timeline.clone();
        assert_eq!(timeline.recover_recording(), base.path());
        drop(snapshot);
        let saved = fs::read_dir(base.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert!(saved.join("0.mkv").is_file() && saved.join("1.mkv").is_file());
    }
}
