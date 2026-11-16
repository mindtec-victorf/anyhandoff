//! Writes the effects as raw RGBA frames for a visual check: `cargo run -p trayui --example fx_dump -- <dir>`
use trayui::fx::{Canvas, hole::Hole, orb::Orb, threads::{ThreadGoal, Threads}};

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let orb = Orb::new(42);
    for (name, t, k) in [("orb-spread", 0.0, 0.0), ("orb-half", 0.6, 0.5), ("orb", 1.2, 1.0)] {
        let mut c = Canvas::new(240, 240);
        orb.draw(&mut c, t, k);
        std::fs::write(format!("{dir}/{name}.rgba"), c.straight()).unwrap();
    }
    for (name, goal) in [("thr-calling", ThreadGoal::Calling), ("thr-onscreen", ThreadGoal::OnScreen), ("thr-paired", ThreadGoal::Paired)] {
        let mut t = Threads::new(211.0);
        t.set_goal(goal);
        for _ in 0..240 { t.step(1.0 / 60.0) }
        let mut c = Canvas::new(464, 240);
        t.draw(&mut c);
        std::fs::write(format!("{dir}/{name}.rgba"), c.straight()).unwrap();
    }
    let mut h = Hole::new(5);
    for _ in 0..120 { h.step(1.0 / 60.0) }
    h.throw();
    for _ in 0..25 { h.step(1.0 / 60.0) }
    let mut c = Canvas::new(352, 352);
    h.draw(&mut c);
    std::fs::write(format!("{dir}/hole.rgba"), c.straight()).unwrap();
}
