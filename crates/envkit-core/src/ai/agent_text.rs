//! Secrets out of the text an AI agent gets: a diff, log lines, an error. Beside what
//! `mcp_setup::redact_secrets` masks in a tool's answer, these texts are code and logs, so a value
//! is also found by the name in front of it (`'password' => '…'`, `"apiKey": "…"`, `--token=…`).

use std::sync::OnceLock;

use regex::{Captures, Regex};

use crate::api::mcp_setup::SAVED;

const NAME: &str = r"(?:password|passwd|passphrase|secret|token|credentials?|(?:api|app|access|auth|encryption|jwt|master|private|signing|secret)[_-]?key|previous_keys|(?:\b|_)(?:pass|pwd))[0-9]*";

struct Known {
    key_block: Regex,
    key_end: Regex,
    bearer: Regex,
    token: Regex,
}

fn known() -> Option<&'static Known> {
    static R: OnceLock<Option<Known>> = OnceLock::new();
    R.get_or_init(|| {
        Some(Known {
            key_block: Regex::new(r"(?s)(-----BEGIN [A-Z0-9 ]*PRIVATE KEY[A-Z ]*-----).*?(-----END [A-Z0-9 ]*PRIVATE KEY[A-Z ]*-----|\z)").ok()?,
            key_end: Regex::new(r"(?m)(?:^[ +-]?[A-Za-z0-9+/=]{16,}[ \t\r]*\n)(?:^[ +-]?[A-Za-z0-9+/=]+[ \t\r]*\n)*([ +-]?-----END [A-Z0-9 ]*PRIVATE KEY)").ok()?,
            bearer: Regex::new(r"(?i)\b(bearer\s+)([A-Za-z0-9._~+/=|-]{8,})").ok()?,
            token: Regex::new(
                r"\b(?:sk-[A-Za-z0-9_-]{16,}|(?:sk|rk|whsec)_[A-Za-z0-9_]{16,}|gh[opusr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|glpat-[A-Za-z0-9_-]{16,}|xox[abeoprs]-[A-Za-z0-9-]{10,}|(?:AKIA|ASIA)[0-9A-Z]{16}|AIza[A-Za-z0-9_-]{30,}|npm_[A-Za-z0-9]{30,}|hf_[A-Za-z0-9]{30,}|SG\.[A-Za-z0-9_-]{16,}\.[A-Za-z0-9_-]{16,}|eyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]*|base64:[A-Za-z0-9+/]{42,}={0,2})",
            )
            .ok()?,
        })
    })
    .as_ref()
}

/// What is a secret by its own shape: private key blocks, Bearer tokens, keys of known services.
pub fn mask_known(text: &str) -> String {
    let Some(r) = known() else { return text.to_string() };
    let out = r.key_block.replace_all(text, |c: &Captures| format!("{}{SAVED}{}", &c[1], &c[2]));
    let out = r.key_end.replace_all(&out, |c: &Captures| format!("{SAVED}\n{}", &c[1]));
    // "Bearer authentication" is no token.
    let out = r.bearer.replace_all(&out, |c: &Captures| if has_digit(&c[2]) || c[2].len() >= 20 { format!("{}{SAVED}", &c[1]) } else { c[0].to_string() });
    r.token.replace_all(&out, SAVED).into_owned()
}

struct Named {
    env: Regex,
    quoted: Regex,
    call: Regex,
    connect: Regex,
    bare: Regex,
    flag: Regex,
    header: Regex,
    cookie: Regex,
    query: Regex,
}

