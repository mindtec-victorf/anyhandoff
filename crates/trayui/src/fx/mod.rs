//! A tiny software renderer for the tray's effects: soft dots that add up their light, drawn
//! into an RGBA buffer the UI shows as an image. Pure and toolkit-free, so it is tested here.
pub mod hole;
pub mod orb;
pub mod threads;

/// The prototype's particle colours: #0A84FF #3FA9FF #64D2FF #5E5CE6 #9BE3FF.
pub const PALETTE: [[u8; 3]; 5] = [[10, 132, 255], [63, 169, 255], [100, 210, 255], [94, 92, 230], [155, 227, 255]];

/// Light accumulates: `rgba` holds premultiplied colour (like canvas `lighter`), `straight()`
/// hands the UI ordinary RGBA.
pub struct Canvas { pub w: u32, pub h: u32, pub rgba: Vec<u8> }

impl Canvas {
    pub fn new(w: u32, h: u32) -> Canvas { Canvas { w, h, rgba: vec![0; (w * h * 4) as usize] } }
    pub fn clear(&mut self) { self.rgba.fill(0) }
    pub fn alpha_at(&self, x: u32, y: u32) -> u8 { if x < self.w && y < self.h { self.rgba[((y * self.w + x) * 4 + 3) as usize] } else { 0 } }

    /// Adds `a` (0..1) of `rgb` at one pixel.
    fn add(&mut self, x: i32, y: i32, rgb: [u8; 3], a: f32) {
        if a <= 0.0 || x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 { return }
        let i = ((y as u32 * self.w + x as u32) * 4) as usize;
        for k in 0..3 { self.rgba[i + k] = (self.rgba[i + k] as f32 + rgb[k] as f32 * a).min(255.0) as u8 }
        self.rgba[i + 3] = (self.rgba[i + 3] as f32 + 255.0 * a).min(255.0) as u8;
    }

    /// Radial falloff `f(d)` (d = distance / radius) splatted around (x, y).
    fn splat(&mut self, x: f32, y: f32, radius: f32, rgb: [u8; 3], alpha: f32, f: impl Fn(f32) -> f32) {
        let r = radius.max(0.5);
        let (x0, x1, y0, y1) = ((x - r).floor() as i32, (x + r).ceil() as i32, (y - r).floor() as i32, (y + r).ceil() as i32);
        for py in y0..=y1 { for px in x0..=x1 {
            let d = ((px as f32 + 0.5 - x).hypot(py as f32 + 0.5 - y)) / r;
            if d < 1.0 { self.add(px, py, rgb, alpha * f(d)) }
        } }
    }

    /// The prototype's soft dot: solid to 45 % of the radius, then fading out; `size` is its width.
    pub fn dot(&mut self, x: f32, y: f32, size: f32, rgb: [u8; 3], alpha: f32) {
        self.splat(x, y, size / 2.0, rgb, alpha, |d| if d < 0.45 { 1.0 } else { 1.0 - (d - 0.45) / 0.55 })
    }

    /// A radial glow: `rgb` at the centre fading linearly to nothing at `radius`.
    pub fn glow(&mut self, x: f32, y: f32, radius: f32, rgb: [u8; 3], alpha: f32) { self.splat(x, y, radius, rgb, alpha, |d| 1.0 - d) }

    /// Paints over what is there (canvas `source-over`): `a` of `rgb` covers the pixel.
    pub fn over(&mut self, x: i32, y: i32, rgb: [u8; 3], a: f32) {
        if a <= 0.0 || x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 { return }
        let i = ((y as u32 * self.w + x as u32) * 4) as usize;
        let a = a.min(1.0);
        for k in 0..3 { self.rgba[i + k] = (rgb[k] as f32 * a + self.rgba[i + k] as f32 * (1.0 - a)) as u8 }
        self.rgba[i + 3] = (255.0 * a + self.rgba[i + 3] as f32 * (1.0 - a)) as u8;
    }

