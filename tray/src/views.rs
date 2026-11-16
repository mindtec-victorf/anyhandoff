//! One view per screen. Task 5 draws the frame and the disconnected notice; the screens arrive in Task 6.
use rune::tok::type_;
use rune::{Color, Cx, El, col, el, text};
use trayui::ui::Screen;

use crate::State;

pub fn c(h: &str) -> Color { rune::color::hex(h).unwrap_or(Color::WHITE) }

/// The black box every screen sits in.
pub fn boxed(child: El) -> El {
    el().w_full().h_full().padding(6.0).child(
        col().key("box").w_full().h_full().radius(36.0).fill(Color::BLACK).border(1.0, Color::WHITE.alpha(0.08)).padding(20.0).gap(10.0).center().child(child))
}

pub fn view(s: &State, _cx: &mut Cx<State>) -> El {
    match &s.ui.screen {
        Screen::Disconnected => boxed(col().gap(6.0).center()
            .child(text("Handoff desconectado").key("disconnected").font(type_::TITLE).color(Color::WHITE))
            .child(text("Tentando de novo a cada 2 s…").font(type_::LABEL).color(c("#EBEBF5").alpha(0.55)))),
        _ => boxed(text("Handoff").font(type_::TITLE).color(Color::WHITE)),
    }
}
