/// Every timing the relay judges by (design, section 7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timings { pub ceil_ms: u64, pub decide_ms: u64, pub grace_ms: u64, pub heartbeat_ms: u64, pub offline_ms: u64 }

impl Default for Timings {
    fn default() -> Self { Self { ceil_ms: 10_000, decide_ms: 120_000, grace_ms: 2_000, heartbeat_ms: 3_000, offline_ms: 6_000 } }
}

pub const MAX_CONNS: usize = 5;
pub const MAX_FILE_BYTES: usize = 100 * 1024 * 1024;
pub const MAX_SEALED_BYTES: usize = MAX_FILE_BYTES * 16 / 9 + 4 * 1024 * 1024;
pub const MIN_UPLOAD_BYTES_PER_S: u64 = 256 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_timings_match_spec() {
        let t = Timings::default();
        assert_eq!((t.ceil_ms, t.decide_ms, t.grace_ms, t.heartbeat_ms, t.offline_ms), (10_000, 120_000, 2_000, 3_000, 6_000));
    }
}
