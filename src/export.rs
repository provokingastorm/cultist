//! Exporting every chosen sequence as its own video, one after another, with progress.

use crate::media::ffmpeg_command;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// One choice in the format dropdown.
pub struct Format {
    pub label: &'static str,
    pub extension: &'static str,
    /// Encoder settings for the picture.
    pub video: &'static [&'static str],
    /// Encoder settings for the sound; empty means no sound is written.
    pub audio: &'static [&'static str],
    /// Extra settings for the file itself.
    pub container: &'static [&'static str],
    /// Animated GIF needs its own picture filter (palette).
    pub gif: bool,
}

/// Common formats, named the way the original names them (H.264, H.265 (HEVC), AV1,
/// Apple ProRes, Avid DNxHR, QuickTime (Motion JPEG), Animated GIF). Quality numbers are
/// in MECHANICS.md.
pub const FORMATS: &[Format] = &[
    Format {
        label: "MP4 — H.264",
        extension: "mp4",
        video: &["-c:v", "libx264", "-preset", "medium", "-crf", "23", "-pix_fmt", "yuv420p"],
        audio: &["-c:a", "aac", "-b:a", "320k"],
        container: &["-movflags", "+faststart"],
        gif: false,
    },
    Format {
        label: "MP4 — H.265 (HEVC)",
        extension: "mp4",
        video: &["-c:v", "libx265", "-preset", "medium", "-crf", "23", "-pix_fmt", "yuv420p", "-tag:v", "hvc1"],
        audio: &["-c:a", "aac", "-b:a", "320k"],
        container: &["-movflags", "+faststart"],
        gif: false,
    },
    Format {
        label: "MP4 — AV1",
        extension: "mp4",
        video: &["-c:v", "libaom-av1", "-cpu-used", "6", "-row-mt", "1", "-crf", "23", "-b:v", "0", "-pix_fmt", "yuv420p"],
        audio: &["-c:a", "aac", "-b:a", "320k"],
        container: &["-movflags", "+faststart"],
        gif: false,
    },
    Format {
        label: "MOV — Apple ProRes 422",
        extension: "mov",
        video: &["-c:v", "prores_ks", "-profile:v", "2", "-pix_fmt", "yuv422p10le"],
        audio: &["-c:a", "pcm_s24le", "-ar", "48000"],
        container: &[],
        gif: false,
    },
    Format {
        label: "MOV — Avid DNxHR HQ",
        extension: "mov",
        video: &["-c:v", "dnxhd", "-profile:v", "dnxhr_hq", "-pix_fmt", "yuv422p"],
        audio: &["-c:a", "pcm_s24le", "-ar", "48000"],
        container: &[],
        gif: false,
    },
    Format {
        label: "MOV — QuickTime (Motion JPEG)",
        extension: "mov",
        video: &["-c:v", "mjpeg", "-q:v", "2", "-pix_fmt", "yuvj422p"],
        audio: &["-c:a", "pcm_s24le", "-ar", "48000"],
        container: &[],
        gif: false,
    },
    Format {
        label: "WebM — VP9",
        extension: "webm",
        video: &["-c:v", "libvpx-vp9", "-crf", "23", "-b:v", "0", "-row-mt", "1", "-deadline", "good", "-cpu-used", "4"],
        audio: &["-c:a", "libopus", "-b:a", "192k"],
        container: &[],
        gif: false,
    },
    Format {
        label: "MKV — H.264",
        extension: "mkv",
        video: &["-c:v", "libx264", "-preset", "medium", "-crf", "23", "-pix_fmt", "yuv420p"],
        audio: &["-c:a", "aac", "-b:a", "320k"],
        container: &[],
        gif: false,
    },
    Format {
        label: "GIF — Animated GIF (640×360, 15 fps)",
        extension: "gif",
        video: &[],
        audio: &[],
        container: &["-loop", "0"],
        gif: true,
    },
];

/// Picture filter for the GIF choice: 15 fps, fitted inside 640×360, own palette.
const GIF_FILTER: &str = "fps=15,scale=640:360:force_original_aspect_ratio=decrease:flags=lanczos,split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=5";

