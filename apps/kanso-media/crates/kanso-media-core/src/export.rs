//! Only the requested source and sound tracks enter an export. No hidden
//! alternate stream can be recovered from a saved clip.
use crate::{
    capture::{Timeline, Track, PCM_RATE},
    home,
    sources::Selection,
    Options, Sound,
};
use anyhow::{bail, ensure, Context, Result};
use chrono::Local;
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tempfile::NamedTempFile;

pub fn videos() -> Result<PathBuf> {
    let p = home().join("Videos/Captures");
    fs::create_dir_all(&p)?;
    Ok(p)
}
fn pictures() -> PathBuf {
    home()
        .join("Pictures/Screenshots")
        .join(Local::now().format("%Y-%m").to_string())
}
fn publish(f: NamedTempFile, prefix: &str, extension: &str) -> Result<PathBuf> {
    ensure!(f.as_file().metadata()?.len() > 0, "No captured data");
    let target = f.path().parent().unwrap().join(format!(
        "{} {}.{}",
        prefix,
        Local::now().format("%Y-%m-%d %H-%M-%S"),
        extension
    ));
    Ok(kanso_files::move_to_new_name(f.path(), &target)?)
}
fn ffmpeg() -> Command {
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-threads",
        "2",
        "-filter_threads",
        "2",
    ]);
    cmd
}
fn success(cmd: &mut Command) -> Result<Vec<u8>> {
    let output = cmd.output()?;
    ensure!(
        output.status.success(),
        "{} failed. {}",
        cmd.get_program().to_string_lossy(),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output.stdout)
}

pub fn visual(desktop: bool) -> Track {
    if desktop {
        Track::Display
    } else {
        Track::Window
    }
}
#[derive(Debug, PartialEq)]
enum Coverage {
    Absent,
    Partial,
    Complete,
}

impl Timeline {
    pub fn still(&self, desktop: bool, seconds_back: f64, small: bool) -> Result<Vec<u8>> {
        let track = visual(desktop);
        let end = self.end(track).context("No frame for this source")?;
        let at = (end - seconds_back.max(0.)).max(0.);
        let (_, part) = self
            .parts
            .iter()
            .rev()
            .find(|(t, p)| {
                *t == track
                    && p.start <= at
                    && (self.filtered && track == Track::Window || p.end + 0.15 >= at)
            })
            .context("No frame for this source")?;
        let offset = (at - part.start).min(part.end - part.start - 0.08).max(0.);
        let mut cmd = ffmpeg();
        // Seek after expanding timestamps. An input seek in a sparse
        // segment could otherwise pick a frame from after the requested time.
        let filter = if small {
            "fps=source_fps:round=up,scale=480:270"
        } else {
            "fps=source_fps:round=up"
        };
        cmd.arg("-i")
            .arg(&part.path)
            .args(["-vf", filter, "-ss", &offset.to_string()]);
        let bytes = success(cmd.args([
            "-frames:v",
            "1",
            "-c:v",
            "png",
            "-threads",
            "1",
            "-f",
            "image2pipe",
            "pipe:1",
        ]))?;
        ensure!(!bytes.is_empty(), "No frame available");
        Ok(bytes)
    }

