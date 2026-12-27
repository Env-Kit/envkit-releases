//! Windows split DNS: a Name Resolution Policy Table (NRPT) rule sending every `.<tld>` lookup
//! to EnvKit's loopback DNS responder (the classic app's helper/dns-nrpt.ts). Windows can't give
//! an NRPT rule a port, so the responder answers on 127.0.0.1:53 (envkit-core dns_resolver.rs).
//!
//! The rules, all checked here because this runs elevated:
//! - the namespace is always `.<tld>` with `tld` one of [`RESOLVER_TLDS`] (never a custom or a
//!   public TLD: an NRPT rule sends EVERY name under it to loopback), the nameserver always
//!   [`RESOLVER_NAMESERVER`];
//! - EnvKit's rules carry the comment [`NRPT_COMMENT`] (the classic app's tag, so a rule it left
//!   is recognised as EnvKit's own); only those are ever removed, and only by their exact rule
//!   name (the GUID of its registry key);
//! - another tool's rule for the same namespace (a VPN, Group Policy-like setups, a DNS tool) is
//!   never touched: `nrpt-set` refuses instead of adding a second, competing rule.
//!
//! The rules are read from the registry (`reg query`, readable without administrator rights,
//! so envkitd reads the same list for Settings → Local DNS) and changed with the DnsClient
//! cmdlets (Add-/Remove-DnsClientNrptRule), which tell the DNS Client service at once.
//! Parsing and planning are plain functions, tested on every OS.

use super::*;

/// The comment on every NRPT rule EnvKit adds.
pub const NRPT_COMMENT: &str = "EnvKit";
/// Local NRPT rules (what Add-DnsClientNrptRule writes without `-GpoName`).
pub const NRPT_LOCAL_KEY: &str = r"HKLM\SYSTEM\CurrentControlSet\Services\Dnscache\Parameters\DnsPolicyConfig";
/// Group Policy's NRPT. When it holds any rule, Windows ignores every local one.
pub const NRPT_POLICY_KEY: &str = r"HKLM\SOFTWARE\Policies\Microsoft\Windows NT\DNSClient\DnsPolicyConfig";

/// One NRPT rule as the registry holds it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NrptRule {
    /// The rule's name: its registry key (`{GUID}`).
    pub id: String,
    /// `Name` (REG_MULTI_SZ): the namespaces, e.g. `.test`.
    pub namespaces: Vec<String>,
    /// `GenericDNSServers` (REG_SZ, `;`-separated).
    pub servers: Vec<String>,
    pub comment: String,
}

impl NrptRule {
    pub fn is_ours(&self) -> bool {
        self.comment == NRPT_COMMENT
    }

    fn covers(&self, namespace: &str) -> bool {
        self.namespaces.iter().any(|n| n.eq_ignore_ascii_case(namespace))
    }

    /// EnvKit's rule for `namespace`, exactly: that one namespace, our nameserver only.
    fn is_exactly(&self, namespace: &str) -> bool {
        self.is_ours() && self.namespaces.len() == 1 && self.covers(namespace) && self.servers == [RESOLVER_NAMESERVER]
    }
}

/// `.<tld>`.
pub fn nrpt_namespace(tld: &str) -> String {
    format!(".{}", tld.trim_start_matches('.'))
}