pub struct Job {
    pub start: f64,
    pub end: f64,
    pub output: PathBuf,
}

#[derive(Default, Clone)]
pub struct Progress {
    pub running: bool,
    /// 0-based index of the sequence being written.
    pub current: usize,
    pub total: usize,
    /// 0..1 over every sequence together (by duration).
    pub overall: f32,
    /// 0..1 for the sequence being written.
    pub current_fraction: f32,
    pub current_name: String,
    pub written: Vec<PathBuf>,
    pub errors: Vec<String>,
    pub cancelled: bool,
    pub finished: bool,
}

pub struct Exporter {
    pub progress: Arc<Mutex<Progress>>,
    cancel: Arc<AtomicBool>,
}

/// Remove characters Windows and macOS don't allow in file names.
pub fn clean_prefix(prefix: &str) -> String {
    let cleaned: String = prefix
        .trim()
        .chars()
        .map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim_end_matches(['.', ' ']).to_string();
    if cleaned.is_empty() { "sequence".to_string() } else { cleaned }
}

/// `<prefix>_01.mp4`, `<prefix>_02.mp4`… numbered in timeline order; a file that already
/// exists is never replaced: ` (2)`, ` (3)`… is added instead.
pub fn output_name(folder: &Path, prefix: &str, number: usize, total: usize, ext: &str) -> PathBuf {
    let digits = total.to_string().len().max(2);
    let base = format!("{}_{:0width$}", clean_prefix(prefix), number, width = digits);
    let mut path = folder.join(format!("{base}.{ext}"));
    let mut n = 2;
    while path.exists() {
        path = folder.join(format!("{base} ({n}).{ext}"));
        n += 1;
    }
    path
}

