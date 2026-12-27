//! The MCP tools `list_mail` / `read_mail` (a port of src/main/mail-tools.ts): what Mailpit
//! caught, shaped for an AI agent: compact summaries, a plain-text body (HTML turned into text
//! when there is no text part) and every link in a message, so an agent can open a sign-up
//! verification or password-reset link.

use serde_json::{json, Map, Value};

pub const LIST_DEFAULT_LIMIT: usize = 20;
const LIST_MAX_LIMIT: usize = 200;
const BODY_MAX_CHARS: usize = 20_000;
const LINKS_MAX: usize = 200;
const HEADER_VALUE_MAX_CHARS: usize = 1_000;

pub const NOT_INSTALLED: &str = "Mailpit is not installed. Install it with the install_service tool (id \"mailpit\"), then start it with start_service (name \"mailpit\").";

pub fn not_running(port: u16) -> String {
    format!("Mailpit is not running (nothing answers on 127.0.0.1:{port}). Start it with the start_service tool (name \"mailpit\"), then try again.")
}

/// What a failed call to Mailpit tells the AI tool: a stalled one is running, so "start it"
/// would do nothing; it needs a restart.
pub fn unreachable_answer(port: u16, err: String) -> String {
    if crate::sites::mail::is_stalled(&err) {
        format!("Mailpit is running but doesn't answer on 127.0.0.1:{port}. Restart it with the restart_service tool (name \"mailpit\"), then try again.")
    } else if err.starts_with("Mailpit isn't answering") {
        not_running(port)
    } else {
        err
    }
}

fn named_entity(name: &str) -> Option<&'static str> {
    Some(match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => " ",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "hellip" => "…",
        "mdash" => "—",
        "ndash" => "–",
        "lsquo" => "‘",
        "rsquo" => "’",
        "ldquo" => "“",
        "rdquo" => "”",
        "laquo" => "«",
        "raquo" => "»",
        "middot" => "·",
        "bull" => "•",
        "zwnj" | "zwj" | "shy" => "",
        _ => return None,
    })
}

