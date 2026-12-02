//! The particle cloud: 700 dots on a sphere that turn in 3D and converge from a wide spread
//! (the prototype's `orbStart`).
use super::{Canvas, PALETTE, Rng};

const N: usize = 700;

struct P { x: f32, y: f32, z: f32, sx: f32, sy: f32, sz: f32, c: [u8; 3], ph: f32 }

pub struct Orb { ps: Vec<P> }

impl Orb {
    pub fn new(seed: u64) -> Orb {
        let mut r = Rng::new(seed);
        let ps = (0..N).map(|i| {
            let y = 1.0 - 2.0 * (i as f32 + 0.5) / N as f32;
            let (rr, th) = ((1.0 - y * y).sqrt(), i as f32 * 2.39996);
            let shell = if r.next() < 0.82 { 0.86 + r.next() * 0.14 } else { r.next().cbrt() * 0.85 };
            let mut spread = || 1.3 + r.next() * 1.7;
            let (sx, sy, sz) = (th.cos() * rr * spread(), y * spread(), th.sin() * rr * spread());
            P { x: th.cos() * rr * shell, y: y * shell, z: th.sin() * rr * shell, sx, sy, sz, c: PALETTE[i % PALETTE.len()], ph: r.next() * 6.28 }
        }).collect();
        Orb { ps }
    }

    /// `t` in seconds; `k` from 0 (spread) to 1 (sphere). Radius 86 on a 240 canvas, scaled to `c`.
    pub fn draw(&self, c: &mut Canvas, t: f32, k: f32) {
        let w = c.w as f32;
        let (half, r) = (w / 2.0, 86.0 * w / 240.0);
        let (ry, rx) = (spin(t, k), 0.38f32);
        let (cy, sy, cx, sx) = (ry.cos(), ry.sin(), rx.cos(), rx.sin());
        c.glow(half, half, r * 1.15, PALETTE[0], 0.22 * k);
        for p in &self.ps {
            let wob = 1.0 + 0.045 * (t * 1.6 + p.ph).sin();
            let (x, y, z) = (p.sx + (p.x * wob - p.sx) * k, p.sy + (p.y * wob - p.sy) * k, p.sz + (p.z * wob - p.sz) * k);
            let (xx, mut zz) = (x * cy + z * sy, -x * sy + z * cy);
            let yy = y * cx - zz * sx;
            zz = y * sx + zz * cx;
            let f = 2.6 / (2.6 + zz.max(-2.2));
            let d = ((1.0 - zz) / 2.0).max(0.0);
            let a = ((0.18 + 0.82 * d) * (0.3 + 0.7 * k) * 1.2).min(1.0) * (0.75 + 0.25 * (t * 3.0 + p.ph).sin());
            let size = ((1.6 + 3.0 * d) * f).max(0.8) * w / 240.0;
            c.dot(half + xx * r * f, half + yy * r * f, size, p.c, a);
        }
    }
}

/// The orb's turn around its vertical axis, in radians, at time `t` with gathering `k`: a steady 0.35 rad/s,
/// plus up to 0.9 rad more while the particles gather, so the speed never depends on how long the clock has run.
pub fn spin(t: f32, k: f32) -> f32 { 0.35 * t - 0.9 * (1.0 - k) }