impl Exporter {
    pub fn start(
        ffmpeg: PathBuf,
        input: PathBuf,
        has_audio: bool,
        format: usize,
        jobs: Vec<Job>,
        ctx: eframe::egui::Context,
    ) -> Self {
        let progress = Arc::new(Mutex::new(Progress {
            running: true,
            total: jobs.len(),
            ..Default::default()
        }));
        let cancel = Arc::new(AtomicBool::new(false));
        let p = progress.clone();
        let stop = cancel.clone();
        std::thread::spawn(move || {
            let fmt = &FORMATS[format];
            let total_len: f64 = jobs.iter().map(|j| j.end - j.start).sum::<f64>().max(1e-9);
            let mut done_len = 0.0;
            for (i, job) in jobs.iter().enumerate() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let len = job.end - job.start;
                {
                    let mut g = p.lock().unwrap();
                    g.current = i;
                    g.current_fraction = 0.0;
                    g.current_name = job
                        .output
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                }
                ctx.request_repaint();
                let result = run_one(&ffmpeg, &input, has_audio, fmt, job, &stop, |frac| {
                    let mut g = p.lock().unwrap();
                    g.current_fraction = frac as f32;
                    g.overall = ((done_len + len * frac) / total_len) as f32;
                    drop(g);
                    ctx.request_repaint();
                });
                done_len += len;
                let mut g = p.lock().unwrap();
                match result {
                    Ok(()) => g.written.push(job.output.clone()),
                    Err(e) => {
                        let _ = std::fs::remove_file(&job.output);
                        if !stop.load(Ordering::SeqCst) {
                            let name = g.current_name.clone();
                            g.errors.push(format!("{name}: {e}"));
                        }
                    }
                }
                g.overall = (done_len / total_len) as f32;
            }
            let mut g = p.lock().unwrap();
            g.running = false;
            g.finished = true;
            g.cancelled = stop.load(Ordering::SeqCst);
            drop(g);
            ctx.request_repaint();
        });
        Self { progress, cancel }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

pub fn build_args(input: &Path, has_audio: bool, fmt: &Format, job: &Job) -> Vec<String> {
    let len = job.end - job.start;
    let mut a: Vec<String> = vec![
        "-hide_banner".into(),
        "-nostdin".into(),
        "-loglevel".into(),
        "error".into(),
        "-ss".into(),
        format!("{:.6}", job.start),
        "-i".into(),
        input.to_string_lossy().into(),
        "-t".into(),
        format!("{len:.6}"),
        "-map".into(),
        "0:v:0".into(),
    ];
    if fmt.gif {
        a.extend(["-vf".into(), GIF_FILTER.into(), "-an".into()]);
    } else {
        a.extend(fmt.video.iter().map(|s| s.to_string()));
        if has_audio && !fmt.audio.is_empty() {
            a.extend(["-map".into(), "0:a:0?".into()]);
            a.extend(fmt.audio.iter().map(|s| s.to_string()));
        } else {
            a.push("-an".into());
        }
    }
    a.push("-sn".into());
    a.extend(fmt.container.iter().map(|s| s.to_string()));
    a.extend(["-progress".into(), "pipe:1".into(), "-nostats".into(), "-y".into()]);
    a.push(job.output.to_string_lossy().into());
    a
}

fn run_one(
    ffmpeg: &Path,
    input: &Path,
    has_audio: bool,
    fmt: &Format,
    job: &Job,
    stop: &AtomicBool,
    mut on_progress: impl FnMut(f64),
) -> Result<(), String> {
    let len = (job.end - job.start).max(1e-9);
    let mut child = ffmpeg_command(ffmpeg)
        .args(build_args(input, has_audio, fmt, job))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("couldn't start FFmpeg ({e})"))?;
    // Collect error text on the side so a full pipe never stalls FFmpeg.
    let mut stderr = child.stderr.take();
    let err_text = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = stderr.as_mut() {
            let _ = e.read_to_string(&mut s);
        }
        s
    });
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines() {
            let Ok(line) = line else { break };
            if stop.load(Ordering::SeqCst) {
                let _ = child.kill();
                break;
            }
            // `out_time_us` (and the older, misnamed `out_time_ms`) are microseconds.
            let value = line
                .strip_prefix("out_time_us=")
                .or_else(|| line.strip_prefix("out_time_ms="));
            if let Some(v) = value.and_then(|v| v.trim().parse::<f64>().ok()) {
                on_progress((v / 1_000_000.0 / len).clamp(0.0, 1.0));
            }
            if line.trim() == "progress=end" {
                on_progress(1.0);
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let text = err_text.join().unwrap_or_default();
    if stop.load(Ordering::SeqCst) {
        return Err("cancelled".into());
    }
    if status.success() {
        on_progress(1.0);
        Ok(())
    } else {
        let last = text.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("FFmpeg failed");
        Err(last.trim().to_string())
    }
}

// ------------------------------------------------------------------ single frames

/// The highest number already used by `<prefix>_<N>.png` in `folder` (0 when none).
pub fn highest_frame_number(folder: &Path, prefix: &str) -> usize {
    let base = format!("{}_", clean_prefix(prefix)).to_lowercase();
    let Ok(entries) = std::fs::read_dir(folder) else { return 0 };
    entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_lowercase();
            let rest = name.strip_prefix(&base)?.strip_suffix(".png")?;
            if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
                rest.parse::<usize>().ok()
            } else {
                None
            }
        })
        .max()
        .unwrap_or(0)
}

/// `<prefix>_<NN>.png`: the same pattern as the exported videos.
pub fn frame_name(folder: &Path, prefix: &str, number: usize) -> PathBuf {
    folder.join(format!("{}_{:02}.png", clean_prefix(prefix), number))
}