    /// A radial gradient painted over the canvas: `stops` are (offset 0..1, colour, alpha).
    pub fn radial(&mut self, cx: f32, cy: f32, radius: f32, stops: &[(f32, [u8; 3], f32)]) {
        let r = radius.ceil() as i32;
        for py in (cy as i32 - r)..=(cy as i32 + r) { for px in (cx as i32 - r)..=(cx as i32 + r) {
            let d = (px as f32 + 0.5 - cx).hypot(py as f32 + 0.5 - cy) / radius;
            if d >= 1.0 { continue }
            let j = stops.iter().position(|s| s.0 >= d).unwrap_or(stops.len() - 1).max(1);
            let (a, b) = (stops[j - 1], stops[j]);
            let u = ((d - a.0) / (b.0 - a.0).max(1e-6)).clamp(0.0, 1.0);
            let mix = |x: f32, y: f32| x + (y - x) * u;
            let rgb = [0, 1, 2].map(|k| mix(a.1[k] as f32, b.1[k] as f32) as u8);
            self.over(px, py, rgb, mix(a.2, b.2));
        } }
    }

    /// A stroke through `pts` (light adds, as canvas `lighter`); `paint(x)` gives colour and alpha
    /// along x, for the prototype's fading tips. Each pixel takes the stroke once, even at joints.
    pub fn stroke(&mut self, pts: &[[f32; 2]], width: f32, paint: impl Fn(f32) -> ([u8; 3], f32)) {
        if pts.len() < 2 { return }
        let pad = width / 2.0 + 1.0;
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for p in pts { x0 = x0.min(p[0]); y0 = y0.min(p[1]); x1 = x1.max(p[0]); y1 = y1.max(p[1]); }
        let (bx, by) = ((x0 - pad).floor().max(0.0) as i32, (y0 - pad).floor().max(0.0) as i32);
        let (bw, bh) = (((x1 + pad).ceil() as i32 - bx + 1).max(1), ((y1 + pad).ceil() as i32 - by + 1).max(1));
        let mut cov = vec![0f32; (bw * bh) as usize];
        for seg in pts.windows(2) {
            let ([ax, ay], [qx, qy]) = (seg[0], seg[1]);
            let (sx0, sx1) = ((ax.min(qx) - pad).floor() as i32, (ax.max(qx) + pad).ceil() as i32);
            let (sy0, sy1) = ((ay.min(qy) - pad).floor() as i32, (ay.max(qy) + pad).ceil() as i32);
            let (dx, dy) = (qx - ax, qy - ay);
            let len2 = (dx * dx + dy * dy).max(1e-6);
            for py in sy0.max(by)..=sy1.min(by + bh - 1) { for px in sx0.max(bx)..=sx1.min(bx + bw - 1) {
                let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
                let u = (((cx - ax) * dx + (cy - ay) * dy) / len2).clamp(0.0, 1.0);
                let dist = (cx - ax - u * dx).hypot(cy - ay - u * dy);
                let c = (width / 2.0 + 0.5 - dist).clamp(0.0, 1.0);
                let i = ((py - by) * bw + (px - bx)) as usize;
                if c > cov[i] { cov[i] = c }
            } }
        }
        for y in 0..bh { for x in 0..bw {
            let c = cov[(y * bw + x) as usize];
            if c > 0.0 { let (rgb, a) = paint((bx + x) as f32 + 0.5); self.add(bx + x, by + y, rgb, a * c) }
        } }
    }

    /// Sum of each channel in a region, for tests that look at colour.
    pub fn rgb_sum_in(&self, xs: std::ops::Range<u32>, ys: std::ops::Range<u32>) -> (u64, u64, u64) {
        let mut s = (0, 0, 0);
        for y in ys { for x in xs.clone() {
            if x >= self.w || y >= self.h { continue }
            let i = ((y * self.w + x) * 4) as usize;
            s.0 += self.rgba[i] as u64; s.1 += self.rgba[i + 1] as u64; s.2 += self.rgba[i + 2] as u64;
        } }
        s
    }

