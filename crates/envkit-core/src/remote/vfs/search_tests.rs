use std::sync::atomic::AtomicUsize;

use async_trait::async_trait;
use tokio::sync::mpsc;

use super::*;
use crate::remote::vfs::local::LocalVfs;
use crate::remote::vfs::{Caps, Children, Entry, Reader, RemoveOpts, WriteMode, Writer};

type ListFn = dyn Fn(&str) -> Result<Vec<Child>, VfsError> + Send + Sync;

/// Folders made up by a function: path → its entries.
struct Fake {
    list: Box<ListFn>,
    /// Links that lead to a folder.
    dir_links: Vec<&'static str>,
    delay: Duration,
    below: Mutex<Option<mpsc::Receiver<Below>>>,
    calls: AtomicUsize,
    done: AtomicUsize,
    now: AtomicUsize,
    most: AtomicUsize,
}

fn fake(list: impl Fn(&str) -> Result<Vec<Child>, VfsError> + Send + Sync + 'static) -> Fake {
    Fake { list: Box::new(list), dir_links: Vec::new(), delay: Duration::ZERO, below: Mutex::default(), calls: AtomicUsize::new(0), done: AtomicUsize::new(0), now: AtomicUsize::new(0), most: AtomicUsize::new(0) }
}

fn child(name: &str, kind: Kind) -> Child {
    Child { name: name.into(), kind, id: None }
}

fn dirs(names: &[&str]) -> Result<Vec<Child>, VfsError> {
    Ok(names.iter().map(|n| child(n, Kind::Dir)).collect())
}

#[async_trait]
impl Vfs for Fake {
    fn caps(&self) -> Caps {
        Caps::default()
    }
    async fn list(&self, _: &str) -> Result<Vec<Entry>, VfsError> {
        Err(VfsError::unsupported())
    }
    async fn children(&self, path: &str) -> Result<Children, VfsError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.most.fetch_max(self.now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
        tokio::time::sleep(self.delay).await;
        self.now.fetch_sub(1, Ordering::SeqCst);
        self.done.fetch_add(1, Ordering::SeqCst);
        let names = (self.list)(path)?;
        Ok(Children { names, unknown: usize::from(path == "/odd"), cut: path == "/huge" })
    }
    async fn below(&self, _: &str) -> Option<mpsc::Receiver<Below>> {
        self.below.guard().take()
    }
    async fn stat(&self, path: &str) -> Result<Entry, VfsError> {
        let kind = if self.dir_links.contains(&path) { Kind::Dir } else { Kind::File };
        Ok(Entry { name: String::new(), path: path.into(), kind, size: 0, mtime: None, perm: None, uid: None, gid: None, owner: None, group: None, target: None })
    }
    async fn mkdir(&self, _: &str) -> Result<(), VfsError> {
        Err(VfsError::unsupported())
    }
    async fn rename(&self, _: &str, _: &str, _: bool) -> Result<(), VfsError> {
        Err(VfsError::unsupported())
    }
    async fn remove(&self, _: &str, _: RemoveOpts) -> Result<u64, VfsError> {
        Err(VfsError::unsupported())
    }
    async fn open_read(&self, _: &str, _: u64) -> Result<Reader, VfsError> {
        Err(VfsError::unsupported())
    }
    async fn open_write(&self, _: &str, _: WriteMode) -> Result<Writer, VfsError> {
        Err(VfsError::unsupported())
    }
}

/// The whole search: its results' relative paths, sorted, and the last answer.
async fn all(s: &Searches, id: &str) -> (Vec<Value>, Value) {
    let mut hits = Vec::new();
    loop {
        let r = s.results(id, hits.len()).await.expect("the search is there");
        hits.extend(r["hits"].as_array().unwrap().iter().cloned());
        if !r["end"].is_null() {
            return (hits, r);
        }
    }
}

fn rels(hits: &[Value]) -> Vec<String> {
    let mut v: Vec<String> = hits.iter().map(|h| h["rel"].as_str().unwrap().replace('\\', "/")).collect();
    v.sort();
    v
}