/// The rules in `reg query <key> /s` output: one per subkey of the key, values as listed under it.
pub fn parse_nrpt_reg(text: &str) -> Vec<NrptRule> {
    let mut rules: Vec<NrptRule> = vec![];
    let mut current: Option<NrptRule> = None;
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.starts_with("HKEY_") {
            rules.extend(current.take());
            let id = line.rsplit('\\').next().unwrap_or("");
            // The base key itself (no rule) and anything nested deeper than a rule are skipped.
            let rule_key = line.rsplit_once('\\').is_some_and(|(parent, _)| parent.to_ascii_lowercase().ends_with("\\dnspolicyconfig"));
            current = rule_key.then(|| NrptRule { id: id.to_string(), ..Default::default() });
            continue;
        }
        let Some(rule) = current.as_mut() else { continue };
        let mut parts = line.trim_start().splitn(3, "    ");
        let (Some(name), Some(kind)) = (parts.next(), parts.next()) else { continue };
        let data = parts.next().unwrap_or("").trim();
        match (name, kind) {
            ("Name", "REG_MULTI_SZ") => rule.namespaces = data.split("\\0").map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect(),
            ("GenericDNSServers", "REG_SZ") => rule.servers = data.split(';').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect(),
            ("Comment", "REG_SZ") => rule.comment = data.to_string(),
            _ => {}
        }
    }
    rules.extend(current);
    rules
}

/// What `nrpt-set <tld>` changes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NrptChange {
    /// EnvKit's rules to remove (another TLD's, or a damaged one for this TLD), by id.
    pub remove: Vec<String>,
    /// The namespace to add EnvKit's rule for, when it isn't there exactly.
    pub add: Option<String>,
}

impl NrptChange {
    pub fn is_empty(&self) -> bool {
        self.remove.is_empty() && self.add.is_none()
    }
}

/// The message of a refusal over another tool's rule (envkit-core maps it to `foreign-resolver`).
pub const NRPT_FOREIGN: &str = "not written by EnvKit";

/// `nrpt-set <tld>`: EnvKit's rule for `.<tld>` and no other EnvKit rule. Refused while another
/// tool's rule covers the same namespace (two rules for one namespace: Windows picks one).
pub fn plan_nrpt_set(rules: &[NrptRule], tld: &str) -> Result<NrptChange> {
    validate_resolver_tld(tld)?;
    let ns = nrpt_namespace(tld);
    if let Some(other) = rules.iter().find(|r| !r.is_ours() && r.covers(&ns)) {
        return Err(HelperError::Command(format!("an NRPT rule for {ns} {NRPT_FOREIGN} is in place ({}); EnvKit leaves it alone", other.id)));
    }
    let keep = rules.iter().find(|r| r.is_exactly(&ns)).map(|r| r.id.clone());
    let remove = rules.iter().filter(|r| r.is_ours() && Some(&r.id) != keep.as_ref()).map(|r| r.id.clone()).collect();
    Ok(NrptChange { remove, add: keep.is_none().then_some(ns) })
}

/// `nrpt-remove <tld>` (Some) or `nrpt-clear` (None): EnvKit's rules for that namespace, or all.
pub fn plan_nrpt_remove(rules: &[NrptRule], tld: Option<&str>) -> Result<NrptChange> {
    let ns = match tld {
        Some(t) => {
            validate_resolver_tld(t)?;
            Some(nrpt_namespace(t))
        }
        None => None,
    };
    let remove = rules.iter().filter(|r| r.is_ours() && ns.as_deref().is_none_or(|n| r.covers(n))).map(|r| r.id.clone()).collect();
    Ok(NrptChange { remove, add: None })
}

/// A registry rule name: `{` hex and dashes `}`, nothing a PowerShell string could break out of.
pub fn validate_rule_id(id: &str) -> Result<()> {
    let inner = id.strip_prefix('{').and_then(|s| s.strip_suffix('}'));
    if inner.is_some_and(|s| (32..=36).contains(&s.len()) && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-')) {
        return Ok(());
    }
    Err(HelperError::Invalid(format!("{id:?} is not an NRPT rule name")))
}

