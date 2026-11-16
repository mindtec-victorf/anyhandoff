//! A tiny software renderer for the tray's effects: soft dots that add up their light, drawn
//! into an RGBA buffer the UI shows as an image. Pure and toolkit-free, so it is tested here.
pub mod orb;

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

    /// Ordinary (straight) RGBA for the screen.
    pub fn straight(&self) -> Vec<u8> {
        let mut out = self.rgba.clone();
        for p in out.chunks_exact_mut(4) {
            if p[3] > 0 { for k in 0..3 { p[k] = ((p[k] as u32 * 255) / p[3] as u32).min(255) as u8 } }
        }
        out
    }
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
    #[test] fn draw_is_cheap() {
        let (orb, mut c) = (Orb::new(3), Canvas::new(240, 240));
        let t0 = std::time::Instant::now();
        for i in 0..60 { c.clear(); orb.draw(&mut c, i as f32 / 60.0, 1.0); }
        // generous in debug builds; the plan's 300 ms bound is checked with --release
        let limit = if cfg!(debug_assertions) { 3000 } else { 300 };
        assert!(t0.elapsed().as_millis() < limit, "{:?}", t0.elapsed());
    }
}
