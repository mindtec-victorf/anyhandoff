//! The 16×16 tray icon: a black disc with a thin grey rim; what's inside tells the state.
use crate::motion::{breathe, morse, shimmer};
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

/// The icon at time `t` (seconds): Live breathes, Mail blinks `· · —`, Ink shimmers.
pub fn tray_icon(state: TrayState, hue: f32, t: f64) -> (u32, u32, Vec<u8>) {
    let n = 16usize;
    let mut px = vec![0u8; n * n * 4];
    // (colour, fills the disc, strength, glow scale)
    let (core, filled, strength, scale) = match state {
        TrayState::Out => ([0.30, 0.30, 0.31], false, 0.45, 1.0),
        TrayState::Idle => ([0.62, 0.62, 0.62], false, 1.0, 1.0),
        TrayState::Live => { let (s, o) = breathe(t); (hue_rgb(hue, 0.56), false, o, s) }
        TrayState::Mail => (hue_rgb(hue, 0.56), true, morse(t), 1.0),
        TrayState::Ink => { let (s, b) = shimmer(t); (hue_rgb(211.0, 0.52).map(|c| (c * b).min(1.0)), false, 1.0, s) }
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
                let k = if filled { 1.0 } else { (1.0 - d / (5.0 * scale)).clamp(0.0, 1.0).powf(0.8) } * strength;
                [core[0] * k, core[1] * k, core[2] * k]
            };
            px[i] = (rgb[0] * 255.0) as u8; px[i + 1] = (rgb[1] * 255.0) as u8; px[i + 2] = (rgb[2] * 255.0) as u8; px[i + 3] = 255;
        }
    }
    (n as u32, n as u32, px)
}

/// Paints the update mark on a 16×16 RGBA icon `px`: a blue dot (#0A84FF) at the top right,
/// ringed in the taskbar's dark grey so it stands apart from the disc.
pub fn update_badge(px: &mut [u8]) {
    for y in 0..16usize {
        for x in 0..16usize {
            let d = ((x as f32 - 12.5).powi(2) + (y as f32 - 3.5).powi(2)).sqrt();
            let rgb = if d <= 2.4 { [0x0a, 0x84, 0xff] } else if d <= 3.5 { [0x1c, 0x1c, 0x1e] } else { continue };
            let i = (y * 16 + x) * 4;
            px[i..i + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::TrayState;

    fn px(rgba: &[u8], x: usize, y: usize) -> [u8; 4] { let i = (y * 16 + x) * 4; [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]] }

    #[test]
    fn icon_center_pixel_tells_the_state() {
        let at = |s| { let (w, h, v) = tray_icon(s, 211.0, 0.0); assert_eq!((w, h, v.len()), (16, 16, 1024)); v };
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

    #[test]
    fn the_icon_takes_the_chosen_colour() {
        let (_, _, blue) = tray_icon(TrayState::Mail, 211.0, 0.0);
        let (_, _, green) = tray_icon(TrayState::Mail, 145.0, 0.0);
        let p = |v: &[u8]| { let i = (8 * 16 + 8) * 4; (v[i], v[i + 1], v[i + 2]) };
        assert!(p(&blue).2 > p(&blue).1 && p(&green).1 > p(&green).2);
    }

    #[test]
    fn mail_dims_between_blinks() {
        let lit = px(&tray_icon(TrayState::Mail, 211.0, 0.0).2, 8, 8);
        let dim = px(&tray_icon(TrayState::Mail, 211.0, 1.3).2, 8, 8);
        assert!(dim[2] < lit[2] / 2, "{lit:?} {dim:?}");
    }

    #[test]
    fn the_update_badge_is_a_blue_dot_at_the_top_right() {
        let (_, _, mut v) = tray_icon(TrayState::Idle, 211.0, 0.0);
        let centre = px(&v, 8, 8);
        update_badge(&mut v);
        assert_eq!(px(&v, 12, 3), [0x0a, 0x84, 0xff, 255]);
        assert_eq!(px(&v, 8, 8), centre, "the disc's centre stays as it was");
    }
}