/// Save the picture at `time` as a full-size PNG.
pub fn export_frame(ffmpeg: &Path, input: &Path, time: f64, output: &Path) -> Result<(), String> {
    let out = ffmpeg_command(ffmpeg)
        .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-ss", &format!("{time:.6}"), "-i"])
        .arg(input)
        .args(["-frames:v", "1", "-an", "-sn", "-update", "1", "-c:v", "png", "-n"])
        .arg(output)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("couldn't start FFmpeg ({e})"))?;
    if out.status.success() && output.is_file() {
        Ok(())
    } else {
        let text = String::from_utf8_lossy(&out.stderr);
        let _ = std::fs::remove_file(output);
        Err(text.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("FFmpeg failed").trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_numbers_continue_after_existing_files() {
        let dir = std::env::temp_dir().join("cutlist-frame-names");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(highest_frame_number(&dir, "shot"), 0);
        for n in ["shot_01.png", "shot_07.png", "shot_03.mp4", "other_09.png", "shot_x.png"] {
            std::fs::write(dir.join(n), b"x").unwrap();
        }
        assert_eq!(highest_frame_number(&dir, "shot"), 7);
        assert_eq!(frame_name(&dir, "shot", 8).file_name().unwrap(), "shot_08.png");
        assert_eq!(frame_name(&dir, "shot", 123).file_name().unwrap(), "shot_123.png");
    }

    #[test]
    fn names_are_clean_and_numbered() {
        assert_eq!(clean_prefix(" my:clip? "), "my_clip_");
        assert_eq!(clean_prefix("   "), "sequence");
        let dir = std::env::temp_dir().join("cutlist-test-none");
        let p = output_name(&dir, "take", 3, 12, "mp4");
        assert_eq!(p.file_name().unwrap(), "take_03.mp4");
        let p = output_name(&dir, "take", 7, 120, "gif");
        assert_eq!(p.file_name().unwrap(), "take_007.gif");
    }

    #[test]
    fn args_cut_the_range() {
        let job = Job { start: 1.5, end: 4.0, output: PathBuf::from("o.mp4") };
        let a = build_args(Path::new("in.mov"), true, &FORMATS[0], &job);
        let ss = a.iter().position(|s| s == "-ss").unwrap();
        assert_eq!(a[ss + 1], "1.500000");
        let t = a.iter().position(|s| s == "-t").unwrap();
        assert_eq!(a[t + 1], "2.500000");
        assert!(a.contains(&"libx264".to_string()));
        let g = build_args(Path::new("in.mov"), true, &FORMATS[8], &job);
        assert!(g.contains(&"-an".to_string()));
    }

    /// Real export of every format: `cargo test -- --ignored`. Needs FFmpeg and shots/sample.mp4, made with
    /// `ffmpeg -f lavfi -i testsrc2=size=1280x720:rate=30:duration=20 -f lavfi -i sine=duration=20 -c:v libx264 -pix_fmt yuv420p -c:a aac -shortest shots/sample.mp4`.
    #[test]
    #[ignore]
    fn exports_every_format() {
        let ff = crate::media::find_ffmpeg().expect("ffmpeg");
        let input = PathBuf::from("shots/sample.mp4");
        let dir = std::env::temp_dir().join("cutlist-export-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (i, f) in FORMATS.iter().enumerate() {
            let job = Job { start: 2.0, end: 3.0, output: output_name(&dir, "t", i + 1, 9, f.extension) };
            let stop = AtomicBool::new(false);
            let mut last = 0.0;
            run_one(&ff, &input, true, f, &job, &stop, |p| last = p).unwrap_or_else(|e| panic!("{}: {e}", f.label));
            assert!(job.output.metadata().unwrap().len() > 1000, "{}", f.label);
            assert_eq!(last, 1.0);
            let info = crate::media::probe(&ff, &job.output).unwrap();
            assert!((info.duration - 1.0).abs() < 0.15, "{} lasted {}", f.label, info.duration);
        }
    }

    /// Real frame export (needs FFmpeg and shots/sample.mp4): `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn exports_a_full_size_png() {
        let ff = crate::media::find_ffmpeg().expect("ffmpeg");
        let dir = std::env::temp_dir().join("cutlist-frame-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for _ in 0..2 {
            let n = highest_frame_number(&dir, "sample") + 1;
            export_frame(&ff, Path::new("shots/sample.mp4"), 5.0, &frame_name(&dir, "sample", n)).unwrap();
        }
        assert_eq!(highest_frame_number(&dir, "sample"), 2);
        let img = image::open(dir.join("sample_02.png")).unwrap();
        assert_eq!((img.width(), img.height()), (1280, 720));
    }
}
