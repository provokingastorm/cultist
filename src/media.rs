//! Reading video through FFmpeg: finding it, probing a file, grabbing preview frames,
//! playing (pictures only) and making timeline thumbnails.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

/// A `Command` for FFmpeg that never flashes a console window on Windows.
pub fn ffmpeg_command(ffmpeg: &Path) -> Command {
    let mut cmd = Command::new(ffmpeg);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.stdin(Stdio::null());
    cmd
}

fn works(path: &Path) -> bool {
    ffmpeg_command(path)
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Look for FFmpeg: next to this program, on the PATH, then in a few usual folders.
pub fn find_ffmpeg() -> Option<PathBuf> {
    let exe = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("CUTLIST_FFMPEG") {
        candidates.push(PathBuf::from(p));
    }
    if let Ok(me) = std::env::current_exe() {
        if let Some(dir) = me.parent() {
            candidates.push(dir.join(exe));
            candidates.push(dir.join("ffmpeg").join("bin").join(exe));
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            candidates.push(dir.join(exe));
        }
    }
    for extra in [
        "C:\\ffmpeg\\bin\\ffmpeg.exe",
        "C:\\Program Files\\ffmpeg\\bin\\ffmpeg.exe",
        "/usr/bin/ffmpeg",
        "/usr/local/bin/ffmpeg",
        "/opt/homebrew/bin/ffmpeg",
    ] {
        candidates.push(PathBuf::from(extra));
    }
    candidates.into_iter().find(|p| p.is_file() && works(p))
}

pub fn check_ffmpeg(path: &Path) -> bool {
    path.is_file() && works(path)
}

#[derive(Clone, Debug)]
pub struct MediaInfo {
    pub path: PathBuf,
    pub duration: f64,
    pub fps: f64,
    pub width: u32,
    pub height: u32,
    pub has_audio: bool,
    pub video_codec: String,
}

impl MediaInfo {
    pub fn frame(&self) -> f64 {
        1.0 / self.fps
    }

    /// Preview size: at most 960 pixels wide, even numbers.
    pub fn preview_size(&self, max_w: u32) -> (u32, u32) {
        let w = self.width.min(max_w).max(2);
        let h = ((self.height as f64 * w as f64 / self.width.max(1) as f64) / 2.0).round() as u32 * 2;
        (w & !1, h.max(2))
    }
}

fn parse_clock(s: &str) -> Option<f64> {
    let mut parts = s.trim().split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let sec: f64 = parts.next()?.parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + sec)
}

/// Ask FFmpeg about a file (its report goes to stderr when no output is given).
pub fn probe(ffmpeg: &Path, path: &Path) -> Result<MediaInfo, String> {
    let out = ffmpeg_command(ffmpeg)
        .args(["-hide_banner", "-i"])
        .arg(path)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("Couldn't start FFmpeg: {e}"))?;
    let text = String::from_utf8_lossy(&out.stderr);
    parse_probe(&text, path)
}

