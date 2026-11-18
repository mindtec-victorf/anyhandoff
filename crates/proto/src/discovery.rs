//! Finding a relay on the local network: a broadcast "who's there?" and the relays' answer.

/// The port relays listen on, for HTTP and for this UDP question alike.
pub const PORT: u16 = 8787;
/// What a tray broadcasts.
pub const ASK: &[u8] = b"HANDOFF?";
/// What a relay answers; its address is where the answer came from.
pub const ANSWER: &[u8] = b"HANDOFF 1";
