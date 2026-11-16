//! Manual proof of the Rune tray patch: swaps the icon every 100 ms, prints secondary clicks and
//! the icon's rect. `cargo run --release --example tray_probe -- <seconds>`
use std::time::{Duration, Instant};

use rune::{Tray, TrayEvent, TrayIcon, TraySpec};

fn icon(on: bool) -> TrayIcon {
    let c = if on { [10u8, 132, 255, 255] } else { [90, 90, 96, 255] };
    TrayIcon::rgba(16, 16, (0..256).flat_map(|_| c).collect())
}

fn main() {
    let secs: u64 = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(60);
    let tray = Tray::new(TraySpec::new("probe", "Probe", icon(true)), |ev| {
        if let TrayEvent::Secondary { x, y } = ev { println!("Secondary {{ x: {x}, y: {y} }}") }
    }).expect("tray");
    let start = Instant::now();
    let mut n = 0u64;
    while start.elapsed() < Duration::from_secs(secs) {
        tray.set_icon(icon(n % 2 == 0));
        if n % 20 == 0 { println!("t={}s rect={:?}", start.elapsed().as_secs(), tray.icon_rect()); }
        n += 1;
        std::thread::sleep(Duration::from_millis(100));
    }
    println!("swaps={n}");
}
