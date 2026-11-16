//! Writes the effects as raw RGBA frames for a visual check: `cargo run -p trayui --example fx_dump -- <dir>`
use trayui::fx::{Canvas, orb::Orb};

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let orb = Orb::new(42);
    for (name, t, k) in [("orb-spread", 0.0, 0.0), ("orb-half", 0.6, 0.5), ("orb", 1.2, 1.0)] {
        let mut c = Canvas::new(240, 240);
        orb.draw(&mut c, t, k);
        std::fs::write(format!("{dir}/{name}.rgba"), c.straight()).unwrap();
    }
}