/// `&amp;`, `&#39;`, `&#x27;` …; an unknown entity stays as written.
pub fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let end = after.find(';').filter(|e| *e > 0 && *e <= 12);
        let decoded = end.and_then(|e| {
            let ent = &after[..e];
            if let Some(num) = ent.strip_prefix('#') {
                let code = match num.strip_prefix(['x', 'X']) {
                    Some(h) if !h.is_empty() && h.chars().all(|c| c.is_ascii_hexdigit()) => u32::from_str_radix(h, 16).ok(),
                    None if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) => num.parse().ok(),
                    _ => None,
                };
                code.and_then(char::from_u32).map(String::from)
            } else if ent.chars().all(|c| c.is_ascii_alphabetic()) {
                named_entity(&ent.to_lowercase()).map(String::from)
            } else {
                None
            }
        });
        match (decoded, end) {
            (Some(d), Some(e)) => {
                out.push_str(&d);
                rest = &after[e + 1..];
            }
            _ => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Case-insensitive find from `from` (ASCII needles).
fn find_ci(hay: &str, needle: &str, from: usize) -> Option<usize> {
    let h = hay.as_bytes();
    let n = needle.as_bytes();
    if n.len() > h.len() {
        return None;
    }
    (from..=h.len().saturating_sub(n.len())).find(|&i| h[i..i + n.len()].eq_ignore_ascii_case(n))
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// The tag name at `<…` (after an optional `/`), lowercased.
fn tag_name(tag: &str) -> String {
    tag.trim_start_matches('/').bytes().take_while(|b| is_word(*b)).map(|b| (b as char).to_ascii_lowercase()).collect()
}

/// Drops `<!-- … -->` and whole `<head|style|script|title>` elements.
fn strip_hidden(html: &str) -> String {
    let mut s = html.to_string();
    while let Some(i) = s.find("<!--") {
        match s[i + 4..].find("-->") {
            Some(e) => s.replace_range(i..i + 4 + e + 3, ""),
            None => break,
        }
    }
    for name in ["head", "style", "script", "title"] {
        let mut from = 0;
        while let Some(i) = find_ci(&s, &format!("<{name}"), from) {
            let next = s.as_bytes().get(i + 1 + name.len()).copied();
            if next.is_some_and(is_word) {
                from = i + 1;
                continue;
            }
            let close = format!("</{name}");
            let Some(c) = find_ci(&s, &close, i) else { break };
            let after = &s[c + close.len()..];
            let gt = after.len() - after.trim_start().len();
            if !after[gt..].starts_with('>') {
                from = i + 1;
                continue;
            }
            s.replace_range(i..c + close.len() + gt + 1, "");
            from = i;
        }
    }
    s
}

const BLOCKS: &[&str] = &[
    "p", "div", "tr", "table", "thead", "tbody", "tfoot", "ul", "ol", "li", "h1", "h2", "h3", "h4", "h5", "h6", "blockquote", "section", "article", "header", "footer", "hr", "center",
];

/// Readable plain text from an HTML mail body (block tags become line breaks).
pub fn html_to_text(html: &str) -> String {
    let s = strip_hidden(html);
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        let Some(gt) = tail.find('>').filter(|g| *g > 0) else {
            out.push('<');
            rest = tail;
            continue;
        };
        let tag = &tail[..gt];
        let closing = tag.starts_with('/');
        let name = tag_name(tag);
        let replacement = if name == "br" && !closing {
            "\n"
        } else if name == "li" && !closing {
            "\n- "
        } else if BLOCKS.contains(&name.as_str()) {
            "\n"
        } else if closing && (name == "td" || name == "th") {
            " "
        } else {
            ""
        };
        out.push_str(replacement);
        rest = &tail[gt + 1..];
    }
    out.push_str(rest);
    let lines: Vec<String> = decode_entities(&out)
        .split('\n')
        .map(|l| l.split([' ', '\t', '\u{c}', '\u{b}', '\u{a0}']).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ").trim().to_string())
        .collect();
    let mut text = lines.join("\n");
    while text.contains("\n\n\n") {
        text = text.replace("\n\n\n", "\n\n");
    }
    text.trim().to_string()
}

/// The value of attribute `name` in a tag's attribute text (quoted or bare).
fn attr(attrs: &str, name: &str) -> Option<String> {
    let mut from = 0;
    while let Some(i) = find_ci(attrs, name, from) {
        from = i + 1;
        if i > 0 && is_word(attrs.as_bytes()[i - 1]) {
            continue;
        }
        let after = attrs[i + name.len()..].trim_start();
        let Some(v) = after.strip_prefix('=') else { continue };
        let v = v.trim_start();
        return Some(match v.chars().next() {
            Some(q @ ('"' | '\'')) => v[1..].split(q).next().unwrap_or("").to_string(),
            _ => v.chars().take_while(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | '>')).collect(),
        });
    }
    None
}

fn clean_url(u: &str) -> String {
    let mut url = u.trim_end_matches(['.', ',', ';', ':', '!', '?']).to_string();
    if url.ends_with(')') && !url.contains('(') {
        url.pop();
    }
    if url.ends_with(']') && !url.contains('[') {
        url.pop();
    }
    url
}

/// Every link: `<a href>` from the HTML part (with its text), then bare http(s) URLs from the
/// text part; deduplicated by href (the first wins, an empty text is filled from a later one).
pub fn extract_links(html: &str, text: &str) -> Vec<Value> {
    let mut out: Vec<(String, String)> = vec![];
    let mut add = |href_raw: &str, link_text: &str| {
        let href = decode_entities(href_raw).trim().to_string();
        let lower = href.to_lowercase();
        if href.is_empty() || ["#", "javascript:", "cid:", "data:", "about:"].iter().any(|p| lower.starts_with(p)) {
            return;
        }
        let t = link_text.split_whitespace().collect::<Vec<_>>().join(" ");
        match out.iter_mut().find(|(h, _)| *h == href) {
            Some(seen) => {
                if seen.1.is_empty() && !t.is_empty() {
                    seen.1 = t;
                }
            }
            None => out.push((href, t)),
        }
    };
    let mut from = 0;
    while let Some(i) = find_ci(html, "<a", from) {
        from = i + 2;
        let Some(&next) = html.as_bytes().get(i + 2) else { break };
        if is_word(next) {
            continue;
        }
        let Some(gt) = html[i..].find('>').map(|g| i + g) else { break };
        let attrs = &html[i + 2..gt];
        let mut close = gt + 1;
        let end = loop {
            let Some(c) = find_ci(html, "</a", close) else { break None };
            let after = &html[c + 3..];
            let ws = after.len() - after.trim_start().len();
            if after[ws..].starts_with('>') {
                break Some((c, c + 3 + ws + 1));
            }
            close = c + 1;
        };
        let Some((inner_end, next_from)) = end else { break };
        from = next_from;
        let Some(href) = attr(attrs, "href") else { continue };
        let inner_html = &html[gt + 1..inner_end];
        let inner = html_to_text(inner_html);
        let label = if inner.is_empty() { find_ci(inner_html, "<img", 0).and_then(|_| attr(inner_html, "alt")).map(|a| decode_entities(&a)).unwrap_or_default() } else { inner };
        add(&href, &label);
    }
    let mut pos = 0;
    while let Some(i) = find_ci(text, "http", pos) {
        pos = i + 4;
        let rest = &text[i..];
        let scheme = if rest.len() >= 8 && rest[..8].eq_ignore_ascii_case("https://") {
            8
        } else if rest.len() >= 7 && rest[..7].eq_ignore_ascii_case("http://") {
            7
        } else {
            continue;
        };
        if i > 0 && is_word(text.as_bytes()[i - 1]) {
            continue;
        }
        let len = rest.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '`')).unwrap_or(rest.len());
        if len <= scheme {
            continue;
        }
        add(&clean_url(&rest[..len]), "");
        pos = i + len;
    }
    out.into_iter().map(|(href, text)| json!({ "href": href, "text": text })).collect()
}