    // Write to the corresponding sample offsets. Sparse holes are silence,
    // including when a microphone or application was absent for a time.
    fn pcm(
        &self,
        track: Track,
        origin: f64,
        start: f64,
        end: f64,
        file: &mut File,
    ) -> Result<Coverage> {
        // Keep the same origin as the first keyframe, but only count samples
        // inside the requested interval. A seek will remove the silent prefix.
        let sample = |t: f64| (t * (PCM_RATE / 4) as f64).round() as u64 * 4;
        let first = sample(start - origin);
        let stop = sample(end - origin);
        let mut covered_until = first;
        let mut largest_gap = 0;
        file.set_len(stop)?;
        for (_, part) in self
            .parts
            .iter()
            .filter(|(t, p)| *t == track && p.end > start && p.start < end)
        {
            let mut src = File::open(&part.path)?;
            let pos = part.start.max(start);
            src.seek(SeekFrom::Start(sample(pos - part.start)))?;
            let offset = sample(pos - origin);
            file.seek(SeekFrom::Start(offset))?;
            let length = sample(part.end.min(end) - origin) - offset;
            let copied = std::io::copy(&mut src.take(length), file)?;
            if copied > 0 {
                largest_gap = largest_gap.max(offset.saturating_sub(covered_until));
                covered_until = covered_until.max(offset + copied);
            }
        }
        // Independent encoders can start and flush a few frames apart.
        if covered_until == first {
            Ok(Coverage::Absent)
        } else if largest_gap.max(stop - covered_until) > sample(0.15) {
            Ok(Coverage::Partial)
        } else {
            Ok(Coverage::Complete)
        }
    }
    pub fn movie(&self, req: &Clip) -> Result<(PathBuf, bool)> {
        ensure!(
            req.from > req.to && req.to >= 0.,
            "Choose a valid time range"
        );
        let track = visual(req.desktop);
        let last = self.end(track).context(
            "No frames for this source. Select a captured window or explicitly include desktop.",
        )?;
        let (start, end) = ((last - req.from).max(0.), last - req.to);
        let dest = videos()?;
        let mut concat = NamedTempFile::new_in(&dest)?;
        let restricted = track == Track::Window && self.filtered;
        // Concat durations place the next safe frame at its original time.
        // CFR conversion repeats the preceding frame over each omitted span.
        let mut parts = self
            .parts
            .iter()
            .filter(|(t, p)| *t == track && p.start < end)
            .map(|(_, p)| p)
            .collect::<Vec<_>>();
        if restricted {
            let skip = parts.partition_point(|p| p.end <= start).saturating_sub(1);
            parts.drain(..skip);
        } else {
            parts.retain(|p| p.end > start);
        }
        let first_frame = parts
            .first()
            .context("No captured frames for this window")?
            .start;
        let first = if restricted {
            start.min(first_frame)
        } else {
            first_frame
        };
        let start = start.max(first);
        for (i, p) in parts.iter().enumerate() {
            let path = p.path.to_str().context("Non-UTF8 video path")?;
            ensure!(!path.contains(['\n', '\r']), "Invalid video path");
            writeln!(concat, "file '{}'", path.replace('\'', "'\\''"))?;
            if restricted {
                if let Some(next) = parts.get(i + 1) {
                    writeln!(concat, "duration {:.6}", next.start - p.start)?;
                }
            }
        }
        // A replay can span a manual recording or a change of encoder.
        // Keep a single filter clock across resolution changes so padding
        // cannot restart in the middle of a window-only export.
        let mut formats = parts.iter().filter_map(|p| p.format);
        let mixed = formats.next().and_then(|first| {
            let mut minimum = first;
            let mut changed = false;
            for f in formats {
                changed |= f != first;
                minimum = minimum.min(f);
            }
            changed.then_some(minimum)
        });
        let mut cmd = ffmpeg();
        if mixed.is_some() {
            cmd.args(["-reinit_filter", "0"]);
        }
        cmd.args(["-f", "concat", "-safe", "0", "-i"])
            .arg(concat.path());
        let mut tracks = Vec::new();
        let mut missing = false;
        let sound = match req.sound {
            Sound::App => Some(Track::App),
            Sound::System => Some(Track::System),
            Sound::Silent => None,
        };
        for kind in [sound, req.mic.then_some(Track::Mic)].into_iter().flatten() {
            let mut f = NamedTempFile::new_in(&dest)?;
            // A single seek after all inputs must move audio and video together.
            let coverage = self.pcm(kind, first, start, end, f.as_file_mut())?;
            missing |= coverage != Coverage::Complete;
            if coverage != Coverage::Absent {
                cmd.args(["-f", "s16le", "-ar", "48000", "-ac", "2", "-i"])
                    .arg(f.path());
                tracks.push((kind, f));
            }
        }
        cmd.args([
            "-ss",
            &(start - first).to_string(),
            "-t",
            &(end - start).to_string(),
            "-map",
            "0:v:0",
        ]);
        let mut filters = Vec::new();
        let mut rate = "source_fps".to_owned();
        if let Some([w, h, fps]) = mixed {
            filters.push(format!("scale={w}:{h}:eval=frame"));
            rate = fps.to_string();
        }
        if restricted {
            let black = first_frame - first;
            let tail = (end - parts.last().unwrap().end).max(0.) + 0.1;
            filters.push(format!(
                "tpad=start_mode=add:start_duration={black}:stop_mode=clone:stop_duration={tail}"
            ));
        }
        if restricted || !req.recording || mixed.is_some() {
            filters.push(format!("fps=fps={rate}:round=up"));
            cmd.args(["-vf", &filters.join(",")]);
        }
        // Interfaces often put a single microphone on just one input.
        // Center voice before mixing so playback retains its stereo image.
        const VOICE: &str = "pan=stereo|c0=0.5*c0+0.5*c1|c1=0.5*c0+0.5*c1";
        match tracks.as_slice() {
            [_, (Track::Mic, _)] => {
                cmd.args([
                    "-filter_complex",
                    &format!("[2:a]{VOICE}[voice];[1:a][voice]amix=inputs=2:duration=longest[a]"),
                    "-map",
                    "[a]",
                ]);
            }
            [(Track::Mic, _)] => {
                cmd.args(["-map", "1:a:0", "-af", VOICE]);
            }
            [_] => {
                cmd.args(["-map", "1:a:0"]);
            }
            _ => {
                cmd.arg("-an");
            }
        }
        let staged = NamedTempFile::new_in(&dest)?;
        // A recording is already keyframe aligned and should not require a
        // second encode. Replays allow arbitrary cuts.
        if req.gif {
            // A separate palette per frame preserves moving gradients without buffering the whole clip.
            let fps = parts
                .first()
                .and_then(|p| p.format)
                .context("Missing GIF frame rate")?[2];
            const PALETTE: &str = concat!(
                "split[a][b];[a]palettegen=stats_mode=single:reserve_transparent=0[p];",
                "[b][p]paletteuse=new=1:dither=sierra2_4a"
            );
            cmd.args([
                "-vf",
                PALETTE,
                "-fps_mode",
                "vfr",
                "-loop",
                "0",
                "-final_delay",
                &(100 / fps).to_string(),
                "-f",
                "gif",
            ]);
        } else if req.recording && !restricted && mixed.is_none() {
            cmd.args(["-c:v", "copy"]);
        } else {
            cmd.args([
                "-c:v", "libx264", "-preset", "veryfast", "-threads", "4", "-crf", "20",
            ]);
        }
        if !req.gif {
            cmd.args(["-c:a", "aac", "-movflags", "+faststart", "-f", "mp4"]);
        }
        success(cmd.arg(staged.path()))?;
        // Preserve the capture time even when encoding or trimming takes minutes.
        if let Some(at) = req.started_at.or_else(|| {
            self.ended_at?
                .checked_sub(Duration::try_from_secs_f64(self.duration - start).ok()?)
        }) {
            if let Err(error) = staged.as_file().set_modified(at) {
                eprintln!("Could not preserve video time. {error}");
            }
        }
        Ok((
            publish(
                staged,
                if req.recording { "Recording" } else { "Replay" },
                if req.gif { "gif" } else { "mp4" },
            )?,
            missing,
        ))
    }
}
#[derive(Clone)]
pub struct Clip {
    pub gif: bool,
    pub desktop: bool,
    pub sound: Sound,
    pub mic: bool,
    pub from: f64,
    pub to: f64,
    pub recording: bool,
    pub started_at: Option<std::time::SystemTime>,
}
impl Clip {
    pub fn new(o: &Options, recording: bool) -> Self {
        Self {
            gif: recording && o.region.as_ref().is_some_and(|r| r.gif),
            desktop: o.desktop,
            sound: o.sound,
            mic: o.mic,
            from: if recording {
                f64::MAX
            } else {
                o.duration.into()
            },
            to: 0.,
            started_at: None,
            recording,
        }
    }
}
#[derive(Debug)]
pub struct Feedback {
    pub text: String,
    pub file: Option<PathBuf>,
}

