//! Hosting the network's relay from the tray: the address friends use, the invite line and the
//! login codes the relay writes for whoever hosts it.
use std::net::Ipv4Addr;

/// The port every relay listens on.
pub const PORT: u16 = 8787;

/// The address friends reach: the first private one, home networks (192.168) first.
pub fn lan_url(addrs: &[Ipv4Addr], port: u16) -> Option<String> {
    let rank = |a: &Ipv4Addr| match a.octets() { [192, 168, ..] => Some(0), [10, ..] => Some(1), [172, b, ..] if (16..32).contains(&b) => Some(2), _ => None };
    addrs.iter().filter_map(|a| rank(a).map(|r| (r, a))).min_by_key(|x| x.0).map(|(_, a)| format!("http://{a}:{port}"))
}

/// What a friend pastes in PowerShell to install Handoff from this relay.
pub fn invite(url: &str) -> String { format!("irm {url}/install | iex") }

/// Codes written in the last 10 minutes (the relay's "<unix_ms> <email> <code>" lines), newest first, at most 3.
pub fn last_codes(file_text: &str, now_ms: u64) -> Vec<(String, String)> {
    let mut v: Vec<(u64, String, String)> = file_text.lines().filter_map(|l| {
        let mut p = l.split_whitespace();
        let (ms, email, code) = (p.next()?.parse::<u64>().ok()?, p.next()?, p.next()?);
        (now_ms.saturating_sub(ms) <= 600_000).then(|| (ms, email.to_string(), code.to_string()))
    }).collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v.into_iter().take(3).map(|(_, e, c)| (e, c)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test] fn the_lan_address_prefers_the_home_network() {
        let a: Vec<std::net::Ipv4Addr> = ["172.20.1.5", "10.229.254.1", "192.168.15.14"].iter().map(|s| s.parse().unwrap()).collect();
        assert_eq!(lan_url(&a, 8787), Some("http://192.168.15.14:8787".into()));
        assert_eq!(lan_url(&["127.0.0.1".parse().unwrap()], 8787), None);
        assert_eq!(lan_url(&["10.0.0.7".parse().unwrap()], 8787), Some("http://10.0.0.7:8787".into()));
    }
    #[test] fn the_invite_is_one_line() { assert_eq!(invite("http://192.168.15.14:8787"), "irm http://192.168.15.14:8787/install | iex"); }
    #[test] fn only_recent_codes_show() {
        let t = "1000 a@m.com 111111\n700000 b@m.com 222222\n900000 c@m.com 333333\nlixo\n";
        assert_eq!(last_codes(t, 1_000_000), vec![("c@m.com".to_string(), "333333".to_string()), ("b@m.com".to_string(), "222222".to_string())]);
    }
}
