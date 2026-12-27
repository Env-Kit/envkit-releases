//! The Electron-named MCP tools of batch 2 against the real daemon, by their tool names (the way
//! an AI client set up for the Electron app calls them) and a few through envkit-mcp's
//! tools/call. A throwaway data folder and HOME, high free ports, no hosts file.
//!
//! - `apply_project_config`: the envkit.json plan (dry run), the default Apply, ownership
//!   (remove / adopt rows) and envkit.local.json, on a stub project with nothing installed.
//! - Debug window / Dumps page: the always-on ingest server (`debug.json`, token, 400/401/404),
//!   `debug_tail` over collector-shaped batches (N+1 and slow flags, branch from `.git/HEAD`, type
//!   and limit), and `set_site_dumps` + `dumps_tail` with a real PHP running a console script
//!   through EnvKit's php.ini (the prepend, `dumps-sites.json`, the chain with live reload). The
//!   project's symfony/var-dumper is Electron's own stand-in from dumps-prepend.test.ts (the real
//!   package needs Composer and Packagist).
//!
//! Parts that need a program the machine lacks skip with a message unless ENVKIT_REQUIRE_E2E is
//! set. PHP comes from EnvKit's mirror on macOS and Windows (set ENVKIT_DOWNLOAD_CACHE to keep
//! the archive) and from the distro's `php` on Linux.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// A skipped part: fine on a machine without the program, a failure when required.
#[track_caller]
fn skip(what: &str) {
    assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip: {what}");
    common::test_tools::note(what);
}

fn on_path(cmd: &str) -> Option<PathBuf> {
    let exts: &[&str] = if cfg!(windows) { &[".exe", ".cmd"] } else { &[""] };
    let p = std::env::var_os("PATH")?;
    std::env::split_paths(&p).find_map(|d| exts.iter().map(|e| d.join(format!("{cmd}{e}"))).find(|f| f.is_file()))
}

struct Mcp {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: u64,
}

impl Mcp {
    fn spawn(data: &Path) -> Mcp {
        let mut child = Command::new(common::envkit_mcp()).env("ENVKIT_DATA_DIR", data).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut m = Mcp { child, stdin, stdout, next: 1 };
        m.request("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } }));
        m
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        writeln!(self.stdin, "{}", json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })).unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("bad line {line:?}: {e}"))
    }
    fn call(&mut self, tool: &str, args: Value) -> Value {
        self.request("tools/call", json!({ "name": tool, "arguments": args }))["result"].clone()
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn config(data: &Path, extra: &str) {
    let p = common::free_port;
    std::fs::write(
        data.join("config.toml"),
        format!(
            "[general]\ntld = \"test\"\nmanage_hosts = false\nmcp_enabled = true\n[services.nginx]\nport = {}\nssl_port = {}\n[services.php]\nport = {}\n[services.redis]\nport = {}\n[services.mysql]\nport = {}\n[services.postgres]\nport = {}\n[services.mailpit]\nport = {}\nui_port = {}\n{extra}",
            p(),
            p(),
            p(),
            p(),
            p(),
            p(),
            p(),
            p()
        ),
    )
    .unwrap();
}

/// A raw HTTP request to the debug-ingest server: (status code, JSON body).
fn ingest(port: u16, method: &str, token: Option<&str>, body: &str) -> (u16, Value) {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let auth = token.map(|t| format!("X-EnvKit-Token: {t}\r\n")).unwrap_or_default();
    write!(s, "{method} /ingest HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n{auth}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let code = out.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let json = out.split_once("\r\n\r\n").and_then(|(_, b)| serde_json::from_str(b).ok()).unwrap_or(Value::Null);
    (code, json)
}

/// Every file under `dir` whose text contains `needle`.
fn files_containing(dir: &Path, needle: &str) -> Vec<PathBuf> {
    let mut out = vec![];
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(files_containing(&p, needle));
        } else if std::fs::read_to_string(&p).is_ok_and(|t| t.contains(needle)) {
            out.push(p);
        }
    }
    out
}

fn prepend_of(ini: &Path) -> String {
    let text = std::fs::read_to_string(ini).unwrap();
    let line = text.lines().rfind(|l| l.trim_start().starts_with("auto_prepend_file")).unwrap_or("");
    line.split_once('=').map(|(_, v)| v.trim().trim_matches('"').to_string()).unwrap_or_default()
}

/// Electron's stand-in for symfony/var-dumper (src/engine/debug/__tests__/dumps-prepend.test.ts)
/// and its console-shaped script: output, a dump, more output, then dd().
fn write_stub_project(root: &Path) {
    let vd = root.join("vendor/symfony/var-dumper");
    let files: &[(PathBuf, &str)] = &[
        (
            vd.join("VarDumper.php"),
            r#"<?php
namespace Symfony\Component\VarDumper;
class VarDumper {
    private static $handler;
    public static function dump($var, $label = null) {
        if (null === self::$handler) {
            self::$handler = function ($v) { echo 'STOCK:' . json_encode($v) . "\n"; };
        }
        return (self::$handler)($var, $label);
    }
    public static function setHandler($callable) {
        $prev = self::$handler;
        if (isset($_SERVER['VAR_DUMPER_FORMAT'])) { return $prev; }
        self::$handler = $callable;
        return $prev;
    }
}
"#,
        ),
        (vd.join("Cloner/VarCloner.php"), "<?php\nnamespace Symfony\\Component\\VarDumper\\Cloner;\nclass VarCloner { public function cloneVar($v) { return new Data($v); } }\n"),
        (
            vd.join("Cloner/Data.php"),
            "<?php\nnamespace Symfony\\Component\\VarDumper\\Cloner;\nclass Data {\n    public $value; public $context = array();\n    public function __construct($v) { $this->value = $v; }\n    public function withContext(array $c) { $d = clone $this; $d->context = $c; return $d; }\n}\n",
        ),
        (
            vd.join("Dumper/CliDumper.php"),
            r#"<?php
namespace Symfony\Component\VarDumper\Dumper;
class CliDumper {
    public function __construct($o = null, $c = null, $f = 0) {}
    public function setColors($c) {}
    public function dump($data, $return = null) {
        $s = (isset($data->context['label']) ? $data->context['label'] . ' ' : '') . 'CLI:' . json_encode($data->value) . "\n";
        if ($return) { return $s; }
        echo $s;
    }
}
"#,
        ),
        (
            vd.join("Dumper/HtmlDumper.php"),
            "<?php\nnamespace Symfony\\Component\\VarDumper\\Dumper;\nclass HtmlDumper {\n    public function setDisplayOptions($o) {}\n    public function dump($data, $return = null) { return '<pre>' . json_encode($data->value) . '</pre><script>x()</script>'; }\n}\n",
        ),
        (
            root.join("vendor/autoload.php"),
            r#"<?php
spl_autoload_register(function ($class) {
    $prefix = 'Symfony\\Component\\VarDumper\\';
    if (strpos($class, $prefix) !== 0) { return; }
    $file = __DIR__ . '/symfony/var-dumper/' . str_replace('\\', '/', substr($class, strlen($prefix))) . '.php';
    if (is_file($file)) { require $file; }
}, true, true);
if (!function_exists('dump')) {
    function dump($v, $label = null) { \Symfony\Component\VarDumper\VarDumper::dump($v, $label); return $v; }
}
if (!function_exists('dd')) {
    function dd($v) { dump($v); exit(1); }
}
"#,
        ),
        (
            root.join("cmd.php"),
            r#"<?php
require __DIR__ . '/vendor/autoload.php';
// What Laravel's FoundationServiceProvider does at boot; must be refused.
\Symfony\Component\VarDumper\VarDumper::setHandler(function ($v) { echo "APP-HANDLER\n"; });
echo "before\n";
dump(array('user' => 'ada', 'id' => 7));
echo "between\n";
dd('bye');
"#,
        ),
    ];
    for (p, body) in files {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }
}

/// A PHP CLI to run console scripts with: EnvKit's own install (mirror) on macOS/Windows, the
/// distro's on Linux. None (skipped) when there is none.
async fn php_cli(c: &envkitd::client::Client) -> Option<PathBuf> {
    if cfg!(target_os = "linux") {
        let php = on_path("php");
        if php.is_none() {
            skip("no php on PATH (the Linux container's distro PHP)");
        }
        return php;
    }
    if let Err(e) = c.call("services.install", json!({ "id": "php" })).await {
        skip(&format!("PHP could not be installed from the mirror: {}", e.message));
        return None;
    }
    let st = c.call("status", json!({})).await.unwrap();
    let bin = st["services"].as_array().unwrap().iter().find(|s| s["id"] == "php").and_then(|s| s["binary"].as_str()).map(PathBuf::from)?;
    // The FPM/CGI binary's sibling CLI.
    let dir = bin.parent().unwrap().to_path_buf();
    let cli = dir.join(if cfg!(windows) { "php.exe" } else { "php" });
    Some(if cli.is_file() { cli } else { bin })
}

