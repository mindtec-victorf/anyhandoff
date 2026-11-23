//! `cargo run -p daemon --example courier_smoke -- "<sender>" "<chat>" "<text>"`: one real delivery.
use daemon::courier::ClaudeCourier;
use daemon::ports::Courier;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [sender, chat, text] = &a[..] else { eprintln!("usage: courier_smoke <sender> <chat> <text>"); std::process::exit(2) };
    let start = std::time::Instant::now();
    let r = ClaudeCourier { bins: vec![std::env::var("HANDOFF_CLAUDE").unwrap_or_else(|_| "claude".into()).into()] }.deliver(sender, chat, text);
    println!("{r:?} in {:.1}s", start.elapsed().as_secs_f32());
}
