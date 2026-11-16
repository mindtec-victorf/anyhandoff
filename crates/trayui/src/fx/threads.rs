//! The pairing threads: 7 strands braid from the asker's orb toward the contact's (the
//! prototype's `thrStart`). Calling: blue, slow, each tip reaching and receding on its own.
//! On screen: they reach the other side. Paired: green and faster. Failed: they recede and fade.
use super::{Canvas, hsl};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ThreadGoal { Calling, OnScreen, Paired, Failed }

#[derive(Clone, Copy)]
struct V { reach: f32, green: f32, speed: f32, alpha: f32 }

pub struct Threads { hue: f32, v: V, g: V, search: bool, ph: f32 }

const STRANDS: usize = 7;
const AMP: f32 = 18.0;

impl Threads {
    pub fn new(hue: f32) -> Threads {
        Threads { hue, v: V { reach: 0.0, green: 0.0, speed: 1.0, alpha: 1.0 }, g: V { reach: 0.55, green: 0.0, speed: 1.0, alpha: 1.0 }, search: true, ph: 0.0 }
    }

    pub fn set_goal(&mut self, goal: ThreadGoal) {
        let (reach, green, speed, alpha) = match goal {
            ThreadGoal::Calling => (0.55, 0.0, 1.0, 1.0),
            ThreadGoal::OnScreen => (1.0, 0.0, 1.0, 1.0),
            ThreadGoal::Paired => (1.0, 1.0, 2.4, 1.0),
            ThreadGoal::Failed => (0.0, 0.0, 1.0, 0.0),
        };
        self.g = V { reach, green, speed, alpha };
        self.search = goal == ThreadGoal::Calling;
    }

    /// A failed call's threads have receded and faded: nothing left to draw.
    pub fn faded(&self) -> bool { self.g.alpha == 0.0 && self.v.alpha < 0.01 }

    pub fn step(&mut self, dt: f32) {
        let e = (dt * 2.2).min(1.0);
        let ease = |v: &mut f32, g: f32| *v += (g - *v) * e;
        ease(&mut self.v.reach, self.g.reach); ease(&mut self.v.green, self.g.green);
        ease(&mut self.v.speed, self.g.speed); ease(&mut self.v.alpha, self.g.alpha);
        self.ph += dt * self.v.speed;
    }

    /// Orbs at x 46 and w-46 on the middle line; 464×240 in the prototype.
    pub fn draw(&self, c: &mut Canvas) {
        let (x0, x1, cy) = (46.0, c.w as f32 - 46.0, c.h as f32 / 2.0);
        let (v, ph) = (self.v, self.ph);
        let reach = (v.reach + if self.search { 0.05 * (ph * 1.5).sin() } else { 0.0 }).clamp(0.0, 1.0);
        let m = reach.powi(5);
        let h = self.hue + (145.0 - self.hue) * v.green;
        let rgb = hsl(h, 1.0, (64.0 + 6.0 * v.green) / 100.0);
        c.glow(x0, cy, 26.0, hsl(h, 1.0, 0.62), v.alpha);
        c.glow(x1, cy, 26.0, hsl(205.0 + (145.0 - 205.0) * v.green, 1.0, 0.62), m.max(0.12) * v.alpha);
        for s in 0..STRANDS {
            let sf = s as f32;
            // each strand reaches its own length; the spread closes as the link completes
            let rs = reach * (1.0 - (1.0 - m) * 0.34 * (0.5 + 0.5 * (ph * (0.8 + sf * 0.21) + sf * 2.3).sin()));
            let ms = rs.powi(5);
            let xe = x0 + (x1 - x0) * rs;
            let a = 0.45 * v.alpha;
            let pts: Vec<[f32; 2]> = (0..=56).map(|j| {
                let u = j as f32 / 56.0;
                let env = (1.0 - ms) * (std::f32::consts::PI * u / 2.0).sin() + ms * (std::f32::consts::PI * u).sin();
                let y = cy + AMP * env * (u * std::f32::consts::PI * 3.0 - ph * 2.2 + sf * std::f32::consts::TAU / STRANDS as f32).sin() * (0.7 + 0.3 * (ph * 0.6 + sf * 1.7).sin());
                [x0 + (xe - x0) * u, y]
            }).collect();
            let f0 = 1.0 - 0.45 * (1.0 - ms);
            let span = (xe - x0).max(1.0);
            c.stroke(&pts, 2.2, |x| {
                let u = ((x - x0) / span).clamp(0.0, 1.0);
                let k = if u <= f0 { 1.0 } else { 1.0 + (ms - 1.0) * (u - f0) / (1.0 - f0).max(1e-6) };
                (rgb, a * k)
            });
        }
    }
}
