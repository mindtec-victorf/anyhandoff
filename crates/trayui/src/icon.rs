//! The 16×16 tray icon: a black disc with a thin grey rim; what's inside tells the state.
use crate::ui::TrayState;

/// HSL (s = 100%) to RGB, enough for the user's colour.
fn hue_rgb(h: f32, l: f32) -> [f32; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * 1.0;
    let hp = (h.rem_euclid(360.0)) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 { 0 => (c, x, 0.0), 1 => (x, c, 0.0), 2 => (0.0, c, x), 3 => (0.0, x, c), 4 => (x, 0.0, c), _ => (c, 0.0, x) };
    let m = l - c / 2.0;
    [r + m, g + m, b + m]
}

pub fn tray_icon(state: TrayState, hue: f32) -> (u32, u32, Vec<u8>) {
    let n = 16usize;
    let mut px = vec![0u8; n * n * 4];
    let (core, filled, strength) = match state {
        TrayState::Out => ([0.30, 0.30, 0.31], false, 0.45),
        TrayState::Idle => ([0.62, 0.62, 0.62], false, 1.0),
        TrayState::Live => (hue_rgb(hue, 0.56), false, 1.0),
        TrayState::Mail => (hue_rgb(hue, 0.56), true, 1.0),
        TrayState::Ink => (hue_rgb(211.0, 0.52), false, 1.0),
    };
    for y in 0..n {
        for x in 0..n {
            let d = ((x as f32 - 7.5).powi(2) + (y as f32 - 7.5).powi(2)).sqrt();
            if d > 7.6 { continue }
            let i = (y * n + x) * 4;
            let rgb = if d > 6.5 {
                [0x5a as f32 / 255.0, 0x5a as f32 / 255.0, 0x60 as f32 / 255.0]
            } else {
                // a soft glow fading to black, or the whole disc for mail
                let k = if filled { 1.0 } else { (1.0 - d / 5.0).clamp(0.0, 1.0).powf(0.8) } * strength;
                [core[0] * k, core[1] * k, core[2] * k]
            };
            px[i] = (rgb[0] * 255.0) as u8; px[i + 1] = (rgb[1] * 255.0) as u8; px[i + 2] = (rgb[2] * 255.0) as u8; px[i + 3] = 255;
        }
    }
    (n as u32, n as u32, px)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::TrayState;

    fn px(rgba: &[u8], x: usize, y: usize) -> [u8; 4] { let i = (y * 16 + x) * 4; [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]] }

    #[test]
    fn icon_center_pixel_tells_the_state() {
        let at = |s| { let (w, h, v) = tray_icon(s, 211.0); assert_eq!((w, h, v.len()), (16, 16, 1024)); v };
        let (live, mail, idle, out) = (at(TrayState::Live), at(TrayState::Mail), at(TrayState::Idle), at(TrayState::Out));
        let blueish = |p: [u8; 4]| p[2] > p[0] + 60 && p[3] == 255;
        assert!(blueish(px(&live, 8, 8)) && blueish(px(&mail, 8, 8)));
        let grey = |p: [u8; 4]| p[0].abs_diff(p[2]) < 12 && p[3] == 255;
        assert!(grey(px(&idle, 8, 8)));
        assert!(px(&out, 8, 8)[0] < px(&idle, 8, 8)[0], "Out is darker than Idle");
        // Mail fills the disc: a point off-center is still the colour, where Live fades to black
        assert!(blueish(px(&mail, 8, 3)) && !blueish(px(&live, 8, 3)));
        for v in [&live, &mail, &idle, &out] { assert!(grey(px(v, 8, 1)), "rim"); }
    }
}