impl Feedback {
    pub fn message(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            file: None,
        }
    }

    pub fn saved(path: PathBuf, text: String) -> Self {
        Self {
            text,
            file: Some(path),
        }
    }
}

pub(crate) fn select_area(cancelled: &AtomicBool, format: &str) -> Result<Option<String>> {
    let mut selector = Command::new("slurp")
        .args(["-f", format])
        .stdout(Stdio::piped())
        .spawn()?;
    while selector.try_wait()?.is_none() {
        if cancelled.load(Ordering::Acquire) {
            let _ = selector.kill();
            let _ = selector.wait();
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let pick = selector.wait_with_output()?;
    if !pick.status.success() {
        return Ok(None);
    }
    Ok(Some(String::from_utf8(pick.stdout)?))
}

pub fn screenshot(
    opts: &Options,
    selection: &Selection,
    cancelled: &AtomicBool,
) -> Result<Option<Feedback>> {
    let stopped = || cancelled.load(Ordering::Acquire);
    // Allow the layer to unmap even for immediate screenshots. Closing the
    // session or opening Media again cancels the entire delayed operation.
    for _ in 0..11 + 50 * opts.delay {
        if stopped() {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if stopped() {
        return Ok(None);
    }
    let mut cmd = Command::new("grim");
    if opts.pointer {
        cmd.arg("-c");
    }
    match opts.shot {
        0 => {
            cmd.arg("-o")
                .arg(selection.display.as_ref().context("Choose a display")?);
        }
        1 => {
            cmd = Command::new("kanso-media-capture");
            cmd.arg("still")
                .arg(&selection.window.as_ref().context("Choose a window")?.id);
        }
        2 => {
            let Some(pick) = select_area(cancelled, "%x,%y %wx%h")? else {
                return Ok(None);
            };
            cmd.arg("-g").arg(pick.trim());
        }
        3 => {}
        _ => bail!("Unknown screenshot mode"),
    }
    if opts.shot != 1 {
        cmd.arg("-");
    }
    if stopped() {
        return Ok(None);
    }
    let data = success(&mut cmd)?;
    if stopped() {
        return Ok(None);
    }
    image(&data, opts.after).map(Some)
}
pub fn clipboard(kind: &str, bytes: &[u8]) -> Result<()> {
    let mut proc = Command::new("wl-copy")
        .args(["--type", kind])
        .stdin(Stdio::piped())
        .spawn()?;
    proc.stdin.take().unwrap().write_all(bytes)?;
    ensure!(proc.wait()?.success(), "Clipboard unavailable");
    Ok(())
}
pub fn image(data: &[u8], after: usize) -> Result<Feedback> {
    ensure!(
        data.starts_with(b"\x89PNG\r\n\x1a\n"),
        "Screenshot did not produce a PNG"
    );
    if after == 1 {
        clipboard("image/png", data)?;
        return Ok(Feedback::message("Screenshot copied"));
    }
    let folder = pictures();
    fs::create_dir_all(&folder)?;
    let mut f = NamedTempFile::new_in(folder)?;
    f.write_all(data)?;
    let path = publish(f, "Screenshot", "png")?;
    let mut text = format!("Saved {}", path.display());
    if after == 2 {
        launch("satty", Some("--filename"), &path)?;
    } else if clipboard("image/png", data).is_err() {
        text.push_str(". Clipboard unavailable");
    }
    Ok(Feedback::saved(path, text))
}
pub fn launch(program: &str, arg: Option<&str>, path: &Path) -> Result<()> {
    let mut child = Command::new(program).args(arg).arg(path).spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
/// Decode one bounded frame for a gallery card or a fitted screenshot.
pub fn gallery_frame(path: &Path, width: i32, height: i32) -> Result<Vec<u8>> {
    ensure!(width > 0 && height > 0, "Invalid preview size");
    let filter = format!("scale={width}:{height}:force_original_aspect_ratio=decrease");
    success(
        ffmpeg()
            .args(["-protocol_whitelist", "file", "-i"])
            .arg(path)
            .args([
                "-map",
                "0:v:0",
                "-frames:v",
                "1",
                "-vf",
                &filter,
                "-threads",
                "1",
                "-f",
                "image2pipe",
                "-c:v",
                "png",
                "pipe:1",
            ]),
    )
}

pub use kanso_files::move_to_trash;

pub fn video_duration(path: &Path) -> Option<f64> {
    let output = success(
        Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-show_entries",
                "format=duration",
                "-of",
                "csv=p=0",
            ])
            .arg(path),
    )
    .ok()?;
    let seconds = std::str::from_utf8(&output)
        .ok()?
        .trim()
        .parse::<f64>()
        .ok()?;
    (seconds.is_finite() && seconds > 0.).then_some(seconds)
}

pub fn recent(extension: &str) -> Vec<PathBuf> {
    let mut dirs = vec![home().join("Videos/Captures")];
    if let Ok(all) = fs::read_dir(home().join("Pictures/Screenshots")) {
        dirs.extend(
            all.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path()),
        );
    }
    let mut results = Vec::new();
    for dir in dirs {
        if let Ok(files) = fs::read_dir(dir) {
            for entry in files.flatten() {
                let p = entry.path();
                if p.extension()
                    .is_some_and(|e| e == extension || (extension == "mp4" && e == "gif"))
                    && entry.file_type().is_ok_and(|t| t.is_file())
                {
                    results.push((entry.metadata().and_then(|m| m.modified()).ok(), p))
                }
            }
        }
    }
    results.sort_unstable_by(|a, b| b.cmp(a));
    results.into_iter().take(12).map(|(_, p)| p).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use Track::*;

    #[test]
    #[ignore = "requires scripts/run-isolated-session.py"]
    fn gallery_trash_is_recoverable() {
        assert!(std::env::var_os("KANSO_ISOLATED_SESSION").is_some());
        let trash = PathBuf::from(std::env::var_os("XDG_DATA_HOME").unwrap()).join("Trash");
        for (dir, ext) in [
            ("Videos/Captures", "mp4"),
            ("Pictures/Screenshots/Today", "png"),
        ] {
            let folder = home().join(dir);
            fs::create_dir_all(&folder).unwrap();
            let name = format!("recoverable.{ext}");
            let path = folder.join(&name);
            fs::write(&path, b"capture").unwrap();
            assert!(recent(ext).contains(&path));
            move_to_trash(&path).unwrap();
            assert!(!recent(ext).contains(&path));
            assert!(move_to_trash(&path).is_err());
            assert_eq!(
                fs::read(trash.join("files").join(&name)).unwrap(),
                b"capture"
            );
            assert!(trash
                .join("info")
                .join(format!("{name}.trashinfo"))
                .exists());
        }
    }

    #[test]
    fn each_video_ends_at_its_last_frame() {
        let data = Timeline::fixture(&[(Window, 0., 1.), (Window, 1., 2.), (Display, 0., 2.5)]);
        assert_eq!(data.available(Window), 2.);
        assert_eq!(data.available(Display), 2.5);
        let data = Timeline::fixture(&[(Window, 0., 1.), (Window, 3., 4.)]);
        assert_eq!(data.available(Window), 1.);
        assert_eq!(data.available(Display), 0.);
    }

    #[test]
    fn expiry_ages_previous_holds_without_moving_the_append_offset() {
        let mut data = Timeline::fixture(&[(Window, 0., 1.), (Mic, 0., 1.), (Window, 1., 2.)]);
        let old = data.parts[0].1.path.clone();
        let saving = data.clone();
        data.expire(59.);
        assert_eq!(data.available(Window), 1.);
        assert!(!data.has(Mic));
        assert!(old.exists());
        drop(saving);
        assert!(!old.exists());
        data.append(Timeline::fixture(&[(Window, 0., 60.)]), true);
        assert_eq!(data.parts.len(), 1);
        assert_eq!(data.end(Window), Some(62.));
        assert_eq!(data.available(Window), 60.);
    }

    #[test]
    fn audio_coverage_checks_the_trimmed_range_and_actual_samples() {
        let data = Timeline::fixture(&[(App, 0., 1.), (App, 1.5, 2.), (Mic, 0., 2.)]);
        let coverage = |track, start, end| {
            data.pcm(track, 0., start, end, &mut tempfile::tempfile().unwrap())
                .unwrap()
        };
        assert_eq!(coverage(App, 0., 2.), Coverage::Partial);
        assert_eq!(coverage(App, 0., 1.5), Coverage::Partial);
        assert_eq!(coverage(App, 1., 2.), Coverage::Partial);
        assert_eq!(coverage(App, 1., 1.5), Coverage::Absent);
        assert_eq!(coverage(App, 1.5, 2.), Coverage::Complete);
        assert_eq!(coverage(App, 0., 1.04), Coverage::Complete);
        assert_eq!(coverage(System, 0., 2.), Coverage::Absent);
        File::create(&data.parts[2].1.path)
            .unwrap()
            .set_len(PCM_RATE)
            .unwrap();
        assert_eq!(coverage(Mic, 0., 2.), Coverage::Partial);
        assert_eq!(coverage(Mic, 1., 2.), Coverage::Absent);
    }

    #[test]
    #[ignore = "requires scripts/run-isolated-session.py and FFmpeg"]
    fn center_voice_without_centering_playback() -> Result<()> {
        assert!(std::env::var_os("KANSO_ISOLATED_SESSION").is_some());
        let data = Timeline::fixture(&[(Display, 0., 1.), (Mic, 0., 1.), (System, 0., 1.)]);
        success(
            ffmpeg()
                .args([
                    "-f",
                    "lavfi",
                    "-i",
                    "color=s=64x64:r=30:d=1",
                    "-c:v",
                    "libx264",
                    "-f",
                    "matroska",
                ])
                .arg(&data.parts[0].1.path),
        )?;
        let tone = |hz: f64, right: bool| {
            (0..48000)
                .flat_map(|n| {
                    let v =
                        (12000. * (std::f64::consts::TAU * hz * n as f64 / 48000.).sin()) as i16;
                    if right {
                        [0, v]
                    } else {
                        [v, 0]
                    }
                })
                .flat_map(i16::to_le_bytes)
                .collect::<Vec<_>>()
        };
        fs::write(&data.parts[2].1.path, tone(880., false))?;
        for (recording, sound) in [(true, Sound::Silent), (false, Sound::System)] {
            fs::write(&data.parts[1].1.path, tone(440., recording))?;
            let clip = Clip::new(
                &Options {
                    desktop: true,
                    mic: true,
                    sound,
                    ..Default::default()
                },
                recording,
            );
            let (path, missing) = data.movie(&clip)?;
            assert!(!missing);
            let pcm = success(
                ffmpeg()
                    .arg("-i")
                    .arg(path)
                    .args(["-map", "0:a", "-f", "s16le", "-"]),
            )?;
            assert!(pcm.len() >= PCM_RATE as usize);
            let level = |hz: f64, ch: usize| {
                let mut x = 0.;
                let mut y = 0.;
                for (n, frame) in pcm.as_chunks::<4>().0.iter().take(48000).enumerate() {
                    let v = i16::from_le_bytes([frame[ch * 2], frame[ch * 2 + 1]]) as f64;
                    let (sin, cos) = (std::f64::consts::TAU * hz * n as f64 / 48000.).sin_cos();
                    x += v * sin;
                    y += v * cos;
                }
                x.hypot(y) / 24000.
            };
            let (l, r) = (level(440., 0), level(440., 1));
            assert!(l > 2000. && (l - r).abs() < l * 0.05, "voice {l} / {r}");
            if sound == Sound::System {
                assert!(level(880., 0) > 4000. && level(880., 1) < 100.);
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires scripts/run-isolated-session.py and FFmpeg"]
    fn replay_crossing_recording_preserves_clock_and_bars() -> Result<()> {
        assert!(std::env::var_os("KANSO_ISOLATED_SESSION").is_some());
        let mut data = Timeline::fixture(&[(Window, 1., 2.), (Window, 2., 3.), (Window, 3., 4.)]);
        for (i, color) in ["red", "blue", "red"].iter().enumerate() {
            let part = std::sync::Arc::get_mut(&mut data.parts[i].1).unwrap();
            part.owner = Some("target".into());
            let [w, h, fps] = if i == 1 {
                [192, 108, 60]
            } else {
                [128, 72, 30]
            };
            part.format = Some([w, h, fps]);
            success(
                ffmpeg()
                    .args([
                        "-f",
                        "lavfi",
                        "-i",
                        &format!("color={color}:s={w}x{h}:r={fps}:d=1"),
                        "-c:v",
                        "libx264",
                        "-f",
                        "matroska",
                    ])
                    .arg(&part.path),
            )?;
        }
        data.select(Some("target"));
        let (path, _) = data.movie(&Clip::new(&Options::default(), false))?;
        let pixels = success(ffmpeg().arg("-i").arg(path).args([
            "-vf",
            "scale=1:1",
            "-pix_fmt",
            "rgb24",
            "-f",
            "rawvideo",
            "-",
        ]))?;
        assert_eq!(pixels.len(), 120 * 3);
        for (i, p) in pixels.as_chunks::<3>().0.iter().enumerate() {
            match i / 30 {
                0 => assert!(p.iter().all(|x| *x < 10), "{i} {p:?}"),
                2 => assert!(p[2] > 220 && p[0] < 10, "{i} {p:?}"),
                _ => assert!(p[0] > 220 && p[2] < 10, "{i} {p:?}"),
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires scripts/run-isolated-session.py and FFmpeg"]
    fn window_export_fills_gaps_without_other_pixels_or_system_audio() -> Result<()> {
        assert!(std::env::var_os("KANSO_ISOLATED_SESSION").is_some());
        let mut data = Timeline::fixture(&[
            (Display, 0., 6.),
            (Window, 1., 2.),
            (Window, 2., 4.),
            (Window, 4., 5.),
            (System, 0., 6.),
            (App, 0., 6.),
            (App, 1., 2.),
        ]);
        for (index, id) in [
            (1, "chosen"),
            (2, "other"),
            (3, "chosen"),
            (5, "other"),
            (6, "chosen"),
        ] {
            std::sync::Arc::get_mut(&mut data.parts[index].1)
                .unwrap()
                .owner = Some(id.into());
        }
        // Any attempt to read the display or other window as video fails.
        for (i, color) in [(1, "red"), (3, "green")] {
            success(
                ffmpeg()
                    .args([
                        "-f",
                        "lavfi",
                        "-i",
                        &format!("color={color}:s=64x64:r=30:d=1"),
                        "-c:v",
                        "libx264",
                        "-f",
                        "matroska",
                    ])
                    .arg(&data.parts[i].1.path),
            )?;
        }
        for i in [4, 5] {
            fs::write(&data.parts[i].1.path, vec![40; PCM_RATE as usize * 6])?;
        }
        data.select(Some("chosen"));
        let clip = Clip::new(
            &Options {
                desktop: false,
                sound: Sound::App,
                ..Default::default()
            },
            false,
        );
        let (path, missing) = data.movie(&clip)?;
        assert!(missing);
        let pixels = success(ffmpeg().arg("-i").arg(&path).args([
            "-vf",
            "scale=1:1",
            "-pix_fmt",
            "rgb24",
            "-f",
            "rawvideo",
            "-",
        ]))?;
        assert_eq!(pixels.len(), 180 * 3);
        for (i, p) in pixels.as_chunks::<3>().0.iter().enumerate() {
            assert!(
                if i < 30 {
                    p.iter().all(|x| *x < 10)
                } else if i < 120 {
                    p[0] > 220 && p[1] < 10
                } else {
                    p[1] > 100 && p[0] < 10
                },
                "frame {i}: {p:?}"
            );
        }
        let pcm = success(
            ffmpeg()
                .arg("-i")
                .arg(&path)
                .args(["-map", "0:a", "-f", "s16le", "-"]),
        )?;
        assert!(pcm.len() >= PCM_RATE as usize * 5 && pcm.iter().all(|s| *s == 0));
        // The same window footage can opt into the full mix independently.
        let mut mix = clip;
        mix.sound = Sound::System;
        let (path, missing) = data.movie(&mix)?;
        assert!(!missing);
        let pcm = success(
            ffmpeg()
                .arg("-i")
                .arg(path)
                .args(["-map", "0:a", "-f", "s16le", "-"]),
        )?;
        assert!(pcm.len() >= PCM_RATE as usize * 5 && pcm.iter().any(|s| *s != 0));
        Ok(())
    }

    #[test]
    #[ignore = "requires scripts/run-isolated-session.py and FFmpeg"]
    fn saving_after_window_loss_uses_the_window_clock() -> Result<()> {
        assert!(std::env::var_os("KANSO_ISOLATED_SESSION").is_some());
        let data = Timeline::fixture(&[(Window, 0., 1.), (Display, 0., 1.5), (App, 0., 0.5)]);
        success(
            ffmpeg()
                .args([
                    "-f",
                    "lavfi",
                    "-i",
                    "color=s=64x64:r=30:d=1",
                    "-c:v",
                    "libx264",
                    "-f",
                    "matroska",
                ])
                .arg(&data.parts[0].1.path),
        )?;
        assert!(data.still(false, 0., true)?.starts_with(b"\x89PNG"));
        let mut clip = Clip::new(
            &Options {
                desktop: false,
                ..Default::default()
            },
            false,
        );
        clip.sound = Sound::App;
        clip.from = 0.8;
        clip.to = 0.3;
        let (file, missing) = data.movie(&clip)?;
        assert!(missing);
        assert!((video_duration(&file).unwrap() - 0.5).abs() < 0.06);
        let probe = success(
            Command::new("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "stream=codec_type,duration",
                    "-of",
                    "json",
                ])
                .arg(file),
        )?;
        let info: serde_json::Value = serde_json::from_slice(&probe)?;
        let streams = info["streams"].as_array().unwrap();
        assert_eq!(streams.len(), 2);
        assert_eq!(streams[0]["codec_type"], "video");
        assert_eq!(streams[1]["codec_type"], "audio");
        for s in streams {
            assert!((s["duration"].as_str().unwrap().parse::<f64>()? - 0.5).abs() < 0.05);
        }
        Ok(())
    }
}

#[test]
fn cancelled_delay_never_starts_capture() {
    let options = Options {
        delay: 10,
        ..Options::default()
    };
    assert!(
        screenshot(&options, &Selection::default(), &AtomicBool::new(true))
            .unwrap()
            .is_none()
    );
}