async fn search(v: Arc<dyn Vfs>, conn: &str, start: &str, query: &str, limits: Limits) -> (Vec<Value>, Value) {
    let s = Searches::default();
    let id = s.start_with(conn, v, start, query, limits, LEASE).unwrap();
    all(&s, &id).await
}

#[test]
fn a_name_matches_in_any_case_and_any_script() {
    let m = |q: &str, n: &str| Matcher::new(q).unwrap().matches(n);
    assert!(m(" ERP ", "test.erp.example.com") && m("erp", "MyERP.PHP") && m("ÉTÉ", "été.txt") && m("отчёт", "ОТЧЁТ.doc"));
    // Letters only: nothing in the query is a pattern.
    assert!(!m("e*p", "erp") && !m(".", "erp") && m("[a]", "x[A].txt"));
    assert!(Matcher::new("  ").is_err() && Matcher::new(&"x".repeat(256)).is_err());
}

#[tokio::test]
async fn this_machine_is_searched_below_the_folder() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("erp-root");
    std::fs::create_dir_all(root.join("erp.example.com/public")).unwrap();
    std::fs::create_dir_all(root.join("test.example.com/src/config")).unwrap();
    std::fs::write(root.join("test.example.com/src/config/ERP.php"), "").unwrap();
    std::fs::write(root.join("test.example.com/src/other.php"), "").unwrap();
    let start = root.to_string_lossy().to_string();
    let (hits, end) = search(Arc::new(LocalVfs), "local", &start, "erp", LIMITS).await;
    // The path above the start folder has the word too: only names below it count.
    assert_eq!(rels(&hits), ["erp.example.com", "test.example.com/src/config/ERP.php"]);
    assert_eq!((end["end"].as_str(), end["folders"].as_u64(), end["unreadable"].as_u64()), (Some("complete"), Some(6), Some(0)), "{end}");
    let file = hits.iter().find(|h| h["name"] == "ERP.php").unwrap();
    assert_eq!((file["kind"].as_str(), file["targetDir"].as_bool()), (Some("file"), Some(false)));
    assert_eq!(std::path::Path::new(file["path"].as_str().unwrap()), root.join("test.example.com/src/config/ERP.php"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_back_up_is_named_and_not_entered() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("a/b")).unwrap();
    std::os::unix::fs::symlink(d.path(), d.path().join("a/b/loop")).unwrap();
    let (hits, end) = search(Arc::new(LocalVfs), "local", &d.path().to_string_lossy(), "loop", LIMITS).await;
    assert_eq!((rels(&hits), end["end"].as_str(), end["folders"].as_u64()), (vec!["a/b/loop".to_string()], Some("complete"), Some(3)));
    assert_eq!((hits[0]["kind"].as_str(), hits[0]["targetDir"].as_bool()), (Some("link"), Some(true)));
}

#[tokio::test]
async fn a_loop_ends() {
    // Links: never entered.
    let mut v = fake(|_| Ok(vec![child("loop", Kind::Link)]));
    v.dir_links = vec!["/s/loop"];
    let (hits, end) = search(Arc::new(v), "x", "/s", "loop", LIMITS).await;
    assert_eq!((hits.len(), hits[0]["targetDir"].as_bool(), end["end"].as_str()), (1, Some(true), Some("complete")));
    // A server that shows the link as the folder itself, with the folder's id.
    let v = fake(|_| Ok(vec![Child { name: "loop".into(), kind: Kind::Dir, id: Some("1:2".into()) }]));
    let (hits, end) = search(Arc::new(v), "x", "/s", "loop", LIMITS).await;
    assert_eq!((hits.len(), end["folders"].as_u64(), end["end"].as_str()), (2, Some(2), Some("complete")));
    // And one that gives no id: the depth ends it, and the list says it is incomplete.
    let (_, end) = search(Arc::new(fake(|_| dirs(&["loop"]))), "x", "/s", "none", Limits { depth: 5, ..LIMITS }).await;
    assert_eq!((end["folders"].as_u64(), end["end"].as_str()), (Some(6), Some("folders")));
}