/// `Name <addr>`, or whichever of the two there is.
pub fn format_address(a: &Value) -> String {
    let name = a["Name"].as_str().unwrap_or("").trim();
    let addr = a["Address"].as_str().unwrap_or("").trim();
    if !name.is_empty() && !addr.is_empty() && name != addr {
        format!("{name} <{addr}>")
    } else if addr.is_empty() {
        name.to_string()
    } else {
        addr.to_string()
    }
}

fn addresses(list: &Value) -> Vec<String> {
    list.as_array().into_iter().flatten().map(format_address).filter(|s| !s.is_empty()).collect()
}

/// A list limit as Electron reads it: default 20, at most 200.
pub fn list_limit(raw: Option<f64>) -> usize {
    match raw {
        Some(n) if n.is_finite() && n > 0.0 => (n.floor() as usize).min(LIST_MAX_LIMIT),
        _ => LIST_DEFAULT_LIMIT,
    }
}

/// Mailpit's list (or search) answer → list_mail's.
pub fn list_from(raw: &Value, query: Option<&str>, limit: usize) -> Value {
    let messages: Vec<Value> = raw["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .take(limit)
        .map(|m| {
            json!({
                "id": m["ID"], "date": m["Created"], "from": format_address(&m["From"]), "to": addresses(&m["To"]),
                "subject": m["Subject"].as_str().unwrap_or(""), "snippet": m["Snippet"].as_str().unwrap_or(""),
                "attachments": m["Attachments"].as_u64().unwrap_or(0), "read": m["Read"] == true,
            })
        })
        .collect();
    json!({ "total": raw["total"].as_u64().unwrap_or(0), "unread": raw["unread"].as_u64().unwrap_or(0), "query": query, "messages": messages })
}

fn cap_headers(h: &Value) -> Option<Value> {
    let obj = h.as_object()?;
    let mut out = Map::new();
    for (k, v) in obj {
        let values: Vec<Value> = match v {
            Value::Array(a) => a.clone(),
            other => vec![other.clone()],
        };
        let capped: Vec<String> = values
            .iter()
            .map(|x| {
                let s = match x {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                };
                if s.chars().count() > HEADER_VALUE_MAX_CHARS {
                    format!("{}…", s.chars().take(HEADER_VALUE_MAX_CHARS).collect::<String>())
                } else {
                    s
                }
            })
            .collect();
        out.insert(k.clone(), json!(capped));
    }
    Some(Value::Object(out))
}

/// Mailpit's message JSON (+ its raw headers) → read_mail's answer.
pub fn detail_from(msg: &Value, headers: Option<&Value>) -> Value {
    let text = msg["Text"].as_str().unwrap_or("").trim().to_string();
    let html = msg["HTML"].as_str().unwrap_or("");
    let (mut body, source) = if !text.is_empty() {
        (text, "text")
    } else {
        let b = if html.trim().is_empty() { String::new() } else { html_to_text(html) };
        let s = if b.is_empty() { "none" } else { "html" };
        (b, s)
    };
    let truncated = body.chars().count() > BODY_MAX_CHARS;
    if truncated {
        body = format!("{}\n[… body truncated at {BODY_MAX_CHARS} characters]", body.chars().take(BODY_MAX_CHARS).collect::<String>());
    }
    let mut links = extract_links(html, msg["Text"].as_str().unwrap_or(""));
    links.truncate(LINKS_MAX);
    let attachments: Vec<Value> = msg["Attachments"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| json!({ "name": a["FileName"].as_str().unwrap_or(""), "contentType": a["ContentType"].as_str().unwrap_or(""), "size": a["Size"].as_u64().unwrap_or(0) }))
        .collect();
    let mut d = json!({
        "id": msg["ID"], "messageId": msg["MessageID"].as_str().unwrap_or(""), "date": msg["Date"].as_str().unwrap_or(""),
        "from": format_address(&msg["From"]), "to": addresses(&msg["To"]), "cc": addresses(&msg["Cc"]), "bcc": addresses(&msg["Bcc"]),
        "replyTo": addresses(&msg["ReplyTo"]), "subject": msg["Subject"].as_str().unwrap_or(""),
    });
    if let Some(h) = headers.and_then(cap_headers) {
        d["headers"] = h;
    }
    d["body"] = json!(body);
    d["bodySource"] = json!(source);
    d["bodyTruncated"] = json!(truncated);
    d["links"] = json!(links);
    d["attachments"] = json!(attachments);
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stalled_mailpit_is_restarted_not_started() {
        let stalled = "Mailpit isn't answering: it accepted the connection but sent nothing back, so it looks stuck. Restart Mailpit in Services. (os error 10060)";
        assert!(unreachable_answer(8025, stalled.into()).contains("restart_service"));
        assert_eq!(unreachable_answer(8025, "Mailpit isn't answering: Connection refused (os error 61)".into()), not_running(8025));
        assert_eq!(unreachable_answer(8025, "Mailpit 400: bad".into()), "Mailpit 400: bad");
    }

    const VERIFY: &str = "https://shop.test/email/verify/7/abc?expires=1&amp;signature=xyz";

    fn html() -> String {
        format!(
            r##"<html><head><style>p{{color:red}}</style><title>x</title></head><body>
    <h1>Hello Jane</h1><p>Please click&nbsp;below.</p>
    <a href="{VERIFY}" class="button">Verify Email Address</a>
    <p>If that fails: <a href='{VERIFY}'>{VERIFY}</a></p>
    <a href="#top">top</a><a href="mailto:help@shop.test"><img alt="Mail us" src="cid:1"></a>
    </body></html>"##
        )
    }

    fn message() -> Value {
        json!({
            "ID": "abc123", "MessageID": "m1@shop.test",
            "From": { "Name": "Shop", "Address": "noreply@shop.test" }, "To": [{ "Name": "", "Address": "jane@example.com" }],
            "Cc": null, "Bcc": null, "ReplyTo": [{ "Name": "Support", "Address": "help@shop.test" }],
            "Subject": "Verify your email", "Date": "2026-10-19T12:00:00Z", "Text": "", "HTML": html(), "Size": 4096,
            "Attachments": [{ "PartID": "2", "FileName": "invoice.pdf", "ContentType": "application/pdf", "Size": 1234 }],
        })
    }

    #[test]
    fn html_to_text_like_mail_tools_ts() {
        let text = html_to_text(&html());
        assert!(!text.contains("color:red"));
        assert_eq!(text.split('\n').next(), Some("Hello Jane"));
        assert!(text.contains("Please click below."), "{text}");
        assert_eq!(html_to_text("a &lt;b&gt; &amp; &#39;c&#x27; &copy;"), "a <b> & 'c' ©");
        assert_eq!(html_to_text("<ul><li>one</li><li>two</li></ul>"), "- one\n\n- two");
        assert_eq!(html_to_text("<table><tr><td>a</td><td>b</td></tr></table> &unknown; x<br/>y"), "a b\n\n&unknown; x\ny");
    }

    #[test]
    fn links_like_mail_tools_ts() {
        let decoded = VERIFY.replace("&amp;", "&");
        assert_eq!(extract_links(&html(), ""), vec![json!({ "href": decoded, "text": "Verify Email Address" }), json!({ "href": "mailto:help@shop.test", "text": "Mail us" })]);
        assert_eq!(
            extract_links(r#"<a href="https://a.test/x">A</a>"#, "Reset: https://a.test/reset?token=1. Or (https://a.test/x) again https://b.test/p,"),
            vec![
                json!({ "href": "https://a.test/x", "text": "A" }),
                json!({ "href": "https://a.test/reset?token=1", "text": "" }),
                json!({ "href": "https://b.test/p", "text": "" }),
            ]
        );
        assert_eq!(extract_links(r#"<a href="https://x.test"></a><a href="https://x.test">Go</a>"#, ""), vec![json!({ "href": "https://x.test", "text": "Go" })]);
        assert!(extract_links("<abbr>x</abbr><area href=\"https://no.test\">", "nohttp://x").is_empty());
    }

    #[test]
    fn detail_and_list_shapes() {
        let d = detail_from(&message(), Some(&json!({ "X-Mailer": ["Laravel"] })));
        assert_eq!((d["bodySource"].as_str(), d["from"].as_str()), (Some("html"), Some("Shop <noreply@shop.test>")));
        assert!(d["body"].as_str().unwrap().contains("Hello Jane"));
        assert_eq!(d["to"], json!(["jane@example.com"]));
        assert_eq!(d["replyTo"], json!(["Support <help@shop.test>"]));
        assert_eq!(d["messageId"], "m1@shop.test");
        assert_eq!(d["attachments"], json!([{ "name": "invoice.pdf", "contentType": "application/pdf", "size": 1234 }]));
        assert_eq!(d["links"][0]["text"], "Verify Email Address");
        assert_eq!(d["headers"], json!({ "X-Mailer": ["Laravel"] }));
        let mut m = message();
        m["Text"] = json!("x".repeat(25_000));
        let d = detail_from(&m, None);
        assert_eq!((d["bodySource"].as_str(), d["bodyTruncated"].as_bool()), (Some("text"), Some(true)));
        assert!(d["body"].as_str().unwrap().contains("body truncated") && d["body"].as_str().unwrap().len() < 20_100);
        assert!(d.get("headers").is_none());

        let raw = json!({ "total": 3, "unread": 1, "messages": [{ "ID": "abc123", "Read": false, "From": { "Name": "Shop", "Address": "noreply@shop.test" }, "To": [{ "Name": "", "Address": "jane@example.com" }], "Subject": "Verify your email", "Created": "2026-10-19T12:00:00Z", "Attachments": 1, "Snippet": "Click the button below to verify" }] });
        assert_eq!(
            list_from(&raw, Some("to:jane@example.com"), 5),
            json!({ "total": 3, "unread": 1, "query": "to:jane@example.com", "messages": [{ "id": "abc123", "date": "2026-10-19T12:00:00Z", "from": "Shop <noreply@shop.test>", "to": ["jane@example.com"], "subject": "Verify your email", "snippet": "Click the button below to verify", "attachments": 1, "read": false }] })
        );
        assert_eq!((list_limit(None), list_limit(Some(5.0)), list_limit(Some(900.0)), list_limit(Some(-1.0))), (20, 5, 200, 20));
    }
}
