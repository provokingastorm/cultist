# Cutlist — mechanics sheet

Cutlist is a streamlined take on the original editor (a Rust/egui video editor, as its own
source paths show: `crates\ui-egui\...`, `crates\export\...`, `crates\engine\src\marker_export.rs`).
Values below were read from the original program `filmcraft.exe`. Its text is referenced
through computed pointers, so the static cross-reference tools found no function that uses the
range strings (see "Unknowns"); addresses given are of the strings themselves, with the
evidence id that found them.

## Timeline and markers

| Rule | Value | Source |
|---|---|---|
| Timelines | exactly one | the person's request |
| A sequence = start marker + end marker | — | the person's request; original has "Add Range Marker" / "mark an In and an Out point first" (string 0x144a44ac4) |
| End must be after start | at least 1 frame | original: "custom range: end must be after start", "the duration must be positive" (string 0x144a40f46, 0x144a44a3a) |
| Sequences may not overlap | refused; edges stop at neighbours; touching allowed | the person's request (the original allows overlapping markers — not confirmed, estimated) |
| Most sequences | 100 000 | original: "too many markers (maximum 100000)" (string 0x144a41bd6) |
| Marker times snap to | the video's frame grid (1 / fps) | estimated (original works in frames/ticks) |
| Keys | I = set start, O = set end, Space = play/pause, ←/→ = 1 frame, Shift+←/→ = 1 s, Home/End, Delete | original menu names "Mark In", "Mark Out", "Add Marker" (string 0x144a4f6fe, 0x144a34f60); key letters estimated from common editors |

## Export

| Setting | Value | Source |
|---|---|---|
| Sequences exported per press | every ticked sequence, one after another | the person's request; original "partOfBatch" setting (string 0x144a2af10) |
| Range per export | custom start/end seconds | original Export Media `"range":"entire|inOut|workArea|custom","startSeconds","endSeconds"` (string 0x144a4f9f8) |
| File name | `<prefix>_<NN>.<ext>`, numbered in timeline order, at least 2 digits; never overwrites (adds " (2)") | estimated; original Project Manager defaults to `"overwrite":bool=false` (string 0x144a45b50) |
| Default prefix | the video's file name | estimated |
| Default folder | the video's folder | estimated |
| Format names | H.264, H.265 (HEVC), AV1, Apple ProRes, Avid DNxHR, QuickTime (Motion JPEG), Animated GIF | original format list (string 0x144a6af88 / 0x144a376b5) |
| Quality (CRF) | 23 (range 0..51) | original `"crf":0..51=23` (string 0x144a4f9f8) |
| H.264 / HEVC / AV1 audio | AAC 320 kbps | original presets "AAC 320 kbps" (string 0x144a708d0) |
| ProRes / DNxHR / MJPEG audio | 24-bit 48 kHz PCM | original presets "24-bit 48 kHz PCM" (string 0x144a708d0) |
| ProRes profile | ProRes 422 (standard) | original preset "Apple ProRes 422 — QuickTime, ProRes 422" (string 0x144a708d0) |
| DNxHR profile | DNxHR HQ, 8-bit 4:2:2 | original preset "Avid DNxHR HQ (8-bit 4:2:2)" (string 0x144a708d0) |
| Animated GIF | fits in 640×360, 15 fps, loops | original preset "Animated GIF 640×360 — Looping GIF, 640×360 at 15 fps" (string 0x144a708d0) |
| WebM VP9 / MKV H.264 | extra common containers, Opus 192 kbps for WebM | estimated (the original decodes WebM/MKV; it has no WebM export) |
| Motion JPEG quality | `-q:v 2` | estimated (original JPEG stills use quality 90) |
| Progress | per sequence and overall, weighted by length | original shows job progress ("status.job.progress", string in `crates\ui-egui\src\app\frame.rs`); weighting estimated |
| Cancel | stops the current file, deletes it, stops the batch | original "Cancel Job" (string 0x144a4f9f8) |

## Export Frame

| Rule | Value | Source |
|---|---|---|
| Enabled | only when a video is loaded and paused (not playing, not exporting) | the person's request |
| File | full-size PNG of the picture at the playhead | the person's request; original still formats png, jpeg, tiff, bmp (string 0x144a6af88) |
| Name | `<prefix>_<NN>.png` in the "Save to" folder, like the videos | the person's request |
| Numbering | each export is one higher than the last (per folder and prefix); starts after the highest `<prefix>_<N>.png` already there, so nothing is replaced | the person's request; starting after existing files estimated |

## How video is read and written

The original decodes and encodes with its own code plus Media Foundation / NVENC. Cutlist uses
the FFmpeg program installed on the computer for both (found next to Cutlist, on the PATH, or
picked with "Locate FFmpeg…"). Playback shows pictures only (no sound) — a simplification.

## Unknowns

* Which function checks export ranges, and whether the original lets range markers overlap:
  no static references to the strings were found (evidence
  ev_309730368d63e40100efac2b9d12178bb0f0f09a7b7b4651bbd76938673017f5). Overlap is refused here
  because the person asked for it.