#[tokio::test]
async fn a_server_cannot_name_its_way_out_of_the_folder() {
    let v = fake(|p| if p == "/s" { dirs(&["..", ".", "", "../etc", "/etc", "ok-etc"]) } else { Ok(vec![]) });
    let (hits, _) = search(Arc::new(v), "x", "/s", "etc", LIMITS).await;
    assert_eq!(rels(&hits), ["ok-etc"]);
}

#[tokio::test]
async fn the_limits_stop_the_search_and_say_so() {
    let wide = || Arc::new(fake(|_| dirs(&["erp1", "erp2", "erp3"])));
    let (hits, end) = search(wide(), "x", "/", "erp", Limits { results: 10, ..LIMITS }).await;
    assert_eq!((hits.len(), end["end"].as_str()), (10, Some("results")));
    let (_, end) = search(wide(), "x", "/", "none", Limits { folders: 20, ..LIMITS }).await;
    assert_eq!((end["folders"].as_u64(), end["end"].as_str()), (Some(20), Some("folders")));
    let mut slow = fake(|_| dirs(&["a", "b"]));
    slow.delay = Duration::from_millis(20);
    let (_, end) = search(Arc::new(slow), "x", "/", "none", Limits { time: Duration::from_millis(200), ..LIMITS }).await;
    assert_eq!(end["end"], "time");
}

#[tokio::test]
async fn unreadable_folders_are_counted_and_the_rest_is_searched() {
    let v = fake(|p| match p {
        "/" => dirs(&["root", "www"]),
        "/www" => Ok(vec![child("erp", Kind::File)]),
        _ => Err(VfsError::Denied("Permission denied.".into())),
    });
    let (hits, end) = search(Arc::new(v), "x", "/", "erp", LIMITS).await;
    assert_eq!((rels(&hits), end["unreadable"].as_u64(), end["end"].as_str()), (vec!["www/erp".to_string()], Some(1), Some("complete")));
    // The start folder itself: an error, not an empty list.
    let (_, end) = search(Arc::new(fake(|_| Err(VfsError::Denied("Permission denied.".into())))), "x", "/", "erp", LIMITS).await;
    assert_eq!((end["end"].as_str(), end["error"].as_str()), (Some("failed"), Some("Permission denied.")));
    // A connection that is gone: not every folder is tried.
    let v = Arc::new(fake(|p| if p == "/" { dirs(&["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"]) } else { Err(VfsError::Network("gone".into())) }));
    let (_, end) = search(v.clone(), "x", "/", "erp", LIMITS).await;
    assert_eq!((end["end"].as_str(), end["error"].as_str()), (Some("failed"), Some("gone")));
    assert!(v.calls.load(Ordering::SeqCst) < 11);
}

/// A search over an endless tree, a listing taking 10 ms.
fn endless() -> Arc<Fake> {
    let mut v = fake(|_| dirs(&["a", "b", "c"]));
    v.delay = Duration::from_millis(10);
    Arc::new(v)
}

async fn has_stopped(v: &Fake) {
    // What was already sent may finish.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let calls = v.calls.load(Ordering::SeqCst);
    assert!(calls > 0);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(v.calls.load(Ordering::SeqCst), calls, "the search went on");
}

#[tokio::test]
async fn cancel_ends_the_work() {
    let (s, v) = (Searches::default(), endless());
    let id = s.start("x", v.clone(), "/", "none").unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(s.cancel(&id) && !s.cancel(&id));
    has_stopped(&v).await;
    assert!(s.results(&id, 0).await.is_none());

    // The connection was closed in Files: the window hears why.
    let (id, other) = (s.start("x", v.clone(), "/", "none").unwrap(), s.start("y", endless(), "/", "none").unwrap());
    tokio::time::sleep(Duration::from_millis(50)).await;
    s.cancel_conn("x");
    assert_eq!(all(&s, &id).await.1["end"], "canceled");
    assert!(s.results(&other, 0).await.unwrap()["end"].is_null());
    has_stopped(&v).await;
}

