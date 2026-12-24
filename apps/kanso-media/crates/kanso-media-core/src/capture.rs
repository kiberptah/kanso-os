//! Capture into separate, one-second, independently decodable streams.
//! A replay wraps on disk even if the UI stalls. Stopping the producers
//! flushes partial segments before readers take ownership of the files.
use crate::{export::videos, runtime, sources::Selection, Options, Sound};
use anyhow::{ensure, Context, Result};
use std::{
    fs,
    os::unix::process::ExitStatusExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::Arc,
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

pub struct Part {
    _dir: Arc<TempDir>,
    pub path: PathBuf,
    pub start: f64,
    pub end: f64,
}
impl Drop for Part {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
#[derive(Clone, Default)]
pub struct Timeline {
    pub duration: f64,
    pub parts: Vec<(Track, Arc<Part>)>,
}
impl Timeline {
    pub fn append(&mut self, mut next: Self, rolling: bool) {
        for (_, part) in &mut next.parts {
            let p = Arc::get_mut(part).expect("freshly finalized capture");
            p.start += self.duration;
            p.end += self.duration;
        }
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
        self.parts
            .iter()
            .rev()
            .find(|(k, _)| *k == t)
            .map(|(_, p)| p.end)
    }
    pub fn available(&self, t: Track) -> f64 {
        let Some(end) = self.end(t) else { return 0. };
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
        let dir = Arc::new(tempfile::tempdir().unwrap());
        let mut data = Self::default();
        for &(track, start, end) in entries {
            let path = dir.path().join(data.parts.len().to_string());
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
                    _dir: dir.clone(),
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
struct Pipe {
    offset: f64,
    kind: Track,
    producer: Child,
    encoder: Child,
    dir: Arc<TempDir>,
}
impl Pipe {
    fn start(kind: Track, mut command: Command, o: &Options, rolling: bool) -> Result<Self> {
        let base = if rolling {
            let path = runtime()?.join("kanso-media");
            fs::create_dir_all(&path)?;
            path
        } else {
            videos()?
        };
        let dir = Arc::new(
            tempfile::Builder::new()
                .prefix(".kanso-media-")
                .tempdir_in(base)?,
        );
        let (w, h, fps) = o.video();
        let mut encoder = Command::new("ffmpeg");
        encoder.current_dir(dir.path()).args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-filter_threads",
            "2",
        ]);
        if kind.video() {
            encoder.args([
                "-f",
                "rawvideo",
                "-pixel_format",
                "bgra",
                "-video_size",
                &format!("{w}x{h}"),
                "-framerate",
                &fps.to_string(),
                "-i",
                "pipe:0",
                "-an",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-preset",
                "ultrafast",
                "-tune",
                "zerolatency",
                "-threads",
                "4",
                "-crf",
                "21",
                "-g",
                &fps.to_string(),
                "-sc_threshold",
                "0",
                "-maxrate",
                "18M",
                "-bufsize",
                "24M",
            ]);
        } else {
            encoder.args([
                "-f", "s16le", "-ac", "2", "-ar", "48000", "-i", "pipe:0", "-c:a", "copy",
            ]);
        }
        encoder.args([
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
        if kind.video() {
            encoder.arg("%09d.mkv");
        } else {
            encoder.args(["-segment_format", "s16le", "%09d.pcm"]);
        }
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
            offset: 0.,
            kind,
            producer,
            encoder,
            dir,
        })
    }
    fn finish(&mut self, result: &mut Timeline) {
        let _ = self.producer.wait();
        let deadline = Instant::now() + Duration::from_secs(4);
        while matches!(self.encoder.try_wait(), Ok(None)) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(8))
        }
        let listing = fs::read_to_string(self.dir.path().join("segments.csv")).unwrap_or_default();
        for line in listing.lines() {
            let mut fields = line.split(',');
            let Some(name) = fields.next() else { continue };
            let (Some(start), Some(end)) = (
                fields.next().and_then(|v| v.parse::<f64>().ok()),
                fields.next().and_then(|v| v.parse::<f64>().ok()),
            ) else {
                continue;
            };
            let path = self.dir.path().join(name);
            if !name.contains('/') && end > start && path.is_file() {
                let (start, end) = (start + self.offset, end + self.offset);
                if self.kind.video() {
                    result.duration = result.duration.max(end);
                }
                result.parts.push((
                    self.kind,
                    Arc::new(Part {
                        _dir: self.dir.clone(),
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
        for p in [&mut self.producer, &mut self.encoder] {
            let _ = p.kill();
            let _ = p.wait();
        }
    }
}
pub struct Live {
    pipes: Vec<Pipe>,
    pub since: Instant,
}
impl Live {
    pub fn start(s: &Selection, o: &Options, replay: bool, buffer_mic: bool) -> Result<Self> {
        let mut pipes = vec![];
        if replay || !o.record_desktop {
            if let Some(win) = &s.window {
                pipes.push(Pipe::start(
                    Track::Window,
                    source("window", &win.id, o.video(), false),
                    o,
                    replay,
                )?);
            } else {
                ensure!(replay, "Choose a window in capture settings first");
            }
        }
        if replay || o.record_desktop {
            let display = s.display.as_deref().context("Choose a display first")?;
            pipes.push(Pipe::start(
                Track::Display,
                source("output", display, o.video(), o.pointer),
                o,
                replay,
            )?);
        }
        let mut audio = |kind, device: &str, monitor: Option<u32>| -> Result<()> {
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
            pipes.push(Pipe::start(kind, cmd, o, replay)?);
            Ok(())
        };
        if replay || o.record_sound == Sound::System {
            audio(Track::System, "@DEFAULT_MONITOR@", None)?
        }
        if replay || o.record_sound == Sound::App {
            if let Some(id) = s.stream {
                audio(Track::App, "@DEFAULT_MONITOR@", Some(id))?
            }
        }
        if if replay { buffer_mic } else { o.record_mic } {
            audio(Track::Mic, "@DEFAULT_SOURCE@", None)?
        }
        Ok(Self {
            pipes,
            since: Instant::now(),
        })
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
            if let Ok(mut next) = Pipe::start(
                Track::Display,
                source("output", display, options.video(), options.pointer),
                options,
                true,
            ) {
                next.offset = self.since.elapsed().as_secs_f64();
                *pipe = next;
            }
        }
    }
    pub fn lost_video(&mut self) -> bool {
        self.pipes.iter_mut().filter(|p| p.kind.video()).any(|p| {
            !matches!(p.producer.try_wait(), Ok(None)) || !matches!(p.encoder.try_wait(), Ok(None))
        })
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
        self.stop_producers();
        let deadline = Instant::now() + Duration::from_millis(400);
        for p in &mut self.pipes {
            while matches!(p.producer.try_wait(), Ok(None)) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(4));
            }
            let _ = p.producer.kill();
        }
        let mut timeline = Timeline::default();
        for p in &mut self.pipes {
            p.finish(&mut timeline)
        }
        timeline
    }
}

// Only manual recordings enter this path. Replays must always expire. Keep
// FFmpeg's segment lists alongside the media even if the disk is full.
impl Timeline {
    pub(super) fn recover_recording(self) -> PathBuf {
        let mut destination = PathBuf::new();
        let stamp = chrono::Local::now().format("%Y-%m-%d %H-%M-%S").to_string();
        for (track, mut part) in self.parts {
            // A stopped recording belongs exclusively to its export job.
            let part = Arc::get_mut(&mut part).expect("exclusive recording export");
            part.path.clear();
            // All earlier segments in this directory have been released.
            if let Some(folder) = Arc::get_mut(&mut part._dir) {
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
        let dir = Arc::new(tempfile::tempdir_in(base.path()).unwrap());
        let mut timeline = Timeline::default();
        for name in ["0.mkv", "1.mkv"] {
            let path = dir.path().join(name);
            fs::write(&path, name).unwrap();
            timeline.parts.push((
                Track::Window,
                Arc::new(Part {
                    _dir: dir.clone(),
                    path,
                    start: 0.,
                    end: 1.,
                }),
            ));
        }
        drop(dir);
        assert_eq!(timeline.recover_recording(), base.path());
        let saved = fs::read_dir(base.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert!(saved.join("0.mkv").is_file() && saved.join("1.mkv").is_file());
    }
}