    /// Ordinary (straight) RGBA for the screen.
    pub fn straight(&self) -> Vec<u8> {
        let mut out = self.rgba.clone();
        for p in out.chunks_exact_mut(4) {
            if p[3] > 0 { for k in 0..3 { p[k] = ((p[k] as u32 * 255) / p[3] as u32).min(255) as u8 } }
        }
        out
    }
}

/// A person's little orb, the prototype's `.mo`: a black disc with their colour glowing from the
/// centre (58 % → 48 % at .55 → 40 % at .15 → clear at 80 %) and a faint white rim. `size` px square.
pub fn person_orb(hue: f32, size: u32) -> Canvas {
    let mut c = Canvas::new(size, size);
    let r = size as f32 / 2.0;
    c.radial(r, r, r, &[(0.0, [0, 0, 0], 1.0), (1.0, [0, 0, 0], 1.0)]);
    c.radial(r, r, r, &[(0.0, hsl(hue, 1.0, 0.58), 1.0), (0.38, hsl(hue, 1.0, 0.48), 0.55), (0.62, hsl(hue, 1.0, 0.40), 0.15), (0.8, hsl(hue, 1.0, 0.40), 0.0), (1.0, [0, 0, 0], 0.0)]);
    let rim: Vec<[f32; 2]> = (0..=64).map(|i| { let a = i as f32 / 64.0 * std::f32::consts::TAU; [r + (r - 0.75) * a.cos(), r + (r - 0.75) * a.sin()] }).collect();
    c.stroke(&rim, 1.0, |_| ([255, 255, 255], 0.2));
    c
}

/// CSS `hsl(h s% l%)` with `s` and `l` in 0..1.
pub fn hsl(h: f32, s: f32, l: f32) -> [u8; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = (h.rem_euclid(360.0)) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 { 0 => (c, x, 0.0), 1 => (x, c, 0.0), 2 => (0.0, c, x), 3 => (0.0, x, c), 4 => (x, 0.0, c), _ => (c, 0.0, x) };
    let m = l - c / 2.0;
    [r, g, b].map(|v| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8)
}