#[tokio::test]
async fn a_search_nobody_asks_about_ends() {
    let (s, v) = (Searches::default(), endless());
    let id = s.start_with("x", v.clone(), "/", "none", LIMITS, Duration::from_millis(400)).unwrap();
    for _ in 0..4 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        *s.all.guard()[&id].asked.guard() = Instant::now();
    }
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(s.all.guard().is_empty());
    has_stopped(&v).await;
}

#[tokio::test]
async fn a_connection_gets_a_few_listings_at_once_however_many_searches() {
    let (s, v) = (Searches::default(), endless());
    for _ in 0..3 {
        s.start("x", v.clone(), "/", "none").unwrap();
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(v.most.load(Ordering::SeqCst), 4);
}

#[tokio::test]
async fn a_fast_way_is_used_after_the_first_folder() {
    let below = |items: Vec<Below>| {
        let v = fake(|_| Ok(vec![child("erp", Kind::Dir), child("www", Kind::Dir)]));
        let (tx, rx) = mpsc::channel(8);
        items.into_iter().for_each(|b| tx.try_send(b).unwrap());
        *v.below.guard() = Some(rx);
        Arc::new(v)
    };
    let names = || Below::Names(vec![("www/src".into(), Kind::Dir, true), ("www/src/ERP.php".into(), Kind::File, false), ("www/erp-link".into(), Kind::Link, true)]);
    let v = below(vec![names(), Below::Unreadable(2), Below::End]);
    let (hits, end) = search(v.clone(), "x", "/s", "erp", LIMITS).await;
    assert_eq!(rels(&hits), ["erp", "www/erp-link", "www/src/ERP.php"]);
    assert_eq!(hits.iter().find(|h| h["name"] == "ERP.php").unwrap()["path"], "/s/www/src/ERP.php");
    assert_eq!((end["end"].as_str(), end["folders"].as_u64(), end["unreadable"].as_u64()), (Some("complete"), Some(4), Some(2)));
    assert_eq!(v.calls.load(Ordering::SeqCst), 1);
    // Cut off before its end: never "complete".
    assert_eq!(search(below(vec![names()]), "x", "/s", "erp", LIMITS).await.1["end"], "failed");
    assert_eq!(search(below(vec![names(), Below::End]), "x", "/s", "erp", Limits { folders: 3, ..LIMITS }).await.1["end"], "folders");
    let (hits, end) = search(below(vec![names(), Below::End]), "x", "/s", "erp", Limits { depth: 1, ..LIMITS }).await;
    assert_eq!((rels(&hits), end["end"].as_str()), (vec!["erp".to_string(), "www/erp-link".into()], Some("folders")));
}

#[tokio::test]
async fn results_come_in_pages() {
    let v = fake(|_| Ok((0..450).map(|i| child(&format!("erp{i:03}"), Kind::File)).collect()));
    let s = Searches::default();
    let id = s.start("x", Arc::new(v), "/", "erp").unwrap();
    let first = s.results(&id, 0).await.unwrap();
    assert_eq!((first["hits"].as_array().unwrap().len(), first["end"].is_null()), (200, true), "not over before the last page");
    let (hits, _) = all(&s, &id).await;
    assert_eq!(hits.len(), 450);
}

#[tokio::test]
async fn names_a_folder_kept_back_are_not_complete() {
    let v = || Arc::new(fake(|p| if p == "/" { dirs(&["huge", "odd"]) } else { Ok(vec![]) }));
    for start in ["/", "/huge"] {
        assert_eq!(search(v(), "x", start, "erp", LIMITS).await.1["end"], "folders", "{start}");
    }
    assert_eq!(search(v(), "x", "/", "erp", LIMITS).await.1["unreadable"], 1);
    assert_eq!(search(v(), "x", "/odd", "erp", LIMITS).await.1["unreadable"], 1);
}

#[tokio::test]
async fn a_canceled_first_listing_is_read_to_its_end() {
    let mut v = fake(|_| dirs(&["a"]));
    v.delay = Duration::from_millis(100);
    let (s, v) = (Searches::default(), Arc::new(v));
    let id = s.start("x", v.clone(), "/", "none").unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    s.cancel(&id);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!((v.calls.load(Ordering::SeqCst), v.done.load(Ordering::SeqCst)), (1, 1));
}
