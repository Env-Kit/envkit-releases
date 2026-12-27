//! Who a visitor is (this computer, the local network, a share), decided in the web server's config.
//!
//! `share`: the request is in a share block, or it carries a header a tunnel or proxy adds.
//! `local`: the TCP peer is this computer and none of those headers is there. `lan`: the rest.
//! Only the presence of a header counts, never its value: a visitor who sends one loses rights.

/// The headers of a request that came through a tunnel or a proxy.
const FORWARDED: [&str; 4] = ["Cf-Ray", "X-Forwarded-For", "X-Forwarded-Host", "Forwarded"];

/// Server-level nginx lines that set `$envkit_visitor` to local, lan or share. `share`: this is a
/// share block.
pub fn nginx_set(share: bool) -> String {
    if share {
        return "        set $envkit_visitor share;\n".into();
    }
    let headers: String = FORWARDED.iter().map(|h| format!("$http_{}", h.to_lowercase().replace('-', "_"))).collect();
    format!(
        "        set $envkit_visitor lan;\n        if ($remote_addr ~ \"^(?:127\\.|::1$)\") {{ set $envkit_visitor local; }}\n        set $envkit_fwd \"{headers}\";\n        if ($envkit_fwd != \"\") {{ set $envkit_visitor share; }}\n"
    )
}

/// Caddy matcher lines (no name, no braces) of the class `local`, each line starting with `indent`.
pub fn caddy_local_lines(indent: &str) -> String {
    let mut out = format!("{indent}remote_ip {}\n", crate::services::caddy::LOOPBACK_RANGES);
    for h in FORWARDED {
        out.push_str(&format!("{indent}not header {h} *\n"));
    }
    out
}