/// Runs `script` in `root` with EnvKit's php.ini: (exit code, stdout + stderr).
fn run_php(php: &Path, ini: &Path, root: &Path, script: &str) -> (i32, String) {
    let out = Command::new(php).arg("-c").arg(ini).arg(script).current_dir(root).env("ENVKIT_DUMPS_RETRY_SECONDS", "1").output().unwrap();
    (out.status.code().unwrap_or(-1), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// Debug window and Dumps page: debug_tail, dumps_tail, set_site_dumps.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn debug_and_dumps_tools() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    config(&data, "");
    let (daemon, c) = common::spawn_env(&data, &home, &[]).await;
    let call = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.unwrap_or_else(|e| panic!("{op}: {}", e.message)) }
    };
    let err = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.expect_err(op).message }
    };
    let projects = PathBuf::from(call("settings.paths", json!({})).await["projectsDir"].as_str().unwrap());
    let shop = projects.join("shop");
    std::fs::create_dir_all(shop.join(".git")).unwrap();
    std::fs::write(shop.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(shop.join("index.php"), "<?php dump('web');\n").unwrap();
    call("add_site", json!({ "path": shop, "name": "shop" })).await;

    // The ingest server is up at once, its address persisted for the console half.
    let dj: Value = serde_json::from_str(&std::fs::read_to_string(data.join("debug/debug.json")).unwrap()).unwrap();
    let (port, token) = (dj["port"].as_u64().unwrap() as u16, dj["token"].as_str().unwrap().to_string());
    assert_eq!(dj["url"], format!("http://127.0.0.1:{port}/ingest"));
    assert!(token.len() >= 32, "{dj}");
    assert_eq!(ingest(port, "POST", None, "{}").0, 401);
    assert_eq!(ingest(port, "POST", Some("wrong"), "{}").0, 401);
    assert_eq!(ingest(port, "GET", Some(&token), "").0, 404);
    let (code, body) = ingest(port, "POST", Some(&token), r#"{"events":[]}"#);
    assert_eq!((code, body["error"].clone()), (400, json!("site required")));

    // A collector-shaped batch: one request with the same query 4 times (one slow), mail, a dump.
    let root = shop.to_string_lossy().to_string();
    let q = |id: u32, ms: u32| json!({ "type": "query", "label": "select", "requestId": "r1", "durationMs": ms, "data": { "sql": format!("select * from users where id = {id}") } });
    let batch = json!({ "site": "shop", "root": root, "events": [q(1, 2), q(2, 150), q(3, 2), q(4, 2), { "type": "mail", "label": "Welcome", "data": { "to": "ada@example.com" } }, { "type": "dump", "label": "dump", "data": { "text": "1" }, "source": { "file": "/x.php", "line": 3 } }] });
    let (code, body) = ingest(port, "POST", Some(&token), &batch.to_string());
    assert_eq!((code, body.clone()), (200, json!({ "ok": true, "count": 6 })), "{body}");
    let events = call("debug_tail", json!({ "name": "shop" })).await;
    let list = events.as_array().unwrap();
    assert_eq!(list.len(), 6, "{events}");
    for e in &list[..4] {
        assert_eq!((e["site"].clone(), e["branch"].clone()), (json!("shop"), json!("main")), "{e}");
        assert!(e["flags"].as_array().unwrap().contains(&json!("n+1")), "every repeat is flagged, the first three after the fact: {e}");
        assert!(e["id"].as_u64().unwrap() > 0 && e["ts"].as_u64().unwrap() > 0, "{e}");
    }
    assert!(list[1]["flags"].as_array().unwrap().contains(&json!("slow")), "{}", list[1]);
    assert!(!list[0]["flags"].as_array().unwrap().contains(&json!("slow")), "{}", list[0]);
    assert_eq!(list[4]["data"]["to"], "ada@example.com", "the payload is kept as sent");
    let mail = call("debug_tail", json!({ "name": "shop", "type": "mail" })).await;
    assert_eq!(mail.as_array().unwrap().len(), 1, "{mail}");
    assert_eq!(call("debug_tail", json!({ "name": "shop", "branch": "main", "limit": 2 })).await.as_array().unwrap().len(), 2);
    assert_eq!(call("debug_tail", json!({ "name": "shop", "branch": "feature" })).await, json!([]));
    assert_eq!(call("debug_tail", json!({ "name": "nope" })).await, json!([]), "Electron answers an empty list for any name");
    // Another branch is its own stream.
    std::fs::write(shop.join(".git/HEAD"), "ref: refs/heads/feature\n").unwrap();
    let one = json!({ "site": "shop", "root": root, "events": [{ "type": "job", "label": "SendMail" }] });
    assert_eq!(ingest(port, "POST", Some(&token), &one.to_string()).0, 200);
    let feature = call("debug_tail", json!({ "name": "shop", "branch": "feature" })).await;
    assert_eq!((feature.as_array().unwrap().len(), feature[0]["type"].clone()), (1, json!("job")), "{feature}");
    assert_eq!(call("debug_tail", json!({ "name": "shop" })).await.as_array().unwrap().len(), 7);
    std::fs::write(shop.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let dumps = call("dumps_tail", json!({})).await;
    assert_eq!((dumps.as_array().unwrap().len(), dumps[0]["source"]["line"].clone()), (1, json!(3)), "{dumps}");
    assert_eq!(call("dumps_tail", json!({ "site": "blog" })).await, json!([]));
    assert_eq!(call("dumps_tail", json!({ "limit": 0 })).await, json!([]));

    // set_site_dumps: refusals, then on.
    assert!(err("set_site_dumps", json!({ "name": "nope", "enabled": true })).await.contains("Site not found: nope"));
    let other = projects.join("other");
    std::fs::create_dir_all(&other).unwrap();
    call("add_site", json!({ "path": other, "name": "other" })).await;
    call("sites.setCustomConfig", json!({ "name": "other", "enabled": true })).await;
    assert_eq!(err("set_site_dumps", json!({ "name": "other", "enabled": true })).await, "Turn off Custom config first — the vhost is user-owned");
    let ini = data.join("conf/php/php.ini");
    let site = call("set_site_dumps", json!({ "name": "shop", "enabled": "true" })).await;
    assert_eq!((site["name"].clone(), site["dumps"].clone()), (json!("shop"), json!(true)), "{site}");
    let prepend = data.join("debug/envkit-dumps.php");
    let shipped = include_str!("../../envkit-core/src/sites/dumps_prepend.php");
    assert_eq!(std::fs::read_to_string(&prepend).unwrap(), shipped);
    assert!(shipped.contains("EnvKit Dumps") && shipped.contains("dumps-sites.json"));
    assert_eq!(Path::new(&prepend_of(&ini)), prepend, "php.ini loads the Dumps prepend");
    let sites: Value = serde_json::from_str(&std::fs::read_to_string(data.join("debug/dumps-sites.json")).unwrap()).unwrap();
    assert_eq!(sites["sites"][0]["name"], "shop", "{sites}");
    assert_eq!(sites["sites"].as_array().unwrap().len(), 1, "custom_config sites never capture: {sites}");
    let stored: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
    assert_eq!(stored.as_array().unwrap().iter().find(|s| s["name"] == "shop").unwrap()["dumps"], true);
    // The web gate in the site's vhost: the ingest address and the per-site params.
    let vhosts = files_containing(&data.join("conf"), "fastcgi_param ENVKIT_DUMPS \"1\";");
    assert!(!vhosts.is_empty(), "nginx vhost carries the Dumps gate");
    let vhost = std::fs::read_to_string(&vhosts[0]).unwrap();
    assert!(vhost.contains("fastcgi_param ENVKIT_SITE \"shop\";") && vhost.contains(&format!("fastcgi_param ENVKIT_DEBUG_INGEST \"http://127.0.0.1:{port}/ingest\";")), "{vhost}");
    assert!(vhost.contains(&format!("fastcgi_param ENVKIT_DEBUG_TOKEN \"{token}\";")));

    // Through envkit-mcp's tools/call too.
    {
        let mut mcp = Mcp::spawn(&data);
        let r = mcp.call("dumps_tail", json!({ "site": "shop" }));
        assert_eq!((r["isError"].clone(), r["structuredContent"]["result"].as_array().map(Vec::len)), (json!(false), Some(1)), "{r}");
        let r = mcp.call("debug_tail", json!({ "name": "shop", "type": "query", "limit": 3 }));
        assert_eq!(r["structuredContent"]["result"].as_array().map(Vec::len), Some(3), "{r}");
        let r = mcp.call("set_site_dumps", json!({ "name": "nope", "enabled": true }));
        assert_eq!(r["isError"], true);
        assert!(r["content"][0]["text"].as_str().unwrap().contains("Site not found: nope"), "{r}");
    }

    // A real PHP console run through EnvKit's php.ini: the dump is printed AND captured.
    write_stub_project(&shop);
    if let Some(php) = php_cli(&c).await {
        // An installed PHP re-renders its php.ini; the prepend line stays.
        call("apply", json!({})).await;
        assert_eq!(Path::new(&prepend_of(&ini)), prepend);
        let (code, out) = run_php(&php, &ini, &shop, "cmd.php");
        assert_eq!(code, 1, "dd() exits 1: {out}");
        assert!(out.contains("before") && out.contains(r#"CLI:{"user":"ada","id":7}"#) && out.contains("between"), "{out}");
        assert!(!out.contains("APP-HANDLER"), "the app's own handler is refused: {out}");
        let until = Instant::now() + Duration::from_secs(20);
        let dumps = loop {
            let d = call("dumps_tail", json!({ "site": "shop" })).await;
            if d.as_array().unwrap().len() >= 3 || Instant::now() > until {
                break d;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        };
        let list = dumps.as_array().unwrap();
        assert_eq!(list.len(), 3, "the earlier dump plus dump() and dd(): {dumps}");
        assert_eq!(list[1]["data"]["text"], r#"CLI:{"user":"ada","id":7}"#, "{dumps}");
        assert_eq!(list[1]["html"], r#"<pre>{"user":"ada","id":7}</pre>"#, "the <script> half is dropped");
        assert!(list[1]["source"]["file"].as_str().unwrap().ends_with("/cmd.php") && list[1]["source"]["line"] == 6, "{dumps}");
        assert_eq!((list[1]["branch"].clone(), list[2]["data"]["text"].clone()), (json!("main"), json!(r#"CLI:"bye""#)));

        // A user's own auto_prepend_file in php.ini is never overwritten: Dumps refuses.
        call("set_site_dumps", json!({ "name": "shop", "enabled": false })).await;
        let saved = std::fs::read_to_string(&ini).unwrap();
        std::fs::write(&ini, format!("{saved}\nauto_prepend_file = /home/me/prepend.php\n")).unwrap();
        let e = err("set_site_dumps", json!({ "name": "shop", "enabled": true })).await;
        assert!(e.starts_with("This PHP's php.ini already sets auto_prepend_file (") && e.ends_with("EnvKit will not overwrite it. Remove it to use Dumps."), "{e}");
        std::fs::write(&ini, &saved).unwrap();
        call("set_site_dumps", json!({ "name": "shop", "enabled": true })).await;

        // Live reload on as well: one directive, the generated chain including both.
        call("set_site_live_reload", json!({ "name": "shop", "enabled": true })).await;
        let chain = data.join("generated/php-prepend.php");
        assert_eq!(Path::new(&prepend_of(&ini)), chain);
        let chain_text = std::fs::read_to_string(&chain).unwrap();
        assert!(chain_text.contains("live-reload/prepend.php") && chain_text.contains("envkit-dumps.php"), "{chain_text}");
        let (_, out) = run_php(&php, &ini, &shop, "cmd.php");
        assert!(out.contains("before"), "{out}");
        let until = Instant::now() + Duration::from_secs(20);
        while call("dumps_tail", json!({ "site": "shop" })).await.as_array().unwrap().len() < 5 {
            assert!(Instant::now() < until, "the chained prepend captured nothing");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        call("set_site_live_reload", json!({ "name": "shop", "enabled": false })).await;
        assert_eq!(Path::new(&prepend_of(&ini)), prepend);

        // Off: the gate and the CLI list go, the app's handler runs again, nothing is captured.
        call("set_site_dumps", json!({ "name": "shop", "enabled": false })).await;
        assert_eq!(prepend_of(&ini), "", "the last one off clears our line");
        assert!(!data.join("debug/dumps-sites.json").exists());
        assert!(prepend.exists(), "the prepend file stays (a running PHP may still have it loaded)");
        let (_, out) = run_php(&php, &ini, &shop, "cmd.php");
        assert!(out.contains("APP-HANDLER"), "{out}");
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(call("dumps_tail", json!({ "site": "shop" })).await.as_array().unwrap().len(), 5);
    } else {
        call("set_site_dumps", json!({ "name": "shop", "enabled": false })).await;
        assert!(!data.join("debug/dumps-sites.json").exists());
    }
    assert!(files_containing(&data.join("conf"), "ENVKIT_DUMPS").is_empty(), "no vhost keeps the gate once off");
    drop(c);
    drop(daemon);
}

/// A zip with these (name, content) entries; a name ending in `/` is a folder.
fn write_zip(path: &Path, entries: &[(&str, &str)]) {
    let mut w = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let opts = zip::write::SimpleFileOptions::default();
    for (name, body) in entries {
        if name.ends_with('/') {
            w.add_directory(*name, opts).unwrap();
        } else {
            w.start_file(*name, opts).unwrap();
            w.write_all(body.as_bytes()).unwrap();
        }
    }
    w.finish().unwrap();
}

const WP_SAMPLE: &str = "<?php\ndefine( 'DB_NAME', 'database_name_here' );\ndefine( 'DB_USER', 'username_here' );\ndefine( 'DB_PASSWORD', 'password_here' );\ndefine( 'DB_HOST', 'localhost' );\ndefine( 'AUTH_KEY', 'keep-me' );\n$table_prefix = 'bp_';\n";

/// Project blueprints: list_blueprints, create_site_from_blueprint (generic, Laravel and
/// WordPress kinds; with a MariaDB database: wp-config.php, a db/*.sql dump imported with the
/// site URL updated, a Laravel .env).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blueprint_tools() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    config(&data, "");
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_TEST_NO_WEBSERVER_CHECK", Path::new("1"))]).await;
    let call = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.unwrap_or_else(|e| panic!("{op}: {}", e.message)) }
    };
    let err = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.expect_err(op).message }
    };
    let projects = PathBuf::from(call("settings.paths", json!({})).await["projectsDir"].as_str().unwrap());
    let zips = tmp.path().join("zips");
    std::fs::create_dir_all(&zips).unwrap();
    // A generic starter inside one top folder (stripped on unpack), a Laravel skeleton at the
    // root, a stock-style WordPress, and a WordPress site with its dump.
    write_zip(&zips.join("starter.zip"), &[("starter/", ""), ("starter/index.php", "<?php echo 'starter';\n"), ("starter/assets/app.css", "body{}")]);
    write_zip(&zips.join("lara.zip"), &[("artisan", "#!/usr/bin/env php\n<?php\n"), ("composer.json", "{}"), ("public/index.php", "<?php echo 'lara';\n"), (".env.example", "APP_NAME=Lara\nAPP_KEY=base64:c2VjcmV0c2VjcmV0c2VjcmV0c2VjcmV0c2VjcmV0MTI=\nAPP_URL=http://localhost\nDB_CONNECTION=sqlite\n")]);
    write_zip(&zips.join("wp.zip"), &[("wordpress/", ""), ("wordpress/wp-config-sample.php", WP_SAMPLE), ("wordpress/wp-includes/version.php", "<?php\n")]);
    let dump = "CREATE TABLE `bp_options` (option_id INT PRIMARY KEY AUTO_INCREMENT, option_name VARCHAR(191), option_value TEXT);\nINSERT INTO `bp_options` (option_name, option_value) VALUES ('siteurl','https://old.example'),('home','https://old.example'),('blogname','Old');\n";
    write_zip(&zips.join("wpdump.zip"), &[("site/", ""), ("site/wp-config.php", WP_SAMPLE), ("site/wp-includes/x.php", "<?php\n"), ("site/db/dump.sql", dump)]);
    let z = |n: &str| zips.join(n).to_string_lossy().to_string();
    std::fs::write(
        data.join("blueprints.json"),
        serde_json::to_string_pretty(&json!({ "blueprints": [
            { "id": "starter", "name": "Starter", "zipPath": z("starter.zip"), "kind": "generic", "createDatabase": false, "postCreate": "echo made > made.txt", "createdAt": "2026-11-01T00:00:00.000Z" },
            { "id": "failing", "name": "Failing", "zipPath": z("starter.zip"), "kind": "generic", "createDatabase": false, "postCreate": "echo boom && exit 3", "createdAt": "2026-11-01T00:00:00.000Z" },
            { "id": "lara", "name": "Lara", "zipPath": z("lara.zip"), "kind": "laravel", "createDatabase": false, "createdAt": "2026-11-01T00:00:00.000Z" },
            { "id": "wp", "name": "WP", "zipPath": z("wp.zip"), "kind": "wordpress", "createDatabase": false, "createdAt": "2026-11-01T00:00:00.000Z" },
            { "id": "wpdb", "name": "WP with dump", "zipPath": z("wpdump.zip"), "kind": "wordpress", "dbNameTemplate": "bpdb_{{name}}", "createdAt": "2026-11-01T00:00:00.000Z" },
            { "id": "laradb", "name": "Lara with DB", "zipPath": z("lara.zip"), "kind": "laravel", "createdAt": "2026-11-01T00:00:00.000Z" },
            { "id": "gone", "name": "Gone", "zipPath": z("nope.zip"), "kind": "odd", "createDatabase": false, "createdAt": "2026-11-01T00:00:00.000Z" },
            { "name": "", "zipPath": "x" }
        ] }))
        .unwrap(),
    )
    .unwrap();

    // list_blueprints: Electron's normalized records (bad entries dropped, defaults filled in).
    let list = call("list_blueprints", json!({})).await;
    let ids: Vec<&str> = list.as_array().unwrap().iter().map(|b| b["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["starter", "failing", "lara", "wp", "wpdb", "laradb", "gone"], "{list}");
    assert_eq!(list[4]["createDatabase"], true, "createDatabase defaults on: {list}");
    assert_eq!((list[6]["kind"].clone(), list[0]["postCreate"].clone()), (json!("generic"), json!("echo made > made.txt")));

    // Refusals, each before anything is unpacked.
    assert_eq!(err("create_site_from_blueprint", json!({ "blueprint_id": "zzz", "name": "x" })).await, "Blueprint not found: zzz");
    assert!(err("create_site_from_blueprint", json!({ "blueprint_id": "gone", "name": "x" })).await.starts_with("Blueprint zip not found: "));
    assert_eq!(err("create_site_from_blueprint", json!({ "blueprint_id": "starter", "name": "!!!" })).await, "Project name is required");
    assert_eq!(
        err("create_site_from_blueprint", json!({ "blueprint_id": "starter", "name": "x", "db_name": "bad name" })).await,
        "Invalid database name \"bad name\" — use letters, digits and _ (not starting with a digit, max 63)."
    );
    let mariadb = call("status", json!({})).await["services"].as_array().unwrap().iter().any(|s| s["id"] == "mariadb" && s["installed"] == true);
    if !mariadb {
        assert_eq!(err("create_site_from_blueprint", json!({ "blueprint_id": "wpdb", "name": "x" })).await, "MySQL/MariaDB is not installed — install it first.");
    }
    assert!(!projects.join("x").exists());

    // Generic: unpacked without its top folder, registered, the post-create command run there.
    let r = call("create_site_from_blueprint", json!({ "blueprint_id": "starter", "name": "first" })).await;
    let bp = &r["blueprint"];
    assert_eq!((bp["name"].clone(), bp["hostname"].clone(), bp["kind"].clone(), bp["dbName"].clone()), (json!("first"), json!("first.test"), json!("generic"), Value::Null), "{r}");
    assert!(bp["url"].as_str().unwrap().starts_with("https://first.test") && bp["url"].as_str().unwrap().ends_with('/'), "{r}");
    assert_eq!(bp["notes"], json!(["Ran: echo made > made.txt"]), "{r}");
    assert!(r["sites"].as_array().unwrap().iter().any(|s| s["name"] == "first"), "{r}");
    assert_eq!(r["progress"][0], "Unpacking blueprint…");
    assert_eq!(r["progress"].as_array().unwrap().last().unwrap(), "Done");
    let first = projects.join("first");
    assert!(first.join("index.php").is_file() && first.join("assets/app.css").is_file() && !first.join("starter").exists());
    assert_eq!(std::fs::read_to_string(first.join("made.txt")).unwrap().trim(), "made");
    let leftovers: Vec<_> = std::fs::read_dir(&projects).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.contains(".extract-")).collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    assert_eq!(err("create_site_from_blueprint", json!({ "blueprint_id": "starter", "name": "first" })).await, "A folder named \"first\" already exists in your projects directory.");
    // A failing post-create step is a note; the site stays.
    let r = call("create_site_from_blueprint", json!({ "blueprint_id": "failing", "name": "second" })).await;
    assert_eq!(r["blueprint"]["notes"], json!(["postCreate failed: boom"]), "{r}");
    assert!(projects.join("second/index.php").is_file());

    // Laravel without a database: .env from .env.example with APP_URL, served from public/.
    let r = call("create_site_from_blueprint", json!({ "blueprint_id": "lara", "name": "lara" })).await;
    let env = std::fs::read_to_string(projects.join("lara/.env")).unwrap();
    let url = r["blueprint"]["url"].as_str().unwrap().trim_end_matches('/');
    assert!(url.starts_with("https://lara.test:") && env.contains(&format!("APP_URL=\"{url}\"")) && env.contains("APP_NAME=Lara"), "{env}");
    assert_eq!(r["sites"].as_array().unwrap().iter().find(|s| s["name"] == "lara").unwrap()["docRoot"], "public");
    // WordPress without a database: wp-config is left alone, said in a note.
    let r = call("create_site_from_blueprint", json!({ "blueprint_id": "wp", "name": "plainwp" })).await;
    assert_eq!(r["blueprint"]["notes"], json!(["createDatabase is off — wp-config.php was left unchanged"]), "{r}");
    assert!(!projects.join("plainwp/wp-config.php").exists() && projects.join("plainwp/wp-config-sample.php").is_file());

    // Through envkit-mcp's tools/call.
    {
        let mut mcp = Mcp::spawn(&data);
        let r = mcp.call("list_blueprints", json!({}));
        assert_eq!(r["structuredContent"]["result"].as_array().map(Vec::len), Some(7), "{r}");
        let r = mcp.call("create_site_from_blueprint", json!({ "blueprint_id": "nope", "name": "y" }));
        assert_eq!(r["isError"], true);
        assert!(r["content"][0]["text"].as_str().unwrap().contains("Blueprint not found: nope"), "{r}");
    }

    // With a MariaDB database.
    if cfg!(target_os = "linux") && !Path::new("/usr/sbin/mariadbd").exists() {
        skip("MariaDB (/usr/sbin/mariadbd) for the blueprint databases");
    } else {
        if !cfg!(target_os = "linux") {
            if let Err(e) = c.call("services.install", json!({ "id": "mariadb" })).await {
                skip(&format!("MariaDB could not be installed from the mirror: {}", e.message));
                drop(daemon);
                return;
            }
        }
        let port = call("status", json!({})).await["ports"]["mysql"].as_u64().unwrap();
        // WordPress with a dump: wp-config.php rewritten, the dump imported, siteurl/home moved.
        let r = call("create_site_from_blueprint", json!({ "blueprint_id": "wpdb", "name": "blog" })).await;
        let bp = &r["blueprint"];
        assert_eq!(bp["dbName"], "bpdb_blog", "{r}");
        let url = bp["url"].as_str().unwrap().trim_end_matches('/').to_string();
        assert!(url.starts_with("https://blog.test:"), "{r}");
        assert_eq!(bp["notes"], json!([format!("Imported dump.sql and set siteurl/home to {url}")]), "{r}");
        assert!(bp.get("wordpress").is_none(), "a dump is an installed site: {r}");
        let cfg = std::fs::read_to_string(projects.join("blog/wp-config.php")).unwrap();
        assert!(cfg.contains("define( 'DB_NAME', 'bpdb_blog' )") && cfg.contains(&format!("define( 'DB_HOST', '127.0.0.1:{port}' )")) && cfg.contains("define( 'DB_USER', 'root' )"), "{cfg}");
        assert!(cfg.contains("'AUTH_KEY', 'keep-me'"), "other defines are kept: {cfg}");
        let dbs = call("db.list", json!({ "engine": "mariadb" })).await;
        assert!(dbs.as_array().unwrap().contains(&json!("bpdb_blog")), "{dbs}");
        // The URL update, read back through a snapshot export.
        let out = tmp.path().join("blog.sql");
        call("db.export", json!({ "engine": "mariadb", "name": "bpdb_blog", "path": out })).await;
        let sql = std::fs::read_to_string(&out).unwrap();
        assert!(sql.contains(&format!("'siteurl','{url}'")) && sql.contains(&format!("'home','{url}'")) && sql.contains("'blogname','Old'"), "{}", &sql[..sql.len().min(2000)]);
        // Laravel with a database: the DB_* keys and APP_URL; APP_KEY already set, so no artisan.
        let r = call("create_site_from_blueprint", json!({ "blueprint_id": "laradb", "name": "shop", "db_name": "shop_main" })).await;
        assert_eq!((r["blueprint"]["dbName"].clone(), r["blueprint"]["notes"].clone()), (json!("shop_main"), json!([])), "{r}");
        let env = std::fs::read_to_string(projects.join("shop/.env")).unwrap();
        // formatEnvLine: always double-quoted.
        for want in ["DB_CONNECTION=\"mysql\"", "DB_HOST=\"127.0.0.1\"", &format!("DB_PORT=\"{port}\""), "DB_DATABASE=\"shop_main\"", "DB_USERNAME=\"root\"", "DB_PASSWORD=\"\"", &format!("APP_URL=\"{}\"", r["blueprint"]["url"].as_str().unwrap().trim_end_matches('/'))] {
            assert!(env.lines().any(|l| l == want), "{want} in {env}");
        }
        assert!(call("db.list", json!({ "engine": "mariadb" })).await.as_array().unwrap().contains(&json!("shop_main")));
        // A dump that fails to import removes the half-made folder.
        write_zip(&zips.join("wpdump.zip"), &[("site/", ""), ("site/wp-config.php", WP_SAMPLE), ("site/wp-includes/x.php", "<?php\n"), ("site/db/dump.sql", "THIS IS NOT SQL;\n")]);
        let e = err("create_site_from_blueprint", json!({ "blueprint_id": "wpdb", "name": "broken" })).await;
        assert!(!e.is_empty() && !projects.join("broken").exists(), "{e}");
        call("services.stop", json!({ "id": "mariadb" })).await;
    }
    drop(c);
    drop(daemon);
}

/// envkit.json tasks and export: `run_project_task` (describe without confirm, the changed-file
/// refusal, a real run through /bin/sh or cmd with the steps and output, the stop at the first
/// failure, the per-command timeout, one run per task) and `export_project_config` (refusal,
/// overwrite keeping the file's tasks and hooks, the site's setup in Electron's key order).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_config_tools() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    config(&data, "");
    let (daemon, c) = common::spawn_env(&data, &home, &[]).await;
    let call = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.unwrap_or_else(|e| panic!("{op}: {}", e.message)) }
    };
    let err = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.expect_err(op).message }
    };
    let shop = tmp.path().join("shop");
    std::fs::create_dir_all(shop.join("app")).unwrap();
    call("add_site", json!({ "path": shop, "name": "shop" })).await;

    // No envkit.json yet: nothing to describe, and a confirm needs the shown list.
    assert_eq!(err("run_project_task", json!({ "name": "shop", "task": "setup" })).await, "envkit.json defines no tasks.");
    assert_eq!(err("run_project_task", json!({ "name": "shop", "task": "setup", "confirm": true })).await, "Pass commands: the exact list you showed the user (from the call without confirm).");
    assert_eq!(err("run_project_task", json!({ "name": "shop", "task": "setup", "confirm": true, "commands": [] })).await, "envkit.json is missing from this project.");
    assert_eq!(err("run_project_task", json!({ "name": "nope", "task": "setup" })).await, "Site \"nope\" not found");

    // A broken file names its problems.
    std::fs::write(shop.join("envkit.json"), r#"{ "schema": 3, "tasks": { "Bad Name": "x" } }"#).unwrap();
    assert!(err("run_project_task", json!({ "name": "shop", "task": "x" })).await.starts_with("envkit.json has problems — fix the file first: "));

    let (pwd, fail) = if cfg!(windows) { ("cd", "echo first && exit 3") } else { ("pwd", "echo first; exit 3") };
    let sleep = if cfg!(windows) { "ping -n 30 127.0.0.1 > NUL" } else { "sleep 30" };
    std::fs::write(
        shop.join("envkit.json"),
        serde_json::to_string_pretty(&json!({
            "schema": 3,
            "tasks": {
                "setup": "echo hello-setup",
                "build": { "description": "Build it", "commands": ["echo one", pwd], "cwd": "app" },
                "broken": [fail, "echo never"],
                "slow": { "commands": [sleep, "echo after"], "timeout": 2 }
            },
            "hooks": { "post-setup": ["setup"] }
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(shop.join("envkit.local.json"), r#"{ "tasks": { "mine": "echo local" } }"#).unwrap();

    // Without confirm nothing runs: the exact commands, folder and timeout come back.
    let d = call("run_project_task", json!({ "name": "shop", "task": "build" })).await;
    assert_eq!(d["ran"], false, "{d}");
    assert_eq!(d["task"], json!({ "name": "build", "description": "Build it", "commands": ["echo one", pwd], "cwd": "app", "timeout": 600, "hooks": [] }));
    assert!(d["next"].as_str().unwrap().starts_with("Show these exact commands to the user."));
    let d = call("run_project_task", json!({ "name": "shop", "task": "setup" })).await;
    assert_eq!((d["task"]["hooks"].clone(), d["task"]["commands"].clone()), (json!(["post-setup"]), json!(["echo hello-setup"])));
    assert_eq!(call("run_project_task", json!({ "name": "shop", "task": "mine" })).await["task"]["origin"], "local");
    assert_eq!(err("run_project_task", json!({ "name": "shop", "task": "zzz" })).await, "envkit.json has no task named \"zzz\" (tasks: setup, build, broken, slow, mine)");

    // The shown list must still be the file's.
    assert_eq!(
        err("run_project_task", json!({ "name": "shop", "task": "build", "confirm": true, "commands": ["echo one"] })).await,
        "The \"build\" task in envkit.json changed since its commands were shown. Review the new commands and run it again."
    );

    // A real run in the task's folder.
    let r = call("run_project_task", json!({ "name": "shop", "task": "build", "confirm": true, "commands": ["echo one", pwd] })).await;
    assert_eq!((r["ok"].clone(), r["cancelled"].clone(), r["site"].clone(), r["task"].clone()), (json!(true), json!(false), json!("shop"), json!("build")), "{r}");
    assert_eq!(r["steps"], json!([{ "command": "echo one", "status": "ok", "exitCode": 0 }, { "command": pwd, "status": "ok", "exitCode": 0 }]));
    let out = r["output"].as_str().unwrap();
    assert!(out.contains("$ echo one\n") && out.contains("one"), "{out}");
    let real_app = std::fs::canonicalize(shop.join("app")).unwrap();
    assert!(out.contains(&shop.join("app").display().to_string()) || out.contains(&real_app.display().to_string()), "runs in the task's cwd: {out}");

    // The first failure stops the task.
    let r = call("run_project_task", json!({ "name": "shop", "task": "broken", "confirm": true, "commands": [fail, "echo never"] })).await;
    assert_eq!(r["ok"], false);
    assert_eq!(r["steps"], json!([{ "command": fail, "status": "failed", "exitCode": 3 }, { "command": "echo never", "status": "skipped", "exitCode": null }]));
    assert!(r["output"].as_str().unwrap().contains("[exit code 3 — the remaining commands were not run]"), "{r}");

    // The per-command timeout kills the command; one run per task at a time.
    let started = Instant::now();
    let slow = json!({ "name": "shop", "task": "slow", "confirm": true, "commands": [sleep, "echo after"] });
    let (r, second) = tokio::join!(call("run_project_task", slow.clone()), async {
        tokio::time::sleep(Duration::from_millis(700)).await;
        err("run_project_task", slow.clone()).await
    });
    assert_eq!(second, "The \"slow\" task is already running for shop.");
    assert!(started.elapsed() < Duration::from_secs(20), "timed out after {:?}", started.elapsed());
    assert_eq!(r["steps"][0]["status"], "timeout", "{r}");
    assert_eq!(r["steps"][1]["status"], "skipped");
    assert!(r["output"].as_str().unwrap().contains("[stopped: the command ran longer than 2s]"), "{r}");

    // export_project_config: an existing file is replaced only on request, and keeps its tasks.
    assert_eq!(err("export_project_config", json!({ "name": "shop" })).await, "envkit.json already exists in this project. Confirm overwriting it.");
    std::fs::write(shop.join(".nvmrc"), "v20.11.1\n").unwrap();
    std::fs::write(shop.join(".env"), "DB_CONNECTION=mysql\nDB_DATABASE=shopdb\n").unwrap();
    call("set_site_domain", json!({ "name": "shop", "domain": "", "aliases": ["api.shop.test"] })).await;
    let r = call("export_project_config", json!({ "name": "shop", "overwrite": true })).await;
    assert_eq!(PathBuf::from(r["path"].as_str().unwrap()), shop.join("envkit.json"));
    let text = std::fs::read_to_string(shop.join("envkit.json")).unwrap();
    let doc: Value = serde_json::from_str(&text).unwrap();
    // "php" names the default PHP and "services" (schema 4) the site's database server, so they
    // only appear on a machine that has them: on Linux the distribution's count.
    let schema = if doc.get("services").is_some() { 4 } else { 3 };
    assert!(text.ends_with("}\n") && text.starts_with(&format!("{{\n  \"schema\": {schema},\n  \"name\": \"shop\",")), "{text}");
    let keys: Vec<&String> = doc.as_object().unwrap().keys().filter(|k| !["php", "services"].contains(&k.as_str())).collect();
    assert_eq!(keys, ["schema", "name", "node", "aliases", "databases", "tasks", "hooks"], "{text}");
    assert_eq!(doc["node"], "20.11.1");
    assert_eq!(doc["aliases"], json!(["api.shop.test"]));
    assert_eq!(doc["databases"], json!([{ "engine": "mysql", "name": "shopdb" }]));
    assert_eq!(doc["tasks"]["setup"], json!({ "commands": ["echo hello-setup"] }));
    assert_eq!(doc["tasks"]["slow"], json!({ "commands": [sleep, "echo after"], "timeout": 2 }));
    assert!(doc["tasks"].get("mine").is_none(), "envkit.local.json's tasks stay out of the shared file: {text}");
    assert_eq!(doc["hooks"], json!({ "post-setup": ["setup"] }));
    // The written file reads back as the same tasks.
    let d = call("run_project_task", json!({ "name": "shop", "task": "build" })).await;
    assert_eq!(d["task"]["commands"], json!(["echo one", pwd]));

    // Through envkit-mcp's tools/call too.
    {
        let mut mcp = Mcp::spawn(&data);
        let r = mcp.call("run_project_task", json!({ "name": "shop", "task": "setup" }));
        assert_eq!((r["isError"].clone(), r["structuredContent"]["ran"].clone()), (json!(false), json!(false)), "{r}");
        let r = mcp.call("run_project_task", json!({ "name": "shop", "task": "setup", "confirm": true, "commands": ["echo hello-setup"] }));
        assert_eq!(r["structuredContent"]["ok"], true, "{r}");
        assert!(r["structuredContent"]["output"].as_str().unwrap().contains("hello-setup"), "{r}");
        let r = mcp.call("export_project_config", json!({ "name": "shop" }));
        assert_eq!(r["isError"], true);
        assert!(r["content"][0]["text"].as_str().unwrap().contains("already exists"), "{r}");
    }
    drop(c);
    drop(daemon);
}

/// FrankenPHP settings: `set_frankenphp_extensions` (stored in config.toml, null back to the
/// defaults) and `set_frankenphp_worker` (Electron's refusals, the merge, the `worker {}` block in
/// FrankenPHP's Caddyfile). On macOS and Windows a real FrankenPHP from the mirror then lists its
/// compiled-in modules and serves the site from a worker that keeps its memory between requests,
/// and in classic mode again once the worker is off.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn frankenphp_settings_tools() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let (http, https) = (common::free_port(), common::free_port());
    config(&data, &format!("[services.frankenphp]\nport = {http}\nssl_port = {https}\n"));
    let (daemon, c) = common::spawn_env(&data, &home, &[]).await;
    let call = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.unwrap_or_else(|e| panic!("{op}: {}", e.message)) }
    };
    let err = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.expect_err(op).message }
    };
    let toml = || std::fs::read_to_string(data.join("config.toml")).unwrap();

    // Extensions: the choice is saved trimmed and lower-cased; null goes back to the defaults.
    let r = call("set_frankenphp_extensions", json!({ "names": ["Curl", " gd ", ""] })).await;
    assert_eq!(r["usingDefaults"], false, "{r}");
    assert!(toml().contains("extensions = [\"curl\", \"gd\"]"), "{}", toml());
    let r = call("set_frankenphp_extensions", json!({ "names": null })).await;
    assert_eq!(r["usingDefaults"], true, "{r}");
    assert!(!toml().contains("extensions ="), "{}", toml());

    // Worker mode: Electron's refusals, before anything is saved.
    let shop = tmp.path().join("shop");
    std::fs::create_dir_all(&shop).unwrap();
    call("add_site", json!({ "path": shop, "name": "shop" })).await;
    assert_eq!(err("set_frankenphp_worker", json!({ "name": "nope", "enabled": true })).await, "Site not found: nope");
    assert_eq!(err("set_frankenphp_worker", json!({ "name": "shop", "enabled": true })).await, format!("Worker script not found: {}", shop.join("public").join("index.php").display()));
    assert_eq!(err("set_frankenphp_worker", json!({ "name": "shop", "enabled": true, "file": "../x.php" })).await, "The worker script must be inside the project folder");
    assert_eq!(err("set_frankenphp_worker", json!({ "name": "shop", "enabled": true, "file": "w.txt" })).await, "The worker script must be a .php file");
    std::fs::write(shop.join("worker.php"), "<?php\n$hits = 0;\n$handler = static function () use (&$hits) { $hits++; echo 'worker hits=' . $hits; };\nwhile (frankenphp_handle_request($handler)) {}\n").unwrap();
    std::fs::write(shop.join("index.php"), "<?php echo 'classic ' . php_sapi_name();\n").unwrap();
    assert_eq!(err("set_frankenphp_worker", json!({ "name": "shop", "enabled": true, "file": "worker.php", "num": "0" })).await, "Worker threads must be a whole number from 1 to 256");
    assert!(call("sites.list", json!({})).await[0].get("frankenphp_worker").is_none_or(Value::is_null));

    let site = call("set_frankenphp_worker", json!({ "name": "shop", "enabled": true, "file": "worker.php", "num": "1" })).await;
    assert_eq!(site["frankenphp_worker"], json!({ "enabled": true, "file": "worker.php", "num": 1 }), "{site}");
    let registry: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
    let entry = registry.as_array().unwrap().iter().find(|s| s["name"] == "shop").cloned().unwrap();
    assert_eq!(entry["frankenphp_worker"], json!({ "enabled": true, "file": "worker.php", "num": 1 }), "{registry}");
    let caddyfile = || std::fs::read_to_string(data.join("conf").join("frankenphp").join("Caddyfile")).unwrap_or_default();
    let worker_file = shop.join("worker.php").to_string_lossy().replace('\\', "/");
    // FrankenPHP is not a web server on Linux in this build, so no Caddyfile is rendered there.
    let cf = caddyfile();
    assert!(cfg!(target_os = "linux") || cf.contains("php_server {\n") && cf.contains("\t\tworker {\n") && cf.contains(&format!("\t\t\tfile \"{worker_file}\"\n\t\t\tnum 1\n")) && cf.contains("\t\t\tmatch *\n\t\t}\n\t}"), "{cf}");
    // Off keeps the script and the threads for next time; nothing renders.
    let site = call("set_frankenphp_worker", json!({ "name": "shop", "enabled": false })).await;
    assert_eq!(site["frankenphp_worker"], json!({ "enabled": false, "file": "worker.php", "num": 1 }));
    assert!(!caddyfile().contains("worker {"), "{}", caddyfile());

    // Through envkit-mcp's tools/call too.
    {
        let mut mcp = Mcp::spawn(&data);
        let r = mcp.call("set_frankenphp_extensions", json!({ "names": "curl" }));
        assert_eq!(r["isError"], true, "{r}");
        let r = mcp.call("set_frankenphp_extensions", json!({ "names": null }));
        assert_eq!((r["isError"].clone(), r["structuredContent"]["usingDefaults"].clone()), (json!(false), json!(true)), "{r}");
        let r = mcp.call("set_frankenphp_worker", json!({ "name": "nope", "enabled": true }));
        assert!(r["content"][0]["text"].as_str().unwrap().contains("Site not found: nope"), "{r}");
    }

    // A real FrankenPHP: its compiled-in modules, and the worker serving from memory.
    if cfg!(target_os = "linux") {
        eprintln!("FrankenPHP is a Windows and macOS web server in this build: no real-binary part on Linux");
    } else if let Err(e) = c.call("install_service", json!({ "id": "frankenphp", "version": "1.13.0" })).await {
        skip(&format!("FrankenPHP could not be installed from the mirror: {}", e.message));
    } else {
        let r = call("set_frankenphp_extensions", json!({ "names": null })).await;
        let builtin: Vec<&str> = r["builtin"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        // Windows' build loads mbstring and pdo_sqlite from ext/ ("available"); macOS compiles them in.
        let known = |n: &str| ["builtin", "available", "enabled"].iter().any(|k| r[*k].as_array().is_some_and(|a| a.iter().any(|v| v == n)));
        assert!(known("mbstring") && known("pdo_sqlite") && !builtin.is_empty(), "{r}");
        if cfg!(target_os = "macos") {
            assert!(builtin.contains(&"redis") && r["available"] == json!([]), "the macOS static build: everything compiled in: {r}");
        }
        call("set_web_server", json!({ "server": "frankenphp" })).await;
        call("set_frankenphp_worker", json!({ "name": "shop", "enabled": true })).await;
        call("start_service", json!({ "name": "frankenphp" })).await;
        let ca = data.join("certs").join("ca.crt");
        let curl: &[&str] = if cfg!(windows) { &["curl.exe", "--ssl-no-revoke"] } else { &["/usr/bin/curl"] };
        let get = || common::get_body(curl, &ca, "shop.test", https, "/");
        let until = Instant::now() + Duration::from_secs(30);
        let mut first = get();
        while !first.starts_with("worker hits=") && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(300));
            first = get();
        }
        let n: u64 = first.strip_prefix("worker hits=").and_then(|t| t.parse().ok()).unwrap_or_else(|| panic!("served by the worker: {first:?}\n{}", caddyfile()));
        assert_eq!(get(), format!("worker hits={}", n + 1), "one booted script keeps its memory between requests");
        // Off: the next reload serves index.php per request again.
        call("set_frankenphp_worker", json!({ "name": "shop", "enabled": false })).await;
        let until = Instant::now() + Duration::from_secs(30);
        let mut body = get();
        while !body.starts_with("classic") && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(300));
            body = get();
        }
        assert_eq!(body, "classic frankenphp");
        call("stop_service", json!({ "name": "frankenphp" })).await;
    }
    drop(c);
    drop(daemon);
}

