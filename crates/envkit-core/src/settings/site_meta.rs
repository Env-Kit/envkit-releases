//! A site's Sites-page metadata (ports of shared/site-group.ts and shared/site-notes.ts): the
//! one definition of a valid group title and of notes, applied on every write.

pub const GROUP_MAX_LENGTH: usize = 40;
pub const NOTES_MAX_LENGTH: usize = 2000;

/// normalizeSiteGroup: inner whitespace collapsed, trimmed; empty = no group.
pub fn group(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(raw) = raw else { return Ok(None) };
    let title = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.is_empty() {
        return Ok(None);
    }
    if title.chars().count() > GROUP_MAX_LENGTH {
        return Err(format!("Group name must be {GROUP_MAX_LENGTH} characters or fewer."));
    }
    Ok(Some(title))
}

/// normalizeSiteNotes: CRLF/CR → LF, control characters other than tab and newline dropped,
/// trailing spaces of each line and surrounding blank lines trimmed; empty = no notes.
pub fn notes(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(raw) = raw else { return Ok(None) };
    let text: String = raw.replace("\r\n", "\n").replace('\r', "\n").chars().filter(|c| !matches!(*c, '\u{0}'..='\u{8}' | '\u{b}'..='\u{1f}' | '\u{7f}')).collect();
    let text = text.split('\n').map(|l| l.trim_end_matches([' ', '\t'])).collect::<Vec<_>>().join("\n");
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    // JS String.length counts UTF-16 units.
    if text.encode_utf16().count() > NOTES_MAX_LENGTH {
        return Err(format!("Notes must be {NOTES_MAX_LENGTH} characters or fewer."));
    }
    Ok(Some(text.to_string()))
}

/// normalizeAliases: trimmed, lower-cased, empty and repeated names dropped.
pub fn normalize_aliases(raw: Vec<&str>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for a in raw {
        let h = a.trim().to_lowercase();
        if !h.is_empty() && !out.contains(&h) {
            out.push(h);
        }
    }
    out
}

fn is_label(l: &str) -> bool {
    let b = l.as_bytes();
    !b.is_empty()
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
        && b[0] != b'-'
        && b[b.len() - 1] != b'-'
}

/// validateHostname (and, with `wildcard`, validateAliasHostname: `*.` may lead).
pub fn hostname(raw: &str, wildcard: bool) -> Result<String, String> {
    let h = raw.trim().to_lowercase();
    if h.is_empty() {
        return Err("Hostname cannot be empty".into());
    }
    if h.len() > 253 {
        return Err(format!("Hostname too long: {raw}"));
    }
    // IPv6, or an address typed with its port: not a hostname at all, so say what to do with one.
    if h.parse::<std::net::Ipv6Addr>().is_ok_and(|ip| !ip.is_loopback()) || h.parse::<std::net::SocketAddr>().is_ok_and(|a| !a.ip().is_loopback()) {
        return Err(crate::settings::config::ip_address_refusal(&h));
    }
    let rest = match h.strip_prefix("*.") {
        Some(r) if wildcard => r,
        _ => h.as_str(),
    };
    if !rest.split('.').all(is_label) {
        let hint = suggested(rest).map(|s| format!(", for example {s}")).unwrap_or_default();
        return Err(format!("Invalid hostname: {}. A hostname has only letters, digits and dashes between its dots{hint}.", raw.trim()));
    }
    Ok(h)
}

/// The nearest valid name to a refused one: `shop_mobile.test` → `shop-mobile.test`.
fn suggested(host: &str) -> Option<String> {
    let labels: Vec<String> = host.split('.').map(|l| l.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect::<String>().trim_matches('-').to_string()).filter(|l| !l.is_empty()).collect();
    // One label left is a bare TLD or word, not a name to offer.
    (labels.len() > 1 && host.is_ascii()).then(|| labels.join("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_like_site_group_ts() {
        assert_eq!(group(Some("  Client   work ")).unwrap().as_deref(), Some("Client work"));
        assert_eq!(group(Some("   ")).unwrap(), None);
        assert_eq!(group(None).unwrap(), None);
        assert_eq!(group(Some(&"x".repeat(41))).unwrap_err(), "Group name must be 40 characters or fewer.");
        assert!(group(Some(&"ع".repeat(40))).unwrap().is_some());
    }

    #[test]
    fn notes_like_site_notes_ts() {
        assert_eq!(notes(Some("\r\n  first  \r\nsecond\t \u{7}\n\n")).unwrap().as_deref(), Some("first\nsecond"));
        assert_eq!(notes(Some(" \n ")).unwrap(), None);
        assert!(notes(Some(&"a".repeat(2001))).unwrap_err().contains("2000"));
    }

    #[test]
    fn hostnames_like_validate_hostname() {
        assert_eq!(hostname(" Shop.Example.COM ", false).unwrap(), "shop.example.com");
        assert_eq!(hostname("*.shop.test", true).unwrap(), "*.shop.test");
        // An intranet user types the server's address.
        for ip in ["192.168.1.10:8080", "fe80::1"] {
            assert_eq!(hostname(ip, false).unwrap_err(), crate::settings::config::ip_address_refusal(ip), "{ip}");
        }
        assert!(crate::settings::config::ip_address_refusal("192.168.1.10").contains("Site → Configuration → LAN port"));
        assert!(hostname("*.shop.test", false).unwrap_err().starts_with("Invalid hostname: *.shop.test. "));
        assert!(hostname("a.*.test", true).unwrap_err().starts_with("Invalid hostname: a.*.test. "));
        // The refusal said neither why nor what to use.
        assert_eq!(hostname("shop_mobile.test", false).unwrap_err(), "Invalid hostname: shop_mobile.test. A hostname has only letters, digits and dashes between its dots, for example shop-mobile.test.");
        assert_eq!(hostname("متجر.test", false).unwrap_err(), "Invalid hostname: متجر.test. A hostname has only letters, digits and dashes between its dots.");
        assert!(hostname("-a.test", false).is_err() && hostname("a..test", false).is_err() && hostname("a_b.test", false).is_err());
        assert_eq!(hostname("  ", false).unwrap_err(), "Hostname cannot be empty");
        assert_eq!(normalize_aliases(vec![" A.test", "a.test", "", "b.test"]), vec!["a.test", "b.test"]);
    }
}
