//! One email rule for the whole system: the tray checks it on screen, the relay enforces it.
//! Plain addresses only: an email also lands in shell commands and file names, so no quotes, `$`, brackets…

/// `local@domain.tld`: local part of letters, digits and `._%+-`; domain labels of letters, digits and `-`.
pub fn valid_email(s: &str) -> bool {
    let Some((local, domain)) = s.trim().split_once('@') else { return false };
    let label = |l: &str| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    !local.is_empty() && local.chars().all(|c| c.is_ascii_alphanumeric() || "._%+-".contains(c))
        && domain.split('.').count() >= 2 && domain.split('.').all(label)
}

/// The account key: trimmed and lowercase, or `None` when it is not a plain address.
pub fn normalize_email(raw: &str) -> Option<String> { valid_email(raw).then(|| raw.trim().to_lowercase()) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_addresses_pass() {
        for ok in ["alice@ifsolucoes.com", "a.b+c@m.com.br", "c_d-e@sub.m.com", " V@M.com "] { assert!(valid_email(ok), "{ok}"); }
        for bad in ["alice@ifsolucoes.com[", "x$(rm -rf ~)@m.com", "a`id`@m.com", "a;b@m.com", "a@m", "@m.com", "a@.m.com", "a@m.com.", "a b@m.com", "a@b@m.com", "a@m..com"] {
            assert!(!valid_email(bad), "{bad}");
        }
    }

    #[test]
    fn normalized_is_trimmed_lowercase() {
        assert_eq!(normalize_email(" V@M.com "), Some("v@m.com".into()));
        assert_eq!(normalize_email("alice@ifsolucoes.com["), None);
    }
}