/// xorshift64: the same seed always draws the same cloud (spec §11: particles from the keys).
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Rng { Rng(seed.max(1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1) }
    /// Uniform in [0, 1).
    pub fn next(&mut self) -> f32 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; (self.0 >> 40) as f32 / (1u64 << 24) as f32 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::orb::Orb;

    #[test] fn the_orb_turns_as_fast_late_as_early() {
        let step = |t: f32| super::orb::spin(t + 0.05, 0.3) - super::orb::spin(t, 0.25);
        assert!((step(1.0) - step(5000.0)).abs() < 1e-2, "{} vs {}", step(1.0), step(5000.0));
        assert!(step(5000.0) < 0.2, "a frame of gathering turns little: {}", step(5000.0));
    }

    #[test] fn a_dot_lights_its_center_and_fades_out() {
        let mut c = Canvas::new(32, 32); c.dot(16.0, 16.0, 8.0, [10, 132, 255], 1.0);
        assert!(c.alpha_at(16, 16) > 200 && c.alpha_at(16, 16 + 6) < c.alpha_at(16, 16) && c.alpha_at(0, 0) == 0);
    }
    #[test] fn light_adds_up() {
        let (mut a, mut b) = (Canvas::new(8, 8), Canvas::new(8, 8));
        a.dot(4.0, 4.0, 6.0, [40, 40, 40], 0.5); b.dot(4.0, 4.0, 6.0, [40, 40, 40], 0.5); b.dot(4.0, 4.0, 6.0, [40, 40, 40], 0.5);
        assert!(b.rgba[(4 * 8 + 4) * 4] > a.rgba[(4 * 8 + 4) * 4]);
    }
    #[test] fn the_same_key_gives_the_same_cloud() {
        let (mut a, mut b) = (Canvas::new(240, 240), Canvas::new(240, 240));
        Orb::new(42).draw(&mut a, 1.0, 1.0); Orb::new(42).draw(&mut b, 1.0, 1.0);
        assert_eq!(a.rgba, b.rgba);
    }
    #[test] fn the_cloud_converges_into_a_sphere() {
        // lit pixels farther than R*1.2 from the centre: many while spread, almost none at k=1
        let far = |k| { let mut c = Canvas::new(240, 240); Orb::new(7).draw(&mut c, 0.5, k);
            (0..240).flat_map(|y| (0..240).map(move |x| (x, y))).filter(|&(x, y)| { let (dx, dy) = (x as f32 - 120.0, y as f32 - 120.0); (dx * dx + dy * dy).sqrt() > 86.0 * 1.2 && c.alpha_at(x, y) > 40 }).count() };
        assert!(far(0.0) > 10 * far(1.0).max(1));
    }
    use super::hole::Hole;
    use super::threads::{ThreadGoal, Threads};

    #[test] fn calling_threads_never_reach_the_other_side() {
        let mut t = Threads::new(211.0); t.set_goal(ThreadGoal::Calling);
        for _ in 0..600 { t.step(1.0 / 60.0) }
        let mut c = Canvas::new(464, 240); t.draw(&mut c);
        assert!((300..400).all(|x| (0..240).all(|y| c.alpha_at(x, y) < 30)));
    }
    #[test] fn paired_threads_turn_green() {
        let mut t = Threads::new(211.0); t.set_goal(ThreadGoal::Paired);
        for _ in 0..600 { t.step(1.0 / 60.0) }
        let mut c = Canvas::new(464, 240); t.draw(&mut c);
        let (r, g, b) = c.rgb_sum_in(200..264, 0..240);
        assert!(g > r && g > b, "{r} {g} {b}");
    }
    #[test] fn failed_threads_fade_out() {
        let mut t = Threads::new(211.0); t.set_goal(ThreadGoal::Failed);
        for _ in 0..600 { t.step(1.0 / 60.0) }
        let mut c = Canvas::new(464, 240); t.draw(&mut c);
        assert!(c.rgba.chunks(4).all(|p| p[3] < 10));
    }
    #[test] fn the_hole_center_is_black_and_a_file_disappears() {
        let mut h = Hole::new(1); h.throw();
        for _ in 0..30 { h.step(1.0 / 60.0) }
        assert_eq!(h.falling(), 1);
        for _ in 0..90 { h.step(1.0 / 60.0) }
        assert_eq!(h.falling(), 0); // 1.15 s, as in the prototype
        let mut c = Canvas::new(352, 352); h.draw(&mut c);
        assert!(c.alpha_at(176, 176) > 200 && c.rgba[(176 * 352 + 176) * 4] < 10);
    }

    #[test] fn a_person_orb_glows_in_their_colour() {
        let c = person_orb(211.0, 56);
        let px = |x: u32, y: u32| { let i = ((y * 56 + x) * 4) as usize; [c.rgba[i], c.rgba[i + 1], c.rgba[i + 2], c.rgba[i + 3]] };
        let (mid, edge) = (px(28, 28), px(28, 51));
        assert!(mid[2] > 200 && mid[2] > mid[0], "bright blue centre: {mid:?}");
        assert!(edge[2] < mid[2] / 3 && edge[3] > 200, "dark rim, still opaque: {edge:?}");
        assert_eq!(px(1, 1)[3], 0, "round: the corners are clear");
        assert_eq!(person_orb(211.0, 56).rgba, c.rgba);
    }

    #[test] fn draw_is_cheap() {
        let (orb, mut c) = (Orb::new(3), Canvas::new(240, 240));
        let t0 = std::time::Instant::now();
        for i in 0..60 { c.clear(); orb.draw(&mut c, i as f32 / 60.0, 1.0); }
        // generous in debug builds; the plan's 300 ms bound is checked with --release
        let limit = if cfg!(debug_assertions) { 3000 } else { 300 };
        assert!(t0.elapsed().as_millis() < limit, "{:?}", t0.elapsed());
    }
}