/// The PowerShell that makes `change` (every value validated: rule ids, a resolver TLD's namespace).
pub fn nrpt_script(change: &NrptChange) -> Result<String> {
    let mut lines = vec!["$ErrorActionPreference = 'Stop'".to_string()];
    for id in &change.remove {
        validate_rule_id(id)?;
        lines.push(format!("Remove-DnsClientNrptRule -Name '{id}' -Force"));
    }
    if let Some(ns) = &change.add {
        validate_resolver_tld(ns.trim_start_matches('.'))?;
        lines.push(format!("Add-DnsClientNrptRule -Namespace '{ns}' -NameServers '{RESOLVER_NAMESERVER}' -Comment '{NRPT_COMMENT}' -DisplayName '{NRPT_COMMENT}' | Out-Null"));
    }
    Ok(lines.join("; "))
}

/// The arguments of `nrpt-set <tld>` / `nrpt-remove <tld>` / `nrpt-clear`: the TLD, when named.
pub fn parse_nrpt_args(verb: &str, args: &[String]) -> Result<Option<String>> {
    match (verb, args) {
        ("nrpt-set" | "nrpt-remove", [tld]) => {
            validate_resolver_tld(tld)?;
            Ok(Some(tld.clone()))
        }
        ("nrpt-clear", []) => Ok(None),
        _ => Err(HelperError::Invalid(format!("{verb}: expected {}", if verb == "nrpt-clear" { "no argument" } else { "<tld>" }))),
    }
}

/// What a finished `reg query` means: its text; `None` only for a missing key (no rules there);
/// any other failure is an error, so `nrpt-set` never reads "couldn't look" as "no foreign rule".
pub fn interpret_reg_query(success: bool, stdout: &[u8], stderr: &[u8]) -> Result<Option<String>> {
    if success {
        return Ok(Some(String::from_utf8_lossy(stdout).into_owned()));
    }
    // reg.exe: "ERROR: The system was unable to find the specified registry key or value." (exit 1)
    let err = String::from_utf8_lossy(stderr).to_string();
    if err.to_ascii_lowercase().contains("unable to find the specified registry key") {
        return Ok(None);
    }
    let err = err.trim();
    Err(HelperError::Command(if err.is_empty() { "reading the NRPT rules failed".to_string() } else { format!("reading the NRPT rules failed: {err}") }))
}

#[cfg(windows)]
mod os {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    use super::*;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn reg_query(key: &str) -> Result<Option<String>> {
        let reg = crate::windows::system_dir().join("reg.exe");
        let out = Command::new(&reg).args(["query", key, "/s"]).creation_flags(CREATE_NO_WINDOW).output().map_err(|e| HelperError::Command(format!("{}: {e}", reg.display())))?;
        interpret_reg_query(out.status.success(), &out.stdout, &out.stderr)
    }
    /// The local NRPT rules (no administrator rights needed).
    pub fn nrpt_list() -> Result<Vec<NrptRule>> {
        Ok(reg_query(NRPT_LOCAL_KEY)?.map(|t| parse_nrpt_reg(&t)).unwrap_or_default())
    }

    /// Group Policy has NRPT rules of its own (then Windows ignores the local ones).
    pub fn nrpt_policy_present() -> bool {
        reg_query(NRPT_POLICY_KEY).ok().flatten().is_some_and(|t| !parse_nrpt_reg(&t).is_empty())
    }

    /// Makes `change` with the DnsClient cmdlets, then flushes the resolver cache (a cached
    /// negative answer for a name under the TLD would outlive the new rule).
    pub fn nrpt_apply(change: &NrptChange) -> Result<()> {
        if change.is_empty() {
            return Ok(());
        }
        let script = nrpt_script(change)?;
        let ps = crate::windows::system_dir().join(r"WindowsPowerShell\v1.0\powershell.exe");
        let out = Command::new(&ps)
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| HelperError::Command(format!("{}: {e}", ps.display())))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(HelperError::Command(if err.is_empty() { format!("the NRPT change failed ({})", out.status) } else { err }));
        }
        let _ = Command::new(crate::windows::system_dir().join("ipconfig.exe")).arg("/flushdns").creation_flags(CREATE_NO_WINDOW).output();
        Ok(())
    }
}
#[cfg(windows)]
pub use os::*;