pub fn parse_probe(text: &str, path: &Path) -> Result<MediaInfo, String> {
    let mut duration = None;
    let mut video: Option<(u32, u32, f64, String)> = None;
    let mut has_audio = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("Duration:") {
            let clock = rest.split(',').next().unwrap_or("");
            duration = parse_clock(clock);
        }
        if line.starts_with("Stream #") && line.contains("Audio:") {
            has_audio = true;
        }
        if video.is_none() && line.starts_with("Stream #") && line.contains("Video:") {
            let after = line.split("Video:").nth(1).unwrap_or("");
            let codec = after.trim().split([' ', ',']).next().unwrap_or("").to_string();
            let mut size = None;
            let mut fps = None;
            let mut tbr = None;
            for part in after.split(',') {
                let part = part.trim();
                if size.is_none() {
                    for tok in part.split_whitespace() {
                        if let Some((w, h)) = tok.split_once('x') {
                            let h: String = h.chars().take_while(|c| c.is_ascii_digit()).collect();
                            if let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.parse::<u32>()) {
                                if w > 0 && h > 0 {
                                    size = Some((w, h));
                                    break;
                                }
                            }
                        }
                    }
                }
                if let Some(n) = part.strip_suffix(" fps") {
                    fps = n.trim().parse::<f64>().ok();
                }
                if let Some(n) = part.strip_suffix(" tbr") {
                    tbr = n.trim().trim_end_matches('k').parse::<f64>().ok();
                }
            }
            if let Some((w, h)) = size {
                let rate = fps.or(tbr).filter(|f| *f > 0.0 && *f < 1000.0).unwrap_or(30.0);
                video = Some((w, h, rate, codec));
            }
        }
    }
    let Some((width, height, fps, video_codec)) = video else {
        return Err("This file has no video picture FFmpeg can read.".into());
    };
    let duration = duration
        .filter(|d| *d > 0.0)
        .ok_or_else(|| "FFmpeg couldn't tell how long this video is.".to_string())?;
    Ok(MediaInfo { path: path.to_path_buf(), duration, fps, width, height, has_audio, video_codec })
}

#[derive(Clone)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
    pub time: f64,
}

type Slot = Arc<Mutex<Option<Frame>>>;

fn read_exact_frame(child: &mut Child, size: usize) -> Option<Vec<u8>> {
    let out = child.stdout.as_mut()?;
    let mut buf = vec![0u8; size];
    out.read_exact(&mut buf).ok()?;
    Some(buf)
}

/// Grabs one still picture at a time for the preview. Requests that pile up are skipped,
/// so scrubbing always shows the newest position.
pub struct FrameGrabber {
    tx: mpsc::Sender<f64>,
    pub slot: Slot,
}

impl FrameGrabber {
    pub fn new(ffmpeg: PathBuf, info: &MediaInfo, ctx: eframe::egui::Context) -> Self {
        let (tx, rx) = mpsc::channel::<f64>();
        let slot: Slot = Arc::new(Mutex::new(None));
        let out = slot.clone();
        let path = info.path.clone();
        let (w, h) = info.preview_size(960);
        std::thread::spawn(move || {
            while let Ok(mut t) = rx.recv() {
                while let Ok(newer) = rx.try_recv() {
                    t = newer;
                }
                let child = ffmpeg_command(&ffmpeg)
                    .args(["-hide_banner", "-loglevel", "error", "-ss", &format!("{t:.3}"), "-i"])
                    .arg(&path)
                    .args([
                        "-frames:v", "1", "-an", "-sn",
                        "-vf", &format!("scale={w}:{h}"),
                        "-f", "rawvideo", "-pix_fmt", "rgba", "-",
                    ])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn();
                let Ok(mut child) = child else { continue };
                if let Some(rgba) = read_exact_frame(&mut child, (w * h * 4) as usize) {
                    *out.lock().unwrap() =
                        Some(Frame { width: w as usize, height: h as usize, rgba, time: t });
                    ctx.request_repaint();
                }
                let _ = child.kill();
                let _ = child.wait();
            }
        });
        Self { tx, slot }
    }

    pub fn request(&self, t: f64) {
        let _ = self.tx.send(t);
    }
}

/// Plays the pictures from a time onward at their normal speed (FFmpeg's `-re` paces it).
pub struct Player {
    child: Arc<Mutex<Option<Child>>>,
    pub slot: Slot,
    pub finished: Arc<AtomicBool>,
}

