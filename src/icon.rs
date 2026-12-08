//! The app icon, drawn in code: a butcher's cleaver chopping film that unspools from a reel.
//! Used by build.rs (to make the .exe icon) — the running app loads the PNG it writes.

#![allow(dead_code)]

type Rgba = [f32; 4];

fn rgb(hex: u32) -> Rgba {
    [
        ((hex >> 16) & 255) as f32 / 255.0,
        ((hex >> 8) & 255) as f32 / 255.0,
        (hex & 255) as f32 / 255.0,
        1.0,
    ]
}

fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t, a[3] + (b[3] - a[3]) * t]
}

fn rot(p: (f32, f32), angle: f32) -> (f32, f32) {
    let (s, c) = angle.sin_cos();
    (p.0 * c - p.1 * s, p.0 * s + p.1 * c)
}

/// Signed distance to a rounded box centred at the origin.
fn sd_box(p: (f32, f32), half: (f32, f32), r: f32) -> f32 {
    let qx = p.0.abs() - half.0 + r;
    let qy = p.1.abs() - half.1 + r;
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

fn sd_circle(p: (f32, f32), c: (f32, f32), r: f32) -> f32 {
    ((p.0 - c.0).powi(2) + (p.1 - c.1).powi(2)).sqrt() - r
}

/// One film piece: its centre, length, tilt and the x where the frames start (so the
/// frames line up across the cuts).
struct Piece {
    cx: f32,
    cy: f32,
    len: f32,
    angle: f32,
}

const STRIP_H: f32 = 0.155;
const STRIP_Y: f32 = 0.415;

const PIECES: [Piece; 3] = [
    Piece { cx: 0.40, cy: STRIP_Y, len: 0.20, angle: 0.0 },
    Piece { cx: 0.635, cy: STRIP_Y + 0.03, len: 0.22, angle: 0.09 },
    Piece { cx: 0.875, cy: STRIP_Y + 0.075, len: 0.2, angle: 0.24 },
];

// knife placement
const KNIFE_ANGLE: f32 = -0.42;
const KNIFE_PIVOT: (f32, f32) = (0.635, 0.24);

/// Colour of the whole picture at a point (unit square, y down); alpha 0 outside.
fn shade(x: f32, y: f32) -> Rgba {
    let p = (x, y);
    let mut out: Rgba = [0.0; 4];
    macro_rules! paint {
        ($d:expr, $c:expr) => {
            if $d < 0.0 {
                out = $c;
            }
        };
    }
    let outline = rgb(0x0d0e12);

    // background tile
    let bg = mix(rgb(0x343846), rgb(0x16171c), y);
    paint!(sd_box((x - 0.5, y - 0.5), (0.47, 0.47), 0.2), bg);
    // soft spotlight behind the reel
    if sd_box((x - 0.5, y - 0.5), (0.47, 0.47), 0.2) < 0.0 {
        let glow = 1.0 - (sd_circle(p, (0.33, 0.64), 0.0) / 0.45).clamp(0.0, 1.0);
        out = mix(out, rgb(0x4a4f63), glow * 0.45);
    }

    // reel
    let rc = (0.31, 0.65);
    paint!(sd_circle(p, rc, 0.255), outline);
    let metal = mix(rgb(0xe3e6ec), rgb(0x8e939f), ((x - rc.0) + (y - rc.1)) * 1.6 + 0.5);
    paint!(sd_circle(p, rc, 0.24), metal);
    // film wound on the reel (dark band) with a highlight ring
    paint!(sd_circle(p, rc, 0.205), rgb(0x2a1c12));
    paint!(sd_circle(p, rc, 0.17), mix(rgb(0xc9ccd4), rgb(0x7d828e), ((x - rc.0) + (y - rc.1)) * 1.8 + 0.5));
    for i in 0..5 {
        let a = i as f32 * std::f32::consts::TAU / 5.0 - 1.2;
        let hc = (rc.0 + 0.1 * a.cos(), rc.1 + 0.1 * a.sin());
        paint!(sd_circle(p, hc, 0.047), outline);
        paint!(sd_circle(p, hc, 0.04), mix(rgb(0x262833), rgb(0x1b1c22), y));
    }
    paint!(sd_circle(p, rc, 0.036), outline);
    paint!(sd_circle(p, rc, 0.028), rgb(0x9aa0ab));
    paint!(sd_circle(p, rc, 0.011), outline);

    // film strip leaving the top of the reel, chopped into pieces
    let strip_start = PIECES[0].cx - PIECES[0].len / 2.0;
    for pc in PIECES.iter() {
        let local = rot((x - pc.cx, y - pc.cy), -pc.angle);
        let half = (pc.len / 2.0, STRIP_H / 2.0);
        if sd_box(local, (half.0 + 0.012, half.1 + 0.012), 0.012) < 0.0 {
            out = outline;
        }
        if sd_box(local, half, 0.006) < 0.0 {
            // position along the uncut strip, so frames continue across cuts
            let u = local.0 + pc.cx - strip_start;
            let v = local.1;
            let edge = STRIP_H / 2.0 - 0.034;
            let mut c = rgb(0x3a2615);
            if v.abs() < edge {
                // picture frames
                let fw = 0.085;
                let fu = (u.rem_euclid(fw)) / fw;
                if fu > 0.12 {
                    let warm = mix(rgb(0xffcf6a), rgb(0xe0782e), (v / edge + 1.0) / 2.0);
                    c = mix(warm, rgb(0xfff1c4), (1.0 - ((fu - 0.56).abs() * 3.0)).clamp(0.0, 1.0) * 0.35);
                }
            } else {
                // sprocket holes
                let su = (u.rem_euclid(0.042)) / 0.042;
                let sv = (v.abs() - edge) / 0.034;
                if su > 0.3 && su < 0.75 && sv > 0.28 && sv < 0.72 {
                    c = rgb(0xf4ead2);
                }
            }
            out = c;
        }
    }

    // cleaver, chopping into the first cut
    let k = rot((x - KNIFE_PIVOT.0, y - KNIFE_PIVOT.1), -KNIFE_ANGLE);
    // handle (wood) off the back of the spine, with rivets
    let hc = (0.33, -0.055);
    let hl = rot((k.0 - hc.0, k.1 - hc.1), 0.0);
    if sd_box(hl, (0.16, 0.05), 0.045) < 0.0 {
        out = outline;
    }
    if sd_box(hl, (0.148, 0.038), 0.035) < 0.0 {
        out = mix(rgb(0x9a5a2e), rgb(0x4e2a14), (hl.1 + 0.038) / 0.076);
        for rx in [-0.07, 0.0, 0.07] {
            if sd_circle(hl, (rx, 0.0), 0.014) < 0.0 {
                out = rgb(0xe8dcbc);
            }
        }
    }
    // bolster
    if sd_box((k.0 - 0.17, k.1 + 0.055), (0.022, 0.058), 0.01) < 0.0 {
        out = outline;
    }
    if sd_box((k.0 - 0.17, k.1 + 0.055), (0.013, 0.048), 0.006) < 0.0 {
        out = mix(rgb(0xc8ccd4), rgb(0x6d727d), (k.1 + 0.1) / 0.1);
    }
    // broad blade
    let bc = (-0.03, 0.035);
    let bl = (k.0 - bc.0, k.1 - bc.1);
    let bhalf = (0.19, 0.14);
    if sd_box(bl, (bhalf.0 + 0.014, bhalf.1 + 0.014), 0.03) < 0.0 {
        out = outline;
    }
    if sd_box(bl, bhalf, 0.02) < 0.0 {
        let t = (bl.1 + bhalf.1) / (2.0 * bhalf.1);
        let mut c = mix(rgb(0xb4bac5), rgb(0xe9edf3), t * 1.2);
        // sharpened bevel along the edge
        if t > 0.8 {
            c = mix(rgb(0xf7f9fc), rgb(0xffffff), (t - 0.8) * 5.0);
        }
        // a glint streak
        let g = (bl.0 * 0.7 + bl.1 - 0.02).abs();
        if g < 0.018 {
            c = mix(c, rgb(0xffffff), 0.6);
        }
        out = c;
        // hanging hole near the spine
        let hole = (-0.125, -0.075);
        if sd_circle(bl, hole, 0.033) < 0.0 {
            out = outline;
        }
        if sd_circle(bl, hole, 0.024) < 0.0 {
            out = mix(rgb(0x343846), rgb(0x16171c), y);
        }
    }

    // little film chips flying off the cut
    for (cx, cy, r, a) in [(0.6, 0.62, 0.022, 0.5f32), (0.66, 0.68, 0.016, -0.3), (0.55, 0.69, 0.013, 0.9)] {
        let l = rot((x - cx, y - cy), a);
        if sd_box(l, (r + 0.008, r * 0.7 + 0.008), 0.004) < 0.0 {
            out = outline;
        }
        if sd_box(l, (r, r * 0.7), 0.003) < 0.0 {
            out = rgb(0xf0a248);
        }
    }

    out
}

/// The icon as straight-alpha RGBA, `size`×`size`, 4×4 supersampled.
pub fn render(size: u32) -> Vec<u8> {
    let n = 4;
    let mut px = Vec::with_capacity((size * size * 4) as usize);
    for j in 0..size {
        for i in 0..size {
            let mut acc = [0.0f32; 4];
            for sj in 0..n {
                for si in 0..n {
                    let x = (i as f32 + (si as f32 + 0.5) / n as f32) / size as f32;
                    let y = (j as f32 + (sj as f32 + 0.5) / n as f32) / size as f32;
                    let c = shade(x, y);
                    acc[0] += c[0] * c[3];
                    acc[1] += c[1] * c[3];
                    acc[2] += c[2] * c[3];
                    acc[3] += c[3];
                }
            }
            let samples = (n * n) as f32;
            let a = acc[3] / samples;
            let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            if a > 0.0 {
                px.extend_from_slice(&[to8(acc[0] / acc[3]), to8(acc[1] / acc[3]), to8(acc[2] / acc[3]), to8(a)]);
            } else {
                px.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    px
}