#[cfg(test)]
mod tests {
    use super::*;

    /// `reg query … /s` as Windows Server 2022 printed it: Tailscale's two rules (no comment)
    /// and one Add-DnsClientNrptRule made.
    const REG: &str = "\r\nHKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Services\\Dnscache\\Parameters\\DnsPolicyConfig\\{41F117D3-2AF6-4E0B-9324-D8FDF9C57145}\r\n    Version    REG_DWORD    0x1\r\n    Name    REG_MULTI_SZ    .85.100.in-addr.arpa\\0.ts.net\r\n    GenericDNSServers    REG_SZ    100.100.100.100;fd7a:115c:a1e0::53\r\n    ConfigOptions    REG_DWORD    0x8\r\n\r\nHKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Services\\Dnscache\\Parameters\\DnsPolicyConfig\\{B612EC21-7538-4B3E-B8A5-EE8D76AC5353}\r\n    Comment    REG_SZ    EnvKit\r\n    DisplayName    REG_SZ    EnvKit\r\n    IPSECCARestriction    REG_SZ    \r\n    Name    REG_MULTI_SZ    .test\r\n    GenericDNSServers    REG_SZ    127.0.0.1\r\n    ConfigOptions    REG_DWORD    0x8\r\n    Version    REG_DWORD    0x2\r\n\r\n";

    fn rule(id: &str, ns: &[&str], servers: &[&str], comment: &str) -> NrptRule {
        NrptRule { id: id.into(), namespaces: ns.iter().map(|s| s.to_string()).collect(), servers: servers.iter().map(|s| s.to_string()).collect(), comment: comment.into() }
    }

    #[test]
    fn reads_reg_query_output() {
        let rules = parse_nrpt_reg(REG);
        assert_eq!(rules, vec![
            rule("{41F117D3-2AF6-4E0B-9324-D8FDF9C57145}", &[".85.100.in-addr.arpa", ".ts.net"], &["100.100.100.100", "fd7a:115c:a1e0::53"], ""),
            rule("{B612EC21-7538-4B3E-B8A5-EE8D76AC5353}", &[".test"], &["127.0.0.1"], "EnvKit"),
        ]);
        assert!(!rules[0].is_ours() && rules[1].is_ours());
        // The base key alone (no rule) and nothing at all.
        assert!(parse_nrpt_reg("HKEY_LOCAL_MACHINE\\SOFTWARE\\Policies\\Microsoft\\Windows NT\\DNSClient\\DnsPolicyConfig\r\n").is_empty());
        assert!(parse_nrpt_reg("").is_empty());
    }

    #[test]
    fn set_adds_once_and_moves_with_the_tld() {
        let ts = rule("{41F117D3-2AF6-4E0B-9324-D8FDF9C57145}", &[".ts.net"], &["100.100.100.100"], "");
        // Nothing yet: add.
        assert_eq!(plan_nrpt_set(std::slice::from_ref(&ts), "test").unwrap(), NrptChange { remove: vec![], add: Some(".test".into()) });
        // Already there exactly: nothing to do (no prompt-worthy change).
        let ours = rule("{B612EC21-7538-4B3E-B8A5-EE8D76AC5353}", &[".TEST"], &["127.0.0.1"], "EnvKit");
        assert!(plan_nrpt_set(&[ts.clone(), ours.clone()], "test").unwrap().is_empty());
        // The TLD changed: the old rule goes, the new one comes, in one run.
        assert_eq!(plan_nrpt_set(&[ts.clone(), ours.clone()], "internal").unwrap(), NrptChange { remove: vec![ours.id.clone()], add: Some(".internal".into()) });
        // A damaged EnvKit rule (another server) is replaced.
        let odd = rule("{00000000-0000-0000-0000-000000000001}", &[".test"], &["10.0.0.1"], "EnvKit");
        assert_eq!(plan_nrpt_set(std::slice::from_ref(&odd), "test").unwrap(), NrptChange { remove: vec![odd.id.clone()], add: Some(".test".into()) });
        // Another tool's rule for the namespace: refused, nothing changes.
        let foreign = rule("{00000000-0000-0000-0000-000000000002}", &[".test"], &["127.0.0.1"], "dnsmasq");
        let e = plan_nrpt_set(&[foreign, ours], "test").unwrap_err().to_string();
        assert!(e.contains(NRPT_FOREIGN), "{e}");
        // Never a custom or public TLD.
        assert!(plan_nrpt_set(&[], "com").is_err() && plan_nrpt_set(&[], "dev").is_err() && plan_nrpt_set(&[], "local").is_err());
    }

