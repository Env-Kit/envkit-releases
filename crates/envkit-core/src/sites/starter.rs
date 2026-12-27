//! Starter pages for a new empty project (Electron's starter-pages.ts): the branded landing
//! card as index.html (the default) or index.php (the onboarding PHP starter, which prints
//! the PHP version), plus a separate phpinfo() page.

const PAGE: &str = include_str!("starter_page.html");

/// normalizeEmptySiteStarter: anything but "php" is the HTML default.
pub fn entry_file(starter: Option<&str>) -> &'static str {
    if starter == Some("php") {
        "index.php"
    } else {
        "index.html"
    }
}

fn escape_html(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '&' => "&amp;".to_string(),
            '<' => "&lt;".to_string(),
            '>' => "&gt;".to_string(),
            '"' => "&quot;".to_string(),
            c => c.to_string(),
        })
        .collect()
}

/// emptySiteLandingPage.
pub fn landing_page(name: &str, starter: Option<&str>) -> String {
    let badge = if starter == Some("php") { "Site is live · PHP <?= htmlspecialchars(PHP_VERSION) ?>" } else { "Site is live" };
    PAGE.replace("{{name}}", &escape_html(name.trim())).replace("{{badge}}", badge).replace("{{file}}", entry_file(starter))
}

/// The phpinfo() page kept next to it for quick PHP checks.
pub fn info_page(name: &str) -> String {
    format!("<?php\n// {name} — PHP info (created with EnvKit)\nphpinfo();\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_by_default_php_on_request_and_names_escaped() {
        assert_eq!((entry_file(None), entry_file(Some("bogus")), entry_file(Some("php"))), ("index.html", "index.html", "index.php"));
        let html = landing_page(" a<b> ", None);
        assert!(html.contains("<title>a&lt;b&gt;</title>") && html.contains("Edit\n        <code>index.html</code>"), "{html}");
        assert!(!html.contains("PHP_VERSION") && !html.contains("{{"));
        assert!(landing_page("shop", Some("php")).contains("Site is live · PHP <?= htmlspecialchars(PHP_VERSION) ?>"));
    }
}
