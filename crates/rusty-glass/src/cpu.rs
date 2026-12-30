//! The same surfaces without a graphics card, for the first frames of a window. What `glass.wgsl`
//! says about a pixel is said here once more.

use std::ops::Range;

use rune::render::CpuEffectSite;

use crate::colour;
use crate::render::{BLEED, Draw, Shape};
use crate::shape::Body;

fn smoothstep(from: f32, to: f32, v: f32) -> f32 {
    let t = ((v - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Paints the group at `site`.
pub(crate) fn paint(site: &mut CpuEffectSite<'_>, draw: &Draw) {
    let k = site.scale;
    let bleed = BLEED * k;
    let [left, top, width, height] = site.scissor;
    for shape in &draw.shapes {
        let [cx, cy, w, h] = shape.rect;
        let body = Body {
            centre: [cx, cy],
            half: [w, h],
            radii: shape.radii,
        };
        let down = (cy - h - bleed, cy + h + bleed);
        let across = (cx - w - bleed, cx + w + bleed);
        for y in within(down, site.origin[1], top..top + height) {
            for x in within(across, site.origin[0], left..left + width) {
                let p = [centre(x) + site.origin[0], centre(y) + site.origin[1]];
                let distance = body.distance(p);
                if distance > bleed {
                    continue;
                }
                let clip = site.clip_alpha(p);
                if clip <= 0.0 {
                    continue;
                }
                let paint = pixel(p, distance, &body, shape, draw.border, k);
                site.target.blend_over_rgba(x, y, paint.map(|v| v * clip));
            }
        }
    }
}

/// Those of `pixels` that lie between two places. The first pixel is at `origin`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a place before the first pixel becomes the first, one far behind the last the last"
)]
fn within((from, to): (f32, f32), origin: f32, pixels: Range<u32>) -> Range<u32> {
    let first = (from - origin).floor() as u32;
    let last = (to - origin).ceil() as u32;
    first.max(pixels.start)..last.min(pixels.end)
}

/// See `fall` in the shader.
fn fall(distance: f32, width: f32) -> f32 {
    1.0 / (1.0 + (distance / width).clamp(-40.0, 40.0).exp())
}

/// Premultiplied colour of one piece at `p`.
fn pixel(p: [f32; 2], distance: f32, body: &Body, shape: &Shape, border: f32, k: f32) -> [f32; 4] {
    let [tr, tg, tb, presence] = shape.tone;
    let [ir, ig, ib, hover] = shape.ink;
    let [lifted, high, ..] = shape.lift;
    let cover = (0.5 - distance).clamp(0.0, 1.0);
    let mut shade = 0.0;
    if cover < 1.0 && lifted > 0.0 {
        let below = body.distance([p[0], p[1] - lerp(2.0, 4.0, high) * k]);
        shade = lerp(0.20, 0.24, high) * fall(below, lerp(2.4, 4.0, high) * k)
            + 0.14 * fall(distance, k);
        let bleed = BLEED * k;
        shade *= lifted * presence * (1.0 - smoothstep(bleed * 0.6, bleed, distance));
    }
    let ink = [ir, ig, ib];
    let mut e = colour::mix([tr, tg, tb], ink, hover);
    let [rx, ry, radius, opacity] = shape.ripple;
    if opacity > 0.0 {
        let soft = (radius * 0.25).max(1.0);
        let away = (p[0] - rx).hypot(p[1] - ry);
        let wave = 1.0 - smoothstep(radius - soft, radius, away);
        e = colour::mix(e, ink, opacity * wave);
    }
    if border > 0.0 {
        e = colour::mix(e, ink, (border * k + distance + 0.5).clamp(0.0, 1.0));
    }
    let alpha = cover * presence;
    let [r, g, b] = e.map(|v| v * alpha);
    [r, g, b, alpha + (1.0 - alpha) * shade]
}

#[expect(
    clippy::cast_precision_loss,
    reason = "pixels of a window, exact up to 16 million"
)]
fn centre(pixel: u32) -> f32 {
    pixel as f32 + 0.5
}