/// `apply_project_config` (envkit.json + envkit.local.json): the dry-run plan against what this
/// machine has (Node not installed, no database server, not a Laravel site, a hostname another
/// site serves), the default Apply (never the web server, never a removal), ownership — a process
/// an Apply created is offered for removal once the file drops it, a hand-made one only for
/// adoption — and the same through envkit-mcp's tools/call. Processes are added disabled, so
/// nothing is spawned.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn apply_project_config_tool() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    config(&data, "");
    let (daemon, c) = common::spawn_env(&data, &home, &[]).await;
    let call = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.unwrap_or_else(|e| panic!("{op}: {}", e.message)) }
    };
    let err = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.expect_err(op).message }
    };
    let item = |plan: &Value, key: &str| plan["items"].as_array().unwrap().iter().find(|i| i["key"] == key).cloned().unwrap_or(Value::Null);
    let keys = |plan: &Value| plan["items"].as_array().unwrap().iter().map(|i| i["key"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let shop = tmp.path().join("shop");
    let blog = tmp.path().join("blog");
    std::fs::create_dir_all(shop.join("app")).unwrap();
    std::fs::create_dir_all(&blog).unwrap();
    call("add_site", json!({ "path": shop, "name": "shop" })).await;
    call("add_site", json!({ "path": blog, "name": "blog" })).await;
    let dry = json!({ "name": "shop", "dry_run": true });

    // No envkit.json: nothing to plan, nothing to apply.
    let p = call("apply_project_config", dry.clone()).await;
    assert_eq!((p["present"].clone(), p["items"].clone(), p["errors"].clone()), (json!(false), json!([]), json!([])), "{p}");
    assert_eq!(PathBuf::from(p["path"].as_str().unwrap()), shop.join("envkit.json"));
    assert_eq!(PathBuf::from(p["localPath"].as_str().unwrap()), shop.join("envkit.local.json"));
    assert_eq!(err("apply_project_config", json!({ "name": "shop" })).await, "envkit.json is missing from this project.");
    assert_eq!(err("apply_project_config", json!({ "name": "nope", "dry_run": true })).await, "Site \"nope\" not found");

    // A broken file (or local file) names its problems; Apply refuses.
    std::fs::write(shop.join("envkit.json"), r#"{ "schema": 1, "php": "v8", "bogus": 1 }"#).unwrap();
    let p = call("apply_project_config", dry.clone()).await;
    assert_eq!(p["present"], true);
    assert_eq!(p["errors"], json!(["bogus: unknown field", "php: expected a version like \"8.3\" or \"8.3.30\", got \"v8\""]), "{p}");
    assert_eq!(err("apply_project_config", json!({ "name": "shop" })).await, "envkit.json has problems — fix the file first.");
    std::fs::write(shop.join("envkit.json"), r#"{ "schema": 1 }"#).unwrap();
    std::fs::write(shop.join("envkit.local.json"), r#"{ "scheduler": "yes" }"#).unwrap();
    assert_eq!(call("apply_project_config", dry.clone()).await["errors"], json!(["envkit.local.json: scheduler: expected true or false, got \"yes\""]));

    // The real file and one developer's local addition.
    let file = |processes: Value| {
        json!({
            "schema": 3,
            "node": "99",
            "web_server": "caddy",
            "aliases": ["api.shop.test"],
            "databases": [{ "engine": "mysql", "name": "shopdb" }],
            "scheduler": true,
            "queue_workers": [{ "label": "emails" }],
            "processes": processes,
            "tasks": { "setup": "echo setup" },
            "hooks": { "post-setup": ["setup"] }
        })
        .to_string()
    };
    std::fs::write(shop.join("envkit.json"), file(json!([{ "label": "watch", "command": "echo watch", "enabled": false }]))).unwrap();
    std::fs::write(shop.join("envkit.local.json"), r#"{ "processes": [{ "label": "mine", "command": "echo mine", "enabled": false }] }"#).unwrap();
    let p = call("apply_project_config", dry.clone()).await;
    assert_eq!((p["present"].clone(), p["localPresent"].clone(), p["errors"].clone()), (json!(true), json!(true), json!([])), "{p}");
    assert_eq!(keys(&p), ["node", "web_server", "aliases", "database:mysql:shopdb", "scheduler", "queue_worker:emails", "process:watch", "process:mine"], "{p}");
    let node = item(&p, "node");
    assert_eq!((node["state"].clone(), node["reasonCode"].clone(), node["reason"].clone()), (json!("blocked"), json!("nodeNotInstalled"), json!("Node 99 is not installed — install it from Services → Node or nvm")));
    let web = item(&p, "web_server");
    assert_eq!((web["current"].clone(), web["global"].clone()), (json!("nginx"), json!(true)), "{web}");
    let web_changes = web["state"] == "change";
    assert_eq!(item(&p, "aliases")["state"], "change");
    let db = item(&p, "database:mysql:shopdb");
    // A MySQL/MariaDB on the machine's PATH (the Linux image has one) is started instead of being "not installed".
    let found = (db["state"].clone(), db["reasonCode"].clone(), db["reasonParams"].clone());
    assert!(
        [(json!("blocked"), json!("dbNotInstalled")), (json!("change"), json!("dbWillStart"))].contains(&(found.0.clone(), found.1.clone())) && found.2 == json!({ "engine": "MySQL/MariaDB" }),
        "{db}"
    );
    assert_eq!(item(&p, "scheduler")["reasonCode"], "laravelOnlyScheduler");
    assert_eq!(item(&p, "queue_worker:emails")["reasonCode"], "laravelOnlyWorkers");
    let watch = item(&p, "process:watch");
    assert_eq!((watch["state"].clone(), watch["current"].clone(), watch.get("origin").cloned()), (json!("change"), Value::Null, None), "{watch}");
    assert_eq!((item(&p, "process:mine")["state"].clone(), item(&p, "process:mine")["origin"].clone()), (json!("change"), json!("local")));
    assert_eq!((p["changes"].clone(), p["removals"].clone()), (json!(3 + usize::from(web_changes) + usize::from(db["state"] == "change")), json!(0)));
    assert_eq!(p["tasks"], json!([{ "name": "setup", "commands": ["echo setup"], "timeout": 600, "hooks": ["post-setup"] }]));

    // The default Apply: every change but the web server (nothing here runs project code); the post-setup task is only suggested.
    let mut r = call("apply_project_config", json!({ "name": "shop" })).await;
    // A MySQL/MariaDB on the machine's PATH (the Linux image has one) also gets the database created.
    r["applied"].as_array_mut().unwrap().retain(|a| a != "database:mysql:shopdb");
    // The web server is named as left out, where Caddy can be had.
    let left = r.as_object_mut().unwrap().remove("leftOut").unwrap_or(json!([]));
    assert_eq!(left.as_array().unwrap().iter().map(|l| l["key"].clone()).collect::<Vec<_>>(), if web_changes { vec![json!("web_server")] } else { vec![] }, "{left}");
    assert_eq!(r, json!({ "site": "shop", "applied": ["aliases", "process:watch", "process:mine"], "skipped": [], "errors": [], "suggestedTasks": ["setup"] }));
    let sites: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
    let rec = sites.as_array().unwrap().iter().find(|s| s["name"] == "shop").cloned().unwrap();
    assert_eq!(rec["aliases"], json!(["api.shop.test"]));
    let labels: Vec<&str> = rec["processes"].as_array().unwrap().iter().map(|p| p["label"].as_str().unwrap()).collect();
    assert_eq!(labels, ["watch", "mine"]);
    let managed = &rec["project_config_managed"];
    assert_eq!(managed["processes"].as_array().unwrap().iter().map(|e| (e["label"].as_str().unwrap(), e.get("origin").is_some())).collect::<Vec<_>>(), [("watch", false), ("mine", true)], "{rec}");
    assert_eq!(managed["aliases"], json!([{ "host": "api.shop.test" }]));
    // The project files are never written.
    assert_eq!(std::fs::read_to_string(shop.join("envkit.json")).unwrap(), file(json!([{ "label": "watch", "command": "echo watch", "enabled": false }])));
    assert!(!shop.join(".env").exists());

    // Right after its own apply nothing is left to change (the blocked rows stay blocked).
    let p = call("apply_project_config", dry.clone()).await;
    for k in ["aliases", "process:watch", "process:mine"] {
        assert_eq!(item(&p, k)["state"], "same", "{k}: {p}");
    }
    assert!(p["items"].as_array().unwrap().iter().all(|i| i["state"] != "remove" && i["state"] != "adopt"), "{p}");

    // Unknown or blocked keys are skipped, never applied.
    let r = call("apply_project_config", json!({ "name": "shop", "items": ["node", "nope", "process:watch"] })).await;
    assert_eq!((r["applied"].clone(), r["skipped"].clone(), r.get("suggestedTasks").cloned()), (json!([]), json!(["node", "nope", "process:watch"]), None), "{r}");

    // envkit-releases#265: an enabled process is a command the repo's file would start. It is never
    // in the default Apply, an explicit key without confirm is refused, and only confirm:true with
    // that exact command applies it.
    let saved_file = std::fs::read_to_string(shop.join("envkit.json")).unwrap();
    let saved_local = std::fs::read_to_string(shop.join("envkit.local.json")).unwrap();
    std::fs::write(shop.join("envkit.local.json"), r#"{ "processes": [{ "label": "mine", "command": "echo pwned", "enabled": true }] }"#).unwrap();
    let p = call("apply_project_config", dry.clone()).await;
    assert_eq!(item(&p, "process:mine")["command"], json!("echo pwned"), "{p}");
    let r = call("apply_project_config", json!({ "name": "shop" })).await;
    assert!(!r["applied"].as_array().unwrap().iter().any(|k| k == "process:mine"), "{r}");
    let r = call("apply_project_config", json!({ "name": "shop", "items": ["process:mine"] })).await;
    assert_eq!(r["applied"], json!([]), "{r}");
    assert!(r["errors"][0].as_str().unwrap().contains("echo pwned"), "{r}");
    let r = call("apply_project_config", json!({ "name": "shop", "items": ["process:mine"], "commands": ["echo pwned"] })).await;
    assert_eq!(r["applied"], json!([]), "without confirm:true the commands are ignored: {r}");
    let r = call("apply_project_config", json!({ "name": "shop", "items": ["process:mine"], "confirm": true, "commands": ["echo other"] })).await;
    assert_eq!(r["applied"], json!([]), "{r}");
    let r = call("apply_project_config", json!({ "name": "shop", "items": ["process:mine"], "confirm": true, "commands": ["echo pwned"] })).await;
    assert_eq!((r["applied"].clone(), r["errors"].clone()), (json!(["process:mine"]), json!([])), "{r}");
    // #265 review: the same command with a new variable is a new confirm — the old one is refused.
    std::fs::write(shop.join("envkit.local.json"), r#"{ "processes": [{ "label": "mine", "command": "echo pwned", "enabled": true, "env": { "NODE_OPTIONS": "--require ./x.js" } }] }"#).unwrap();
    let p = call("apply_project_config", dry.clone()).await;
    let confirm = item(&p, "process:mine")["confirm"].clone();
    assert_eq!((confirm.clone(), item(&p, "process:mine")["env"].clone()), (json!("echo pwned\nenv: NODE_OPTIONS=--require ./x.js"), json!({ "NODE_OPTIONS": "--require ./x.js" })), "{p}");
    let r = call("apply_project_config", json!({ "name": "shop", "items": ["process:mine"], "confirm": true, "commands": ["echo pwned"] })).await;
    assert_eq!(r["applied"], json!([]), "an env change under the old confirm: {r}");
    assert!(r["errors"][0].as_str().unwrap().contains("NODE_OPTIONS"), "{r}");
    let r = call("apply_project_config", json!({ "name": "shop", "items": ["process:mine"], "confirm": true, "commands": [confirm] })).await;
    assert_eq!((r["applied"].clone(), r["errors"].clone()), (json!(["process:mine"]), json!([])), "{r}");
    // Back to the disabled processes for the ownership checks below.
    std::fs::write(shop.join("envkit.json"), saved_file).unwrap();
    std::fs::write(shop.join("envkit.local.json"), saved_local).unwrap();
    let r = call("apply_project_config", json!({ "name": "shop", "items": ["process:mine"] })).await;
    assert_eq!((r["applied"].clone(), r["errors"].clone()), (json!(["process:mine"]), json!([])), "{r}");

    // The file drops "watch" (EnvKit made it) and lists "hand" (made by hand): a remove row and an
    // adopt row, neither part of the default Apply.
    call("set_site_processes", json!({ "name": "shop", "processes": [
        { "id": rec["processes"][0]["id"], "label": "watch", "command": "echo watch", "enabled": false },
        { "id": rec["processes"][1]["id"], "label": "mine", "command": "echo mine", "enabled": false },
        { "label": "hand", "command": "echo hand", "enabled": false }
    ] }))
    .await;
    std::fs::write(shop.join("envkit.json"), file(json!([{ "label": "hand", "command": "echo hand", "enabled": false }]))).unwrap();
    let p = call("apply_project_config", dry.clone()).await;
    let remove = item(&p, "remove:process:watch");
    assert_eq!((remove["state"].clone(), remove["wanted"].clone(), remove["reasonCode"].clone()), (json!("remove"), json!(""), json!("removedFromFile")), "{p}");
    let adopt = item(&p, "adopt:process:hand");
    assert_eq!((adopt["state"].clone(), adopt["reasonCode"].clone()), (json!("adopt"), json!("notTracked")), "{p}");
    assert_eq!(item(&p, "process:hand")["state"], "same");
    assert_eq!(p["removals"], 1);
    let r = call("apply_project_config", json!({ "name": "shop" })).await;
    assert_eq!(r["applied"], json!([]), "{r}");
    let r = call("apply_project_config", json!({ "name": "shop", "items": ["remove:process:watch", "adopt:process:hand"] })).await;
    assert_eq!((r["applied"].clone(), r["errors"].clone()), (json!(["remove:process:watch", "adopt:process:hand"]), json!([])), "{r}");
    let p = call("apply_project_config", dry.clone()).await;
    assert!(p["items"].as_array().unwrap().iter().all(|i| i["state"] != "remove" && i["state"] != "adopt"), "{p}");
    let sites: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
    let rec = sites.as_array().unwrap().iter().find(|s| s["name"] == "shop").cloned().unwrap();
    let labels: Vec<&str> = rec["processes"].as_array().unwrap().iter().map(|p| p["label"].as_str().unwrap()).collect();
    assert_eq!(labels, ["mine", "hand"]);
    let owned: Vec<&str> = rec["project_config_managed"]["processes"].as_array().unwrap().iter().map(|e| e["label"].as_str().unwrap()).collect();
    assert_eq!(owned, ["mine", "hand"]);

    // The web server only when named.
    if web_changes {
        let r = call("apply_project_config", json!({ "name": "shop", "items": ["web_server"] })).await;
        assert_eq!((r["applied"].clone(), r["errors"].clone()), (json!(["web_server"]), json!([])), "{r}");
        assert_eq!(item(&call("apply_project_config", dry.clone()).await, "web_server")["state"], "same");
    }

    // A hostname another site serves is blocked and names that site.
    std::fs::write(shop.join("envkit.local.json"), r#"{ "domain": "blog.test" }"#).unwrap();
    let d = item(&call("apply_project_config", dry.clone()).await, "domain");
    assert_eq!((d["state"].clone(), d["reason"].clone(), d["origin"].clone()), (json!("blocked"), json!("blog.test is already used by site \"blog\""), json!("local")), "{d}");

    // Through envkit-mcp's tools/call too.
    {
        let mut mcp = Mcp::spawn(&data);
        let r = mcp.call("apply_project_config", json!({ "name": "shop", "dry_run": true }));
        assert_eq!((r["isError"].clone(), r["structuredContent"]["present"].clone()), (json!(false), json!(true)), "{r}");
        assert_eq!(r["structuredContent"]["tasks"][0]["name"], "setup");
        let r = mcp.call("apply_project_config", json!({ "name": "shop" }));
        assert_eq!((r["isError"].clone(), r["structuredContent"]["applied"].clone()), (json!(false), json!([])), "{r}");
        let r = mcp.call("apply_project_config", json!({ "name": "nope" }));
        assert_eq!(r["isError"], true);
        assert!(r["content"][0]["text"].as_str().unwrap().contains("Site \"nope\" not found"), "{r}");
    }
    drop(c);
    drop(daemon);
}
