//! The black hole of a loose send: a well seen from above, three arms of particles spiralling
//! into a black centre; a dropped file spins, shrinks and is gone (the prototype's `holeStart`).
use super::{Canvas, PALETTE, Rng};

const N: usize = 520;
/// A file falls for 1.15 s.
const FALL: f32 = 1.15;

struct P { r: f32, a: f32, c: [u8; 3], s: f32 }
struct Thrown { t: f32, a0: f32 }

pub struct Hole { ps: Vec<P>, thrown: Vec<Thrown>, rng: Rng, boost: f32, over: bool }

impl Hole {
    pub fn new(seed: u64) -> Hole {
        let mut rng = Rng::new(seed);
        let ps = (0..N).map(|i| {
            let r = 14.0 + rng.next().powf(0.7) * 150.0;
            P { r, a: (i % 3) as f32 * 2.094 + r.ln() * 2.2 + rng.next() * 0.9, c: PALETTE[i % PALETTE.len()], s: 0.55 + rng.next() * 0.9 }
        }).collect();
        Hole { ps, thrown: vec![], rng, boost: 1.0, over: false }
    }

    /// One more file falls in.
    pub fn throw(&mut self) { let a0 = self.rng.next() * std::f32::consts::TAU; self.thrown.push(Thrown { t: 0.0, a0 }) }
    /// Files dragged over the box: the spiral speeds up (2.2×).
    pub fn set_over(&mut self, over: bool) { self.over = over }
    pub fn falling(&self) -> usize { self.thrown.len() }
    /// Something is happening: a drag over it, a file falling, or the spin still slowing down.
    pub fn busy(&self) -> bool { self.over || !self.thrown.is_empty() || self.boost > 1.01 }

    pub fn step(&mut self, dt: f32) {
        self.boost = (if self.over { 2.2 } else { 1.0f32 }).max(1.0 + (self.boost - 1.0) * 0.3f32.powf(dt));
        let b = self.boost;
        for p in &mut self.ps {
            p.a += dt * b * (0.5 + 30.0 / p.r);
            p.r -= dt * b * (5.0 + 260.0 / p.r);
            if p.r < 9.0 { p.r = 150.0 + self.rng.next() * 14.0; p.a = self.rng.next() * std::f32::consts::TAU }
        }
        for f in &mut self.thrown { f.t += dt }
        self.thrown.retain(|f| f.t < FALL);
    }

    /// Centre at the middle of `c`; 352×352 in the prototype (rim 172).
    pub fn draw(&self, c: &mut Canvas) {
        let (cx, cy) = (c.w as f32 / 2.0, c.h as f32 / 2.0);
        c.radial(cx, cy, 172.0, &[(0.0, [0, 0, 0], 1.0), (0.12, [0, 0, 0], 1.0), (0.42, [6, 30, 90], 0.55), (0.75, [10, 80, 200], 0.16), (1.0, [10, 90, 220], 0.0)]);
        for p in &self.ps {
            let d = ((p.r - 9.0) / 150.0).min(1.0);
            let size = p.s * (0.9 + 3.4 * d);
            c.dot(cx + p.a.cos() * p.r, cy + p.a.sin() * p.r, size, p.c, (d * 1.5).min(1.0) * 0.95);
        }
        for f in &self.thrown {
            let q = (f.t / FALL).min(1.0);
            let e = q * q * (3.0 - 2.0 * q);
            let (r, a, sc) = (165.0 * (1.0 - e), f.a0 + e * 5.5, 1.0 - 0.9 * e);
            file(c, cx + a.cos() * r, cy + a.sin() * r, a * 1.4, sc, 1.0 - q * q);
        }
    }
}

/// A sheet of paper (22×28, three grey lines) at (x, y), turned by `rot` and scaled by `sc`.
fn file(c: &mut Canvas, x: f32, y: f32, rot: f32, sc: f32, alpha: f32) {
    let (cr, sr) = (rot.cos(), rot.sin());
    let half = 18.0 * sc;
    for py in (y - half) as i32..=(y + half) as i32 { for px in (x - half) as i32..=(x + half) as i32 {
        let (dx, dy) = ((px as f32 + 0.5 - x) / sc, (py as f32 + 0.5 - y) / sc);
        let (lx, ly) = (dx * cr + dy * sr, -dx * sr + dy * cr);
        if lx.abs() > 11.0 || ly.abs() > 14.0 { continue }
        let line = (-6.0..6.0).contains(&lx) && [(-4.0, 12.0), (1.0, 12.0), (6.0, 8.0)].iter().any(|&(ty, w)| ly >= ty && ly < ty + 1.6 && lx < -6.0 + w);
        c.over(px, py, if line { [159, 166, 178] } else { [245, 245, 247] }, alpha);
    } }
}
