//! Motion and sizes from the prototype: its spring, the box's size and corners per screen.
use proto::msg::PairState;

use crate::ui::Screen;

/// A mass-spring-damper as the (duration, bounce) pair Rune's `Spring::new` takes (SwiftUI's
/// terms): the period of the undamped spring and 1 − the damping ratio.
pub fn spring_from(k: f32, c: f32, m: f32) -> (f32, f32) {
    let w = (k / m).sqrt();
    (std::f32::consts::TAU / w, 1.0 - c / (2.0 * (k * m).sqrt()))
}

/// CSS `cubic-bezier(x1, y1, x2, y2)` at progress `u` (0..1).
fn bezier(x1: f32, y1: f32, x2: f32, y2: f32, u: f32) -> f32 {
    let at = |a: f32, b: f32, t: f32| 3.0 * a * t * (1.0 - t).powi(2) + 3.0 * b * t * t * (1.0 - t) + t.powi(3);
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..30 { let mid = (lo + hi) / 2.0; if at(x1, x2, mid) < u { lo = mid } else { hi = mid } }
    at(y1, y2, (lo + hi) / 2.0)
}

/// Keyframes `(offset, value)` sampled at `phase` (0..1), each step eased by `ease`.
fn keyframes(frames: &[(f32, f32)], phase: f32, ease: impl Fn(f32) -> f32) -> f32 {
    let j = frames.iter().position(|f| f.0 >= phase).unwrap_or(frames.len() - 1).max(1);
    let (a, b) = (frames[j - 1], frames[j]);
    let u = ((phase - a.0) / (b.0 - a.0).max(1e-6)).clamp(0.0, 1.0);
    a.1 + (b.1 - a.1) * ease(u)
}

fn phase(t: f64, period: f64) -> f32 { (t.rem_euclid(period) / period) as f32 }
fn in_out(u: f32) -> f32 { bezier(0.45, 0.0, 0.55, 1.0, u) }

/// Something in the mailbox: the dot blinks `· · —` every 2.6 s (opacity, linear).
pub fn morse(t: f64) -> f32 {
    keyframes(&[(0.0, 1.0), (0.05, 0.18), (0.09, 1.0), (0.14, 0.18), (0.18, 1.0), (0.32, 1.0), (0.37, 0.18), (1.0, 0.18)], phase(t, 2.6), |u| u)
}

/// Connected: the glow breathes every 3.4 s — (scale, opacity) from (1, 1) to (.78, .45).
pub fn breathe(t: f64) -> (f32, f32) {
    let p = phase(t, 3.4);
    (keyframes(&[(0.0, 1.0), (0.5, 0.78), (1.0, 1.0)], p, in_out), keyframes(&[(0.0, 1.0), (0.5, 0.45), (1.0, 1.0)], p, in_out))
}

/// A package arriving: the blue shimmers every 1.4 s — (scale, brightness) from (1.15, 1) to (.9, 1.35).
pub fn shimmer(t: f64) -> (f32, f32) {
    let p = phase(t, 1.4);
    (keyframes(&[(0.0, 1.15), (0.5, 0.9), (1.0, 1.15)], p, in_out), keyframes(&[(0.0, 1.0), (0.5, 1.35), (1.0, 1.0)], p, in_out))
}

/// A request arriving: three dots fade in and out, each 0.16 s after the previous (opacity).
pub fn thinking_dots(t: f64) -> [f32; 3] {
    [0.0, 0.16, 0.32].map(|d| keyframes(&[(0.0, 0.22), (0.35, 1.0), (0.7, 0.22), (1.0, 0.22)], phase(t - d, 1.3), in_out))
}

/// The box's width and fixed height per screen (`None`: as tall as its content).
pub fn box_size(screen: &Screen, hover: bool) -> (f32, Option<f32>) {
    match screen {
        Screen::Hidden => (64.0, Some(30.0)),
        Screen::Incoming { .. } => (272.0, Some(if hover { 322.0 } else { 268.0 })),
        Screen::Calling { state: PairState::Failed { .. }, .. } => (272.0, Some(326.0)),
        Screen::Calling { .. } => (272.0, Some(272.0)),
        // the pill hugs its text, as the prototype's does
        Screen::Pill { text, .. } => ((text.chars().count() as f32 * 7.5 + 56.0).clamp(120.0, 300.0), Some(34.0)),
        Screen::Menu => (210.0, None),
        Screen::Working { text, .. } => ((text.chars().count() as f32 * 7.5 + 76.0).clamp(160.0, 300.0), Some(34.0)),
        _ => (300.0, None),
    }
}

