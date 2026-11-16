//! Motion and sizes from the prototype: its spring, the box's size and corners per screen.
use proto::msg::PairState;

use crate::ui::Screen;

/// A mass-spring-damper as the (duration, bounce) pair Rune's `Spring::new` takes (SwiftUI's
/// terms): the period of the undamped spring and 1 − the damping ratio.
pub fn spring_from(k: f32, c: f32, m: f32) -> (f32, f32) {
    let w = (k / m).sqrt();
    (std::f32::consts::TAU / w, 1.0 - c / (2.0 * (k * m).sqrt()))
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
        _ => (300.0, None),
    }
}

/// The box's continuous corner radius per screen.
pub fn box_radius(screen: &Screen) -> f32 {
    match screen {
        Screen::Hidden => 15.0,
        Screen::Incoming { .. } | Screen::Calling { .. } => 40.0,
        Screen::PickChat { .. } | Screen::Compose { .. } => 32.0,
        Screen::Pill { .. } => 17.0,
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
    }
}