impl Player {
    pub fn start(ffmpeg: PathBuf, info: &MediaInfo, from: f64, ctx: eframe::egui::Context) -> Self {
        let slot: Slot = Arc::new(Mutex::new(None));
        let finished = Arc::new(AtomicBool::new(false));
        let holder: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let (w, h) = info.preview_size(960);
        let fps = info.fps;
        let spawned = ffmpeg_command(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-re", "-ss", &format!("{from:.3}"), "-i"])
            .arg(&info.path)
            .args([
                "-an", "-sn",
                "-vf", &format!("scale={w}:{h}"),
                "-f", "rawvideo", "-pix_fmt", "rgba", "-",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        match spawned {
            Ok(mut child) => {
                let stdout = child.stdout.take();
                *holder.lock().unwrap() = Some(child);
                let out = slot.clone();
                let done = finished.clone();
                std::thread::spawn(move || {
                    if let Some(mut stdout) = stdout {
                        let size = (w * h * 4) as usize;
                        let mut n: u64 = 0;
                        loop {
                            let mut buf = vec![0u8; size];
                            if stdout.read_exact(&mut buf).is_err() {
                                break;
                            }
                            let time = from + n as f64 / fps;
                            n += 1;
                            *out.lock().unwrap() = Some(Frame {
                                width: w as usize,
                                height: h as usize,
                                rgba: buf,
                                time,
                            });
                            ctx.request_repaint();
                        }
                    }
                    done.store(true, Ordering::SeqCst);
                    ctx.request_repaint();
                });
            }
            Err(_) => finished.store(true, Ordering::SeqCst),
        }
        Self { child: holder, slot, finished }
    }

    pub fn stop(&self) {
        if let Some(mut c) = self.child.lock().unwrap().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Small pictures along the timeline, made one by one in the background.
pub struct Thumbnails {
    pub items: Arc<Mutex<Vec<Frame>>>,
    cancel: Arc<AtomicBool>,
}

pub const THUMB_COUNT: usize = 24;
pub const THUMB_HEIGHT: u32 = 54;

impl Thumbnails {
    pub fn start(ffmpeg: PathBuf, info: &MediaInfo, ctx: eframe::egui::Context) -> Self {
        let items = Arc::new(Mutex::new(Vec::new()));
        let cancel = Arc::new(AtomicBool::new(false));
        let out = items.clone();
        let stop = cancel.clone();
        let path = info.path.clone();
        let duration = info.duration;
        let th = THUMB_HEIGHT;
        let tw = (((info.width as f64 / info.height.max(1) as f64) * th as f64 / 2.0).round() as u32 * 2)
            .clamp(16, 256);
        std::thread::spawn(move || {
            for i in 0..THUMB_COUNT {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                let t = duration * (i as f64 + 0.5) / THUMB_COUNT as f64;
                let child = ffmpeg_command(&ffmpeg)
                    .args(["-hide_banner", "-loglevel", "error", "-ss", &format!("{t:.3}"), "-i"])
                    .arg(&path)
                    .args([
                        "-frames:v", "1", "-an", "-sn",
                        "-vf", &format!("scale={tw}:{th}"),
                        "-f", "rawvideo", "-pix_fmt", "rgba", "-",
                    ])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn();
                let Ok(mut child) = child else { return };
                if let Some(rgba) = read_exact_frame(&mut child, (tw * th * 4) as usize) {
                    out.lock().unwrap().push(Frame {
                        width: tw as usize,
                        height: th as usize,
                        rgba,
                        time: t,
                    });
                    ctx.request_repaint();
                }
                let _ = child.kill();
                let _ = child.wait();
            }
        });
        Self { items, cancel }
    }
}

impl Drop for Thumbnails {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ffmpeg_report() {
        let text = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'a.mp4':\n  Duration: 00:01:02.50, start: 0.000000, bitrate: 1000 kb/s\n  Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(progressive), 1920x1080 [SAR 1:1 DAR 16:9], 900 kb/s, 29.97 fps, 29.97 tbr, 30k tbn (default)\n  Stream #0:1[0x2](und): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp, 128 kb/s (default)\n";
        let i = parse_probe(text, Path::new("a.mp4")).unwrap();
        assert_eq!((i.width, i.height), (1920, 1080));
        assert!((i.fps - 29.97).abs() < 1e-9);
        assert!((i.duration - 62.5).abs() < 1e-9);
        assert!(i.has_audio);
        assert_eq!(i.video_codec, "h264");
    }
}