    #[test]
    fn remove_and_clear_touch_only_envkit_rules() {
        let ts = rule("{41F117D3-2AF6-4E0B-9324-D8FDF9C57145}", &[".test"], &["100.100.100.100"], "");
        let a = rule("{00000000-0000-0000-0000-00000000000A}", &[".test"], &["127.0.0.1"], "EnvKit");
        let b = rule("{00000000-0000-0000-0000-00000000000B}", &[".internal"], &["127.0.0.1"], "EnvKit");
        let all = [ts, a.clone(), b.clone()];
        assert_eq!(plan_nrpt_remove(&all, Some("test")).unwrap().remove, vec![a.id.clone()]);
        assert_eq!(plan_nrpt_remove(&all, None).unwrap().remove, vec![a.id, b.id]);
        assert!(plan_nrpt_remove(&all, Some("example")).is_err());
    }

    #[test]
    fn the_script_carries_only_validated_values() {
        let s = nrpt_script(&NrptChange { remove: vec!["{B612EC21-7538-4B3E-B8A5-EE8D76AC5353}".into()], add: Some(".test".into()) }).unwrap();
        assert_eq!(s, "$ErrorActionPreference = 'Stop'; Remove-DnsClientNrptRule -Name '{B612EC21-7538-4B3E-B8A5-EE8D76AC5353}' -Force; Add-DnsClientNrptRule -Namespace '.test' -NameServers '127.0.0.1' -Comment 'EnvKit' -DisplayName 'EnvKit' | Out-Null");
        assert!(nrpt_script(&NrptChange { remove: vec!["{x}'; Remove-Item C:\\ -Recurse; '".into()], add: None }).is_err());
        assert!(nrpt_script(&NrptChange { remove: vec![], add: Some(".com".into()) }).is_err());
        assert!(validate_rule_id("{B612EC21-7538-4B3E-B8A5-EE8D76AC5353}").is_ok() && validate_rule_id("B612EC21").is_err());
    }

    #[test]
    fn verb_arguments() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(parse_nrpt_args("nrpt-set", &s(&["test"])).unwrap(), Some("test".into()));
        assert_eq!(parse_nrpt_args("nrpt-clear", &[]).unwrap(), None);
        assert!(parse_nrpt_args("nrpt-set", &s(&["dev"])).is_err());
        assert!(parse_nrpt_args("nrpt-set", &[]).is_err());
        assert!(parse_nrpt_args("nrpt-clear", &s(&["test"])).is_err());
    }

    #[test]
    fn only_a_missing_key_means_no_rules() {
        assert_eq!(interpret_reg_query(true, b"HKEY_X", b"").unwrap().as_deref(), Some("HKEY_X"));
        let missing = b"ERROR: The system was unable to find the specified registry key or value.
";
        assert_eq!(interpret_reg_query(false, b"", missing).unwrap(), None);
        let denied = interpret_reg_query(false, b"", b"ERROR: Access is denied.
").unwrap_err().to_string();
        assert!(denied.contains("Access is denied"), "{denied}");
        assert!(interpret_reg_query(false, b"", b"").is_err());
    }
}