/// The box's continuous corner radius per screen.
pub fn box_radius(screen: &Screen) -> f32 {
    match screen {
        Screen::Hidden => 15.0,
        Screen::Incoming { .. } | Screen::Calling { .. } => 40.0,
        Screen::PickChat { .. } | Screen::Compose { .. } => 32.0,
        Screen::Pill { .. } | Screen::Working { .. } => 17.0,
        Screen::Menu => 14.0,
        _ => 30.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{Request, Screen};
    use proto::msg::{FailReason, Kind, PairState};

    fn incoming() -> Screen {
        Screen::Incoming { req: Request { pkg: "p".into(), from: "v@m.com".into(), from_chat: "Docs".into(), summary: "s".into(), files: 0, from_mailbox: false, kind: Kind::Pairing }, deadline: None, hover: false }
    }
    fn calling(state: PairState) -> Screen { Screen::Calling { pkg: "p".into(), peer: "c@m.com".into(), state } }
    fn pill() -> Screen { Screen::Pill { text: "Entregue em Docs FA".into(), until: 1.0 } }

    #[test] fn the_prototype_spring_in_rune_terms() {
        let (d, b) = spring_from(210.0, 22.0, 1.0);
        assert!((d - 0.434).abs() < 0.005 && (b - 0.241).abs() < 0.005, "{d} {b}");
    }
    #[test] fn each_screen_has_the_prototype_size() {
        assert_eq!(box_size(&incoming(), false), (272.0, Some(268.0)));
        assert_eq!(box_size(&incoming(), true), (272.0, Some(322.0)));
        assert_eq!(box_size(&calling(PairState::Calling), false), (272.0, Some(272.0)));
        assert_eq!(box_size(&calling(PairState::Failed { reason: FailReason::NoAnswer, in_mailbox: false }), false), (272.0, Some(326.0)));
        assert_eq!(box_size(&pill(), false).1, Some(34.0));
        assert_eq!(box_size(&Screen::Settings, false), (300.0, None));
        assert_eq!(box_radius(&incoming()), 40.0);
        assert_eq!(box_radius(&pill()), 17.0);
        assert_eq!(box_size(&Screen::Menu, false), (210.0, None));
        assert_eq!(box_radius(&Screen::Menu), 14.0);
    }

    #[test] fn mail_blinks_dot_dot_dash() {
        // @keyframes morse over 2.6 s: 0%→1, 5%→.18, 9%→1, 14%→.18, 18%→1, 32%→1, 37%→.18, 100%→.18
        for (t, v) in [(0.0, 1.0), (0.13, 0.18), (0.234, 1.0), (0.364, 0.18), (0.65, 1.0), (1.3, 0.18), (2.6, 1.0)] {
            assert!((morse(t) - v).abs() < 0.02, "{t}: {}", morse(t));
        }
    }
    #[test] fn live_breathes_every_3_4_s() {
        let (s, o) = breathe(1.7); assert!((s - 0.78).abs() < 0.01 && (o - 0.45).abs() < 0.01, "{s} {o}");
        let (s, o) = breathe(3.4); assert!((s - 1.0).abs() < 0.01 && (o - 1.0).abs() < 0.01, "{s} {o}");
    }
    #[test] fn incoming_shimmers_every_1_4_s() {
        let (s, b) = shimmer(0.7); assert!((s - 0.9).abs() < 0.01 && (b - 1.35).abs() < 0.01, "{s} {b}");
        let (s, b) = shimmer(0.0); assert!((s - 1.15).abs() < 0.01 && (b - 1.0).abs() < 0.01, "{s} {b}");
    }

    #[test] fn three_dots_bounce_one_after_another() {
        // @keyframes typing 1.3 s, each dot 0.16 s after the previous
        let (a, b) = (thinking_dots(0.0), thinking_dots(0.16));
        assert!((a[0] - b[1]).abs() < 1e-3 && (a[1] - b[2]).abs() < 1e-3);
        assert!((thinking_dots(0.455)[0] - 1.0).abs() < 1e-3, "peak at 35 %");
        assert!((thinking_dots(0.0)[0] - 0.22).abs() < 1e-3);
    }
}