fn named() -> Option<&'static Named> {
    static R: OnceLock<Option<Named>> = OnceLock::new();
    R.get_or_init(|| {
        let string = r#"(?:\\"[^"\r\n]*?\\"|"(?:\\.|[^"\\\r\n])*"|'(?:\\.|[^'\\\r\n])*'|`[^`\r\n]*`)"#;
        Some(Named {
            env: Regex::new(r"(?m)^([ +-]?[ \t]*(?:-[ \t]+)?#?[ \t]*(?:export[ \t]+)?[A-Z0-9_]*(?:PASSWORD|PASSWD|PASSPHRASE|SECRET|TOKEN|CREDENTIAL|_PASS|_PWD|_KEY)[A-Z0-9_]*=)([^\r\n]+)").ok()?,
            quoted: Regex::new(&format!(r#"(?i)({NAME}(?:\\?["'`])?\]?[ \t]*(?:=>|:=|[:=])[ \t]*)({string})"#)).ok()?,
            call: Regex::new(&format!(r#"(?i)(\b(?:define|env|putenv|setenv)\([ \t]*["'][A-Za-z0-9_.-]*{NAME}["'][ \t]*,[ \t]*)({string})"#)).ok()?,
            connect: Regex::new(&format!(r"(?i)((?:PDO(?:->__construct|::connect)?|mysqli(?:->__construct|_connect)?)\([ \t]*{string}[ \t]*,[ \t]*{string}[ \t]*,[ \t]*)({string})")).ok()?,
            bare: Regex::new(&format!(r#"(?im)({NAME})([ \t]*(?:=>|:=|[:=])[ \t]*)([^\s"'`\\=&,>][^\s"'`&,]*)([ \t]*,?[ \t]*\r?$)?"#)).ok()?,
            flag: Regex::new(&format!(r#"(?i)(--[A-Za-z0-9-]*{NAME}[ \t]+)([^\s"'-][^\s"']*)"#)).ok()?,
            header: Regex::new(r#"(?i)(authorization\\?["']?[ \t]*(?:=>|[:=])[ \t]*\\?["']?(?:basic|bearer|digest|token|negotiate|apikey)[ \t]+)([^\s"'\\,]+)"#).ok()?,
            cookie: Regex::new(r#"(?i)(\b(?:set-)?cookie\\?["']?[ \t]*(?:=>|:)[ \t]*\\?["']?)([^\s"'=;]+=[^"'\r\n\\]+)"#).ok()?,
            query: Regex::new(r#"(?i)([?&](?:[a-z0-9_-]*(?:signature|token|secret|password|key)|sig|code)=)([^&\s"'<>)]+)"#).ok()?,
        })
    })
    .as_ref()
}

fn has_digit(s: &str) -> bool {
    s.contains(|c: char| c.is_ascii_digit())
}

/// A value that says there is none, one that is masked already, or another variable's name.
fn no_secret(value: &str) -> bool {
    let v = value.trim().trim_matches(['"', '\'', '`', '\\']);
    v.is_empty() || v == "null" || v.starts_with(SAVED) || (v.starts_with("${") && v.find('}') == Some(v.len() - 1))
}

/// The value behind `name:` or `name =` without quotes: code, a type, or a word of a sentence.
fn is_code(value: &str) -> bool {
    const WORDS: &[&str] = &["string", "str", "text", "bool", "boolean", "number", "int", "integer", "any", "unknown", "null", "none", "undefined", "true", "false", "yes", "no", "required", "nullable", "optional"];
    let word: String = value.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    let variable = value.strip_prefix(['$', '@']).is_some_and(|r| r.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_' || c == '{' || c == '('));
    WORDS.contains(&word.to_ascii_lowercase().as_str()) && !value[word.len()..].starts_with(|c: char| c.is_alphanumeric()) || variable || value.contains('(') || value.ends_with([';', '{']) || value.starts_with(['[', '{', '&', '<'])
}

/// `text` as an AI agent gets it: every value that is a password, key or token reads `(saved)`.
pub fn mask(text: &str) -> String {
    let mut v = serde_json::Value::String(mask_known(text));
    crate::api::mcp_setup::redact_secrets(&mut v);
    let text = v.as_str().unwrap_or_default().to_string();
    let Some(r) = named() else { return text };
    let whole = |c: &Captures| if no_secret(&c[2]) { c[0].to_string() } else { format!("{}{SAVED}", &c[1]) };
    let quoted = |c: &Captures| {
        if no_secret(&c[2]) {
            return c[0].to_string();
        }
        let quote = &c[2][..if c[2].starts_with('\\') { 2 } else { 1 }];
        format!("{}{quote}{SAVED}{quote}", &c[1])
    };
    let public = |c: &Captures| c[1].contains("PUBLIC_KEY") || c[1].contains("PUBLISHABLE");
    let out = r.env.replace_all(&text, |c: &Captures| if public(c) { c[0].to_string() } else { whole(c) });
    let out = r.header.replace_all(&out, whole);
    let out = r.cookie.replace_all(&out, whole);
    let out = r.query.replace_all(&out, whole);
    let out = r.quoted.replace_all(&out, quoted);
    let out = r.call.replace_all(&out, quoted);
    let out = r.connect.replace_all(&out, quoted);
    let out = r.flag.replace_all(&out, whole);
    r.bare
        .replace_all(&out, |c: &Captures| {
            let (sep, value, ends) = (&c[2], &c[3], c.get(4).map(|m| m.as_str()));
            // `password: hunter2` alone on its line is a setting; in a sentence only what has a
            // digit is taken for a value ("token: unexpected end of file").
            let setting = ends.is_some() || sep == "=" || has_digit(value);
            if !setting || no_secret(value) || is_code(value) {
                return c[0].to_string();
            }
            format!("{}{sep}{SAVED}{}", &c[1], ends.unwrap_or_default())
        })
        .into_owned()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const KEY_LINE: &str = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7";

    #[test]
    fn a_diff_loses_its_secrets_and_keeps_its_code() {
        let diff = format!(
            "diff --git a/.env b/.env\n--- a/.env\n+++ b/.env\n@@ -1,3 +1,9 @@\n APP_NAME=shop\n-DB_PASSWORD=leak-1\n+DB_PASSWORD=\"leak 2\"\n+STRIPE_KEY=leak-3\n+APP_KEY=base64:leak-4=\n+STRIPE_PUBLISHABLE_KEY=pk_live\n+REDIS_PASSWORD=null\n+DATABASE_URL=mysql://root:leak-5@127.0.0.1/shop\n\
             +++ b/config/x.php\n+    'password' => env('DB_PASSWORD', 'leak-6'),\n+    'api_key' => 'leak-7',\n+define('DB_PASSWORD', 'leak-8');\n+$token = $request->bearerToken();\n+  password: string;\n+  \"clientSecret\": \"leak-9\",\n+  password: leak-10\n\
             +++ b/key.pem\n+-----BEGIN RSA PRIVATE KEY-----\n+{KEY_LINE}\n+leakleakleak\n+-----END RSA PRIVATE KEY-----\n+curl -H 'Authorization: Bearer leak-11-abcdef' --token leak-12 https://x.test/?token=leak-13&page=2\n"
        );
        let out = mask(&diff);
        assert!(!out.contains("leak") && !out.contains(KEY_LINE), "{out}");
        for kept in ["APP_NAME=shop", "STRIPE_PUBLISHABLE_KEY=pk_live", "REDIS_PASSWORD=null", "+DB_PASSWORD=(saved)", "'password' => env('DB_PASSWORD', '(saved)'),", "$token = $request->bearerToken();", "password: string;", "\"clientSecret\": \"(saved)\",", "-----BEGIN RSA PRIVATE KEY-----", "-----END RSA PRIVATE KEY-----", "&page=2", "@@ -1,3 +1,9 @@"] {
            assert!(out.contains(kept), "{kept} in {out}");
        }
    }

    #[test]
    fn log_lines_lose_their_secrets_and_stay_readable() {
        let log = "[2026-01-01] local.ERROR: login {\"user\":\"sara\",\"password\":\"leak-1\",\"nested\":\"{\\\"token\\\":\\\"leak-2\\\"}\"}\n\
             #0 Connector.php(66): PDO->__construct('mysql:host=127....', 'root', 'leak-3', Array)\n\
             connect host=db user=app password=leak-4 dbname=shop\n\
             Cookie: laravel_session=leak-5; XSRF-TOKEN=leak-6\nauthorization: Basic leak-7==\n\
             using sk-leakleakleakleak1234 and eyJhbGciOiJIUzI1.eyJzdWIiOiIxMjM0.leak-8\n";
        let out = mask(log);
        assert!(!out.contains("leak"), "{out}");
        assert!(out.contains("\"user\":\"sara\"") && out.contains("'root', '(saved)', Array") && out.contains("dbname=shop"), "{out}");
        for kept in [
            "Access denied for user 'root'@'localhost' (using password: YES)",
            "ParseError: syntax error, unexpected token \";\", expecting \"]\" in a.php:3",
            "Unexpected token: end of file",
            "Bearer authentication is required",
            "The password must be at least 8 characters.",
            "SQLSTATE[HY000] [2002] Connection refused (Connection: mysql, Host: 127.0.0.1, Port: 3306)",
            "if ($password === null || $token == $other) {",
        ] {
            assert_eq!(mask(kept), kept);
        }
        let cut = format!("{KEY_LINE}\n{KEY_LINE}\nabc=\n-----END PRIVATE KEY-----\nnext");
        assert_eq!(mask(&cut), "(saved)\n-----END PRIVATE KEY-----\nnext", "the start of the key was cut off");
        assert_eq!(mask(&format!("x\n-----BEGIN PRIVATE KEY-----\n{KEY_LINE}\nabc")), "x\n-----BEGIN PRIVATE KEY-----(saved)");
    }

    #[test]
    fn every_prompt_is_masked() {
        let text = "DB_PASSWORD=leak-1\nAuthorization: Bearer leak-2-abcdefgh\n";
        let prompts = [
            crate::ai::ai_answer::commit_prompt(text).unwrap(),
            crate::ai::ai_answer::log_explain_prompt("shop", "laravel.log", text),
            crate::ai::ai_explain::service_prompt("mysql", text, text),
            crate::ai::aiops::doctor::doctor_prompt("laravel", text, None, Some(text), 500),
        ];
        for p in prompts {
            assert!(!p.contains("leak") && p.contains("DB_PASSWORD=(saved)"), "{p}");
        }
        let mut answer = serde_json::json!({ "lines": ["Authorization: Bearer leak-2-abcdefgh"] });
        crate::api::mcp_setup::redact_secrets(&mut answer);
        assert!(!answer.to_string().contains("leak"), "{answer}");
    }
}
