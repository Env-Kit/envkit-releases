//! The MCP `help` tool: the knowledge base in `data/help.json`, filtered like the Electron app's
//! envkitHelp. It began as a copy of src/mcp/help.ts; edit the JSON, that file is classic's.

use serde_json::{json, Value};

const TOPICS: &str = include_str!("../../data/help.json");

fn topics() -> Vec<Value> {
    serde_json::from_str(TOPICS).unwrap_or_default()
}

fn strs(t: &Value, key: &str) -> Vec<String> {
    t[key].as_array().map(|a| a.iter().filter_map(|k| k.as_str().map(str::to_lowercase)).collect()).unwrap_or_default()
}

/// No topic or no match: the compact index (id, title, keywords) and a hint, not every topic.
pub fn help(topic: Option<&str>) -> Value {
    let q = topic.unwrap_or("").trim().to_lowercase();
    let all = topics();
    let index = |query: Value| {
        let index: Vec<Value> = all.iter().map(|t| json!({ "id": t["id"], "title": t["title"], "keywords": t["keywords"] })).collect();
        json!({ "query": query, "index": index, "hint": "No exact match — call help again with one of these topic ids for the full how-to." })
    };
    if q.is_empty() {
        return index(Value::Null);
    }
    let text = |t: &Value, k: &str| t[k].as_str().unwrap_or("").to_lowercase();
    let matched: Vec<Value> = all
        .iter()
        .filter(|t| {
            text(t, "id").contains(&q)
                || text(t, "title").contains(&q)
                || text(t, "summary").contains(&q)
                || strs(t, "keywords").iter().any(|k| k.contains(&q) || q.contains(k.as_str()))
        })
        .cloned()
        .collect();
    if matched.is_empty() {
        index(json!(q))
    } else {
        json!({ "query": q, "topics": matched })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_topic_and_no_match_like_envkit_help() {
        let all = help(None);
        assert!(all["query"].is_null());
        let n = all["index"].as_array().unwrap().len();
        assert!(n >= 30, "{n} topics");
        assert!(all["index"][0].get("how").is_none(), "the index is compact");

        let ed = help(Some("  Editor "));
        assert_eq!(ed["query"], "editor");
        let ids: Vec<&str> = ed["topics"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap()).collect();
        assert!(ids.contains(&"editor"), "{ids:?}");
        assert!(ed["topics"][0]["how"].as_array().is_some_and(|h| !h.is_empty()));

        // A keyword inside a longer question matches too (q.includes(k)).
        assert!(help(Some("how do i use phpstorm here"))["topics"].as_array().is_some_and(|t| t.iter().any(|t| t["id"] == "editor")));

        let none = help(Some("zzqqxx"));
        assert_eq!(none["query"], "zzqqxx");
        assert_eq!(none["index"].as_array().unwrap().len(), n);
    }

    /// Whether `text` offers `word`: a word of its own, in any letter case, that "is not offered"
    /// doesn't follow.
    fn names(text: &str, word: &str) -> bool {
        let (text, word) = (text.to_lowercase(), word.to_lowercase());
        let part = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '-' || c == '_');
        text.match_indices(&word).any(|(at, w)| {
            let after = &text[at + w.len()..];
            !part(text[..at].chars().next_back()) && !part(after.chars().next()) && !after.starts_with(" is not offered")
        })
    }

    /// An assistant and the command line repeat what the help says: a service in it that the app
    /// can't install sends people looking for something that isn't there. `keywords` are left out:
    /// they are what a person may search for ("elasticsearch" leads to OpenSearch), not an offer.
    #[test]
    fn help_names_only_installable_services() {
        const WORDS: &[(&str, &str)] = &[
            ("nginx", "nginx"), ("Apache", "apache"), ("Caddy", "caddy"), ("FrankenPHP", "frankenphp"), ("PHP", "php"),
            ("MySQL", "mysql"), ("MariaDB", "mysql"), ("PostgreSQL", "postgres"), ("MongoDB", "mongodb"), ("Redis", "redis"),
            ("Valkey", "valkey"), ("KeyDB", "keydb"), ("Dragonfly", "dragonfly"), ("Memcached", "memcached"),
            ("Meilisearch", "meilisearch"), ("Typesense", "typesense"), ("Elasticsearch", "elasticsearch"), ("OpenSearch", "opensearch"),
            ("Mailpit", "mailpit"), ("MailHog", "mailhog"), ("Mercure", "mercure"), ("Soketi", "soketi"), ("Centrifugo", "centrifugo"),
            ("RabbitMQ", "rabbitmq"), ("Kafka", "kafka"), ("Beanstalkd", "beanstalkd"), ("MinIO", "minio"), ("SILO", "silo"),
            ("RustFS", "rustfs"), ("Garage", "garage"), ("Node", "nodejs"), ("Bun", "bun"), ("Deno", "deno"), ("Go", "go"),
            ("Rust", "rust"), ("Java", "java"), ("Tomcat", "tomcat"), ("Python", "python"), ("phpMyAdmin", "phpmyadmin"), ("Adminer", "adminer"),
            ("ClickHouse", "clickhouse"),
        ];
        let mut texts: Vec<(String, String)> = topics()
            .iter()
            .map(|t| {
                let how: Vec<&str> = t["how"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                let text = [&t["title"], &t["summary"], &t["where"]].map(|v| v.as_str().unwrap_or("").to_string()).join("\n") + "\n" + &how.join("\n");
                (format!("help.json {}", t["id"]), text)
            })
            .collect();
        for file in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../envkitd/src/cli/help")).unwrap().flatten() {
            texts.push((file.file_name().to_string_lossy().into(), std::fs::read_to_string(file.path()).unwrap()));
        }
        texts.push(("SKILL.md".into(), crate::api::mcp_setup::SKILL_MD.into()));
        texts.push(("GUIDANCE_MD".into(), crate::api::mcp_setup::GUIDANCE_MD.into()));
        let catalog = crate::services::installer::catalog();
        let installable = |id: &str| catalog.iter().any(|a| a.id == id) || crate::engine::EXTRA_UNITS.iter().any(|(u, ..)| *u == id);
        let missing: Vec<String> = texts
            .iter()
            .flat_map(|(place, text)| WORDS.iter().filter(|(word, id)| names(text, word) && !installable(id)).map(move |(word, _)| format!("{place}: help names {word}, but it can't be installed")))
            .collect();
        assert!(missing.is_empty(), "{}", missing.join("\n"));
        // Neither has a Windows build, so a text that names one says where it runs.
        for id in ["valkey", "typesense"] {
            assert!(!catalog.iter().any(|a| a.id == id && a.os == "windows"), "{id} has a Windows build now: say so in the help");
            let silent: Vec<&str> = texts.iter().filter(|(_, t)| names(t, id) && !t.contains("macOS")).map(|(place, _)| place.as_str()).collect();
            assert!(silent.is_empty(), "{id} is offered on every system: {silent:?}");
        }
    }

    /// The `debug_site` prompt is not in this app: `prompts/list` doesn't offer it.
    #[test]
    fn help_and_the_skill_offer_no_debug_site_prompt() {
        assert!(!TOPICS.contains("debug_site"), "help.json names debug_site");
        assert!(!include_str!("../api/mcp_setup/SKILL.md").contains("debug_site"), "SKILL.md names debug_site");
    }
}
