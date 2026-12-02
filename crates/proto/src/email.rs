//! One email rule for the whole system: the tray checks it on screen, the relay enforces it.
//! Plain addresses only: an email also lands in shell commands and file names, so no quotes, `$`, brackets…

/// `local@domain.tld`: local part of letters, digits and `._%+-`; domain labels of letters, digits and `-`.
pub fn valid_email(s: &str) -> bool {
    let Some((local, domain)) = s.trim().split_once('@') else { return false };
    let label = |l: &str| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    !local.is_empty() && local.chars().all(|c| c.is_ascii_alphanumeric() || "._%+-".contains(c))
        && domain.split('.').count() >= 2 && domain.split('.').all(label)
}

/// Mail providers anyone can sign up to: sharing one is no company.
const PUBLIC: [&str; 31] = ["gmail.com", "googlemail.com", "outlook.com", "outlook.com.br", "hotmail.com", "hotmail.com.br", "live.com", "live.com.br", "msn.com",
    "yahoo.com", "yahoo.com.br", "ymail.com", "icloud.com", "me.com", "mac.com", "proton.me", "protonmail.com", "aol.com", "gmx.com", "gmx.net", "zoho.com",
    "yandex.com", "yandex.ru", "mail.com", "uol.com.br", "bol.com.br", "terra.com.br", "ig.com.br", "globo.com", "globomail.com", "r7.com"];

/// The company an address belongs to: its domain, unless it is a public mail provider.
pub fn corporate_domain(email: &str) -> Option<&str> {
    if !valid_email(email) { return None }
    let domain = email.trim().rsplit('@').next()?;
    (!PUBLIC.iter().any(|p| p.eq_ignore_ascii_case(domain))).then_some(domain)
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

    #[test]
    fn public_domains_are_not_a_company() {
        assert_eq!(corporate_domain("alice@ifsolucoes.com"), Some("ifsolucoes.com"));
        assert_eq!(corporate_domain("ana@gmail.com"), None);
        assert_eq!(corporate_domain("x@Outlook.COM"), None);
        assert_eq!(corporate_domain("nao-e-email"), None);
    }

    #[test]
    fn regional_public_providers_are_not_companies() {
        for e in ["a@hotmail.com.br", "a@outlook.com.br", "a@live.com.br", "a@ig.com.br", "a@globo.com", "a@aol.com", "a@gmx.com", "a@zoho.com", "a@yandex.com", "a@mail.com"] {
            assert_eq!(corporate_domain(e), None, "{e}");
        }
    }
}
