#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use super::*;
use crate::remote::vfs::conformance;

#[test]
fn signs_like_the_aws_example() {
    // "GET Object" from the SigV4 documentation (Signature Calculations, header auth).
    let date = "20130524T000000Z";
    let hash = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    let headers = vec![("host".to_string(), "examplebucket.s3.amazonaws.com".to_string()), ("range".to_string(), "bytes=0-9".to_string()), ("x-amz-content-sha256".to_string(), hash.to_string()), ("x-amz-date".to_string(), date.to_string())];
    let auth = authorization("AKIAIOSFODNN7EXAMPLE", "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY", "us-east-1", "GET", "/test.txt", &[], &headers, hash, date);
    assert_eq!(
        auth,
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
    );
}

#[test]
fn encodes_keys_and_paths() {
    assert_eq!(uri_encode("dir one/héllo.txt", false), "dir%20one/h%C3%A9llo.txt");
    assert_eq!(uri_encode("a/b+c=d", true), "a%2Fb%2Bc%3Dd");
    assert_eq!(split("/"), (None, String::new()));
    assert_eq!(split("/b"), (Some("b".into()), String::new()));
    assert_eq!(split("/b/a/c/"), (Some("b".into()), "a/c".into()));
    let cfg = |path_style| S3Config { endpoint: "s3.example.com".into(), https: true, path_style, region: "eu-west-1".into(), access_key: "k".into(), secret_key: "s".into() };
    let i = Inner { cfg: cfg(false), agent: ureq::agent() };
    assert_eq!(i.host_and_uri(Some("b"), "x y"), ("b.s3.example.com".into(), "/x%20y".into()));
    let i = Inner { cfg: cfg(true), agent: ureq::agent() };
    assert_eq!(i.host_and_uri(Some("b"), "x y"), ("s3.example.com".into(), "/b/x%20y".into()));
    assert_eq!(i.host_and_uri(Some("b"), ""), ("s3.example.com".into(), "/b".into()));
    assert_eq!(i.host_and_uri(None, ""), ("s3.example.com".into(), "/".into()));
    // The secret never shows in a debug print.
    assert!(!format!("{:?}", cfg(true)).contains("secret_key"));
}

#[test]
fn reads_s3_xml_and_errors() {
    let xml = r#"<?xml version="1.0"?><ListBucketResult xmlns="x"><IsTruncated>false</IsTruncated><Contents><Key>a &amp; b.txt</Key><Size>5</Size><LastModified>2024-01-02T03:04:05.000Z</LastModified></Contents><Contents><Key>c</Key><Size>0</Size></Contents><CommonPrefixes><Prefix>d/</Prefix></CommonPrefixes><Prefix/></ListBucketResult>"#;
    assert_eq!(tags(xml, "Contents").len(), 2);
    assert_eq!(tag(tags(xml, "Contents")[0], "Key").unwrap(), "a & b.txt");
    assert_eq!(tag(xml, "Prefix").unwrap(), "d/");
    assert_eq!(parse_iso("2024-01-02T03:04:05.000Z"), Some(1_704_164_645));
    assert_eq!(parse_http_date("Tue, 02 Jan 2024 03:04:05 GMT"), Some(1_704_164_645));
    assert_eq!(unescape("&#233;&#xE9;&lt;&bogus;"), "éé<&bogus;");
    let err = |code: &str| format!("<Error><Code>{code}</Code><Message>m</Message></Error>");
    assert_eq!(s3_error(404, &err("NoSuchKey"), None, "a").code(), "NOT_FOUND");
    assert_eq!(s3_error(403, &err("SignatureDoesNotMatch"), None, "a").code(), "AUTH");
    assert_eq!(s3_error(403, &err("AccessDenied"), None, "a").code(), "DENIED");
    assert!(s3_error(503, &err("SlowDown"), None, "a").retryable());
    assert!(s3_error(301, "", Some("eu-central-1"), "a").message().contains("eu-central-1"));
    assert_eq!(s3_error(409, &err("BucketAlreadyOwnedByYou"), None, "a").code(), "EXISTS");
}

// ---- A fake S3 server: path-style, in memory, enough of the API for the suite ----

/// An unfinished upload: bucket, key, its parts, a start order.
type Upload = (String, String, BTreeMap<u32, Vec<u8>>, u64);

#[derive(Default)]
pub(crate) struct Store {
    buckets: BTreeMap<String, ()>,
    pub(crate) objects: BTreeMap<(String, String), Vec<u8>>,
    pub(crate) uploads: HashMap<String, Upload>,
    next: u64,
    /// A lookalike without multi-object delete and without a list of unfinished uploads.
    basic: bool,
    /// The next answer to this method ends after so many bytes of its body, and the connection with it.
    cut: Option<(&'static str, usize)>,
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8(out).unwrap()
}

fn xml_err(code: u16, name: &str) -> (u16, Vec<(String, String)>, Vec<u8>) {
    (code, vec![], format!("<Error><Code>{name}</Code><Message>{name}</Message></Error>").into_bytes())
}

fn handle(st: &Mutex<Store>, method: &str, target: &str, headers: &HashMap<String, String>, body: &[u8]) -> (u16, Vec<(String, String)>, Vec<u8>) {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let q: HashMap<String, String> = query.split('&').filter(|s| !s.is_empty()).map(|kv| kv.split_once('=').map_or((pct_decode(kv), String::new()), |(k, v)| (pct_decode(k), pct_decode(v)))).collect();
    let path = pct_decode(path);
    let t = path.trim_start_matches('/');
    let (bucket, key) = t.split_once('/').map_or((t.to_string(), String::new()), |(b, k)| (b.to_string(), k.to_string()));
    let mut s = st.lock().unwrap();
    let ok = |b: String| (200, vec![], b.into_bytes());
    if bucket.is_empty() {
        let list: String = s.buckets.keys().map(|b| format!("<Bucket><Name>{b}</Name><CreationDate>2024-01-02T03:04:05.000Z</CreationDate></Bucket>")).collect();
        return ok(format!("<ListAllMyBucketsResult><Buckets>{list}</Buckets></ListAllMyBucketsResult>"));
    }
    if s.basic && ((method == "POST" && q.contains_key("delete")) || (method == "GET" && q.contains_key("uploads"))) {
        return xml_err(501, "NotImplemented");
    }
    if key.is_empty() {
        let exists = s.buckets.contains_key(&bucket);
        return match method {
            "HEAD" => (if exists { 200 } else { 404 }, vec![], vec![]),
            "PUT" if exists => xml_err(409, "BucketAlreadyOwnedByYou"),
            "PUT" => {
                s.buckets.insert(bucket, ());
                ok(String::new())
            }
            _ if !exists => xml_err(404, "NoSuchBucket"),
            "DELETE" if s.objects.keys().any(|(b, _)| *b == bucket) => xml_err(409, "BucketNotEmpty"),
            "DELETE" => {
                s.buckets.remove(&bucket);
                (204, vec![], vec![])
            }
            "POST" if q.contains_key("delete") => {
                let text = String::from_utf8_lossy(body).to_string();
                assert!(headers.contains_key("content-md5"), "DeleteObjects needs Content-MD5");
                for k in tags(&text, "Key") {
                    s.objects.remove(&(bucket.clone(), unescape(k)));
                }
                ok("<DeleteResult></DeleteResult>".into())
            }
            "GET" if q.contains_key("uploads") => {
                let prefix = q.get("prefix").cloned().unwrap_or_default();
                let ups: String = s.uploads.iter().filter(|(_, u)| u.0 == bucket && u.1.starts_with(&prefix)).map(|(id, u)| format!("<Upload><Key>{}</Key><UploadId>{id}</UploadId><Initiated>2024-01-02T03:04:{:02}.000Z</Initiated></Upload>", escape(&u.1), u.3 % 60)).collect();
                ok(format!("<ListMultipartUploadsResult>{ups}</ListMultipartUploadsResult>"))
            }
            "GET" => {
                let prefix = q.get("prefix").cloned().unwrap_or_default();
                let delim = q.get("delimiter").is_some_and(|d| d == "/");
                let max: usize = q.get("max-keys").and_then(|m| m.parse().ok()).unwrap_or(1000);
                let after = q.get("continuation-token").cloned().unwrap_or_default();
                let mut contents = String::new();
                let mut prefixes: Vec<String> = Vec::new();
                let mut n = 0;
                let mut last = String::new();
                let mut more = false;
                for ((b, k), v) in s.objects.iter() {
                    if *b != bucket || !k.starts_with(&prefix) || (!after.is_empty() && *k <= after) {
                        continue;
                    }
                    if n >= max {
                        more = true;
                        break;
                    }
                    let rest = &k[prefix.len()..];
                    if delim {
                        if let Some(i) = rest.find('/') {
                            let p = format!("{prefix}{}/", &rest[..i]);
                            if !prefixes.contains(&p) {
                                prefixes.push(p);
                                n += 1;
                            }
                            last = k.clone();
                            continue;
                        }
                    }
                    contents.push_str(&format!("<Contents><Key>{}</Key><Size>{}</Size><LastModified>2024-01-02T03:04:05.000Z</LastModified></Contents>", escape(k), v.len()));
                    n += 1;
                    last = k.clone();
                }
                let cps: String = prefixes.iter().map(|p| format!("<CommonPrefixes><Prefix>{}</Prefix></CommonPrefixes>", escape(p))).collect();
                let tok = if more { format!("<NextContinuationToken>{}</NextContinuationToken>", escape(&last)) } else { String::new() };
                ok(format!("<ListBucketResult><IsTruncated>{more}</IsTruncated>{tok}{contents}{cps}</ListBucketResult>"))
            }
            _ => xml_err(400, "NotImplemented"),
        };
    }
    if !s.buckets.contains_key(&bucket) {
        return xml_err(404, "NoSuchBucket");
    }
    let k = (bucket.clone(), key.clone());
    match method {
        "HEAD" => match s.objects.get(&k) {
            Some(v) => (200, vec![("Content-Length".into(), v.len().to_string()), ("Last-Modified".into(), "Tue, 02 Jan 2024 03:04:05 GMT".into())], vec![]),
            None => (404, vec![], vec![]),
        },
        "GET" if q.contains_key("uploadId") => match s.uploads.get(&q["uploadId"]) {
            Some(u) => ok(format!("<ListPartsResult><IsTruncated>false</IsTruncated>{}</ListPartsResult>", u.2.iter().map(|(n, p)| format!("<Part><PartNumber>{n}</PartNumber><ETag>\"p{n}\"</ETag><Size>{}</Size></Part>", p.len())).collect::<String>())),
            None => xml_err(404, "NoSuchUpload"),
        },
        "GET" => match s.objects.get(&k) {
            Some(v) => match headers.get("range").and_then(|r| r.strip_prefix("bytes=")) {
                Some(r) => {
                    let (a, b) = r.split_once('-').unwrap();
                    let a: usize = a.parse().unwrap();
                    let b: usize = if b.is_empty() { v.len() - 1 } else { b.parse::<usize>().unwrap().min(v.len() - 1) };
                    (206, vec![], v[a..=b].to_vec())
                }
                None => (200, vec![], v.clone()),
            },
            None => xml_err(404, "NoSuchKey"),
        },
        "PUT" if headers.contains_key("x-amz-copy-source") => {
            let src = pct_decode(&headers["x-amz-copy-source"]);
            let (sb, sk) = src.trim_start_matches('/').split_once('/').unwrap();
            match s.objects.get(&(sb.to_string(), sk.to_string())).cloned() {
                Some(v) => {
                    s.objects.insert(k, v);
                    ok("<CopyObjectResult><ETag>\"c\"</ETag></CopyObjectResult>".into())
                }
                None => xml_err(404, "NoSuchKey"),
            }
        }
        "PUT" if q.contains_key("uploadId") => {
            let n: u32 = q["partNumber"].parse().unwrap();
            match s.uploads.get_mut(&q["uploadId"]) {
                Some(u) => {
                    u.2.insert(n, body.to_vec());
                    (200, vec![("ETag".into(), format!("\"p{n}\""))], vec![])
                }
                None => xml_err(404, "NoSuchUpload"),
            }
        }
        "PUT" => {
            s.objects.insert(k, body.to_vec());
            (200, vec![("ETag".into(), "\"x\"".into())], vec![])
        }
        "POST" if q.contains_key("uploads") => {
            s.next += 1;
            let id = format!("up{}", s.next);
            let n = s.next;
            s.uploads.insert(id.clone(), (bucket, key, BTreeMap::new(), n));
            ok(format!("<InitiateMultipartUploadResult><UploadId>{id}</UploadId></InitiateMultipartUploadResult>"))
        }
        "POST" if q.contains_key("uploadId") => {
            let Some(u) = s.uploads.remove(&q["uploadId"]) else { return xml_err(404, "NoSuchUpload") };
            let text = String::from_utf8_lossy(body).to_string();
            let mut data = Vec::new();
            for p in tags(&text, "PartNumber") {
                data.extend_from_slice(&u.2[&p.parse::<u32>().unwrap()]);
            }
            s.objects.insert(k, data);
            ok("<CompleteMultipartUploadResult></CompleteMultipartUploadResult>".into())
        }
        "DELETE" if q.contains_key("uploadId") => {
            s.uploads.remove(&q["uploadId"]);
            (204, vec![], vec![])
        }
        "DELETE" => {
            s.objects.remove(&k);
            (204, vec![], vec![])
        }
        _ => xml_err(400, "NotImplemented"),
    }
}

/// Starts the fake on a free port; its address and its store.
pub(crate) async fn fake_s3() -> (String, Arc<Mutex<Store>>) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap().to_string();
    let st = Arc::new(Mutex::new(Store::default()));
    let st2 = st.clone();
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = l.accept().await else { return };
            let st = st2.clone();
            tokio::spawn(async move {
                let (r, mut w) = sock.into_split();
                let mut r = BufReader::new(r);
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let mut parts = line.split_whitespace();
                    let (method, target) = (parts.next().unwrap_or_default().to_string(), parts.next().unwrap_or_default().to_string());
                    let mut headers = HashMap::new();
                    loop {
                        let mut h = String::new();
                        r.read_line(&mut h).await.unwrap();
                        let h = h.trim_end();
                        if h.is_empty() {
                            break;
                        }
                        if let Some((k, v)) = h.split_once(':') {
                            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
                        }
                    }
                    assert!(headers.get("authorization").is_some_and(|a| a.starts_with("AWS4-HMAC-SHA256 Credential=")), "every request is signed");
                    let len: usize = headers.get("content-length").and_then(|l| l.parse().ok()).unwrap_or(0);
                    let mut body = vec![0u8; len];
                    r.read_exact(&mut body).await.unwrap();
                    let (code, extra, out) = handle(&st, &method, &target, &headers, &body);
                    let mut head = format!("HTTP/1.1 {code} X\r\n");
                    let has_len = extra.iter().any(|(k, _)| k == "Content-Length");
                    for (k, v) in &extra {
                        head.push_str(&format!("{k}: {v}\r\n"));
                    }
                    if !has_len {
                        head.push_str(&format!("Content-Length: {}\r\n", out.len()));
                    }
                    head.push_str("\r\n");
                    let cut = st.lock().unwrap().cut.take_if(|(m, _)| *m == method).map(|(_, n)| n);
                    let sent = &out[..cut.unwrap_or(out.len())];
                    if w.write_all(head.as_bytes()).await.is_err() || w.write_all(sent).await.is_err() || cut.is_some() {
                        return;
                    }
                }
            });
        }
    });
    (addr, st)
}

pub(crate) fn cfg(endpoint: &str, access: &str, secret: &str) -> S3Config {
    S3Config { endpoint: endpoint.into(), https: false, path_style: true, region: "us-east-1".into(), access_key: access.into(), secret_key: secret.into() }
}

/// A multipart write dropped in the middle leaves its parts; `partial` finds them, a Resume
/// write continues after them, and `drop_partial` cleans up another one.
async fn multipart_resume(v: &S3Vfs, root: &str) {
    let path = v.join(root, "big.bin");
    let data: Vec<u8> = (0..(PART * 2 + 1234)).map(|i| (i % 251) as u8).collect();
    {
        let mut w = v.open_write(&path, WriteMode::Overwrite).await.unwrap();
        // Two parts go up once a third starts filling; then the writer is dropped.
        w.write_all(&data[..PART * 2 + 10]).await.unwrap();
        w.write_all(&data[PART * 2 + 10..PART * 2 + 20]).await.unwrap();
        w.flush().await.unwrap();
    }
    assert!(!v.exists(&path).await.unwrap(), "nothing shows before the upload completes");
    let off = v.partial(&path).await.unwrap().expect("an unfinished upload");
    assert_eq!(off % PART as u64, 0);
    assert!(off >= PART as u64, "{off}");
    let mut w = v.open_write(&path, WriteMode::Resume(off)).await.unwrap();
    w.write_all(&data[off as usize..]).await.unwrap();
    w.shutdown().await.unwrap();
    assert_eq!(v.stat(&path).await.unwrap().size, data.len() as u64);
    assert_eq!(conformance::read(v, &path, PART as u64 - 3).await.unwrap(), data[PART - 3..]);
    assert_eq!(v.partial(&path).await.unwrap(), None);
    // Another unfinished one, dropped.
    {
        let mut w = v.open_write(&path, WriteMode::Overwrite).await.unwrap();
        w.write_all(&data[..PART + 5]).await.unwrap();
        w.write_all(b"x").await.unwrap();
    }
    assert!(v.partial(&path).await.unwrap().is_some());
    v.drop_partial(&path).await.unwrap();
    assert_eq!(v.partial(&path).await.unwrap(), None);
    assert_eq!(v.stat(&path).await.unwrap().size, data.len() as u64, "the finished object stays");
    v.remove(&path, RemoveOpts { recursive: false, permanent: true }).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn passes_the_conformance_suite_against_a_fake_s3() {
    let (addr, st) = fake_s3().await;
    let v = S3Vfs::new(cfg(&addr, "AKIDTEST", "secret"));
    v.mkdir("/files").await.unwrap();
    assert!(matches!(v.mkdir("/files").await, Err(VfsError::Exists(_))));
    v.check("/files").await.unwrap();
    v.check("/").await.unwrap();
    let names: Vec<_> = v.list("/").await.unwrap().into_iter().map(|e| (e.name, e.kind)).collect();
    assert_eq!(names, vec![("files".to_string(), Kind::Dir)]);
    v.mkdir("/files/conf").await.unwrap();
    conformance::run(&v, "/files/conf").await;
    multipart_resume(&v, "/files/conf").await;
    v.remove("/files/conf", RemoveOpts { recursive: false, permanent: true }).await.unwrap();
    assert!(st.lock().unwrap().objects.is_empty());
    assert!(st.lock().unwrap().uploads.is_empty(), "no upload left behind");
    assert!(matches!(v.list("/nope").await, Err(VfsError::NotFound(_))));
    v.remove("/files", RemoveOpts { recursive: false, permanent: true }).await.unwrap();
}

/// An answer cut off in the middle is an error, never a shorter list or a copy that worked.
#[tokio::test(flavor = "multi_thread")]
async fn a_cut_off_answer_is_an_error() {
    let (addr, st) = fake_s3().await;
    let v = S3Vfs::new(cfg(&addr, "AKIDTEST", "secret"));
    v.mkdir("/files").await.unwrap();
    for name in ["a.txt", "erp.txt"] {
        let mut w = v.open_write(&format!("/files/{name}"), WriteMode::Overwrite).await.unwrap();
        w.write_all(b"hi").await.unwrap();
        w.shutdown().await.unwrap();
    }
    let xml = String::from_utf8(handle(&st, "GET", "/files?list-type=2&prefix=&delimiter=%2F", &HashMap::new(), &[]).2).unwrap();
    let first = xml.find("</Contents>").unwrap() + "</Contents>".len();
    assert!(xml[..first].contains("a.txt") && !xml[..first].contains("erp.txt"), "{xml}");
    let cut = |method: &'static str, n: usize| st.lock().unwrap().cut = Some((method, n));

    cut("GET", first);
    assert!(matches!(v.list("/files").await, Err(VfsError::Network(_))));
    cut("GET", first);
    assert!(matches!(v.children("/files").await, Err(VfsError::Network(_))));
    cut("GET", 10);
    assert!(matches!(v.list("/").await, Err(VfsError::Network(_))));
    // A rename is a copy and a delete: the source stays when the copy's answer is not whole.
    cut("PUT", 5);
    assert!(matches!(v.rename("/files/a.txt", "/files/b.txt", false).await, Err(VfsError::Network(_))));
    assert!(st.lock().unwrap().objects.contains_key(&("files".to_string(), "a.txt".to_string())));
    assert_eq!(v.list("/files/").await.unwrap().iter().filter(|e| e.name == "a.txt" || e.name == "erp.txt").count(), 2);
}

/// Deleting a folder and a large upload still work on a storage that answers 501 to the
/// multi-object delete and to listing unfinished uploads.
#[tokio::test(flavor = "multi_thread")]
async fn works_on_a_storage_without_the_extras() {
    let (addr, st) = fake_s3().await;
    st.lock().unwrap().basic = true;
    let v = S3Vfs::new(cfg(&addr, "AKIDTEST", "secret"));
    v.mkdir("/files").await.unwrap();
    v.mkdir("/files/dir").await.unwrap();
    let data = vec![7u8; PART + 10];
    for name in ["a.txt", "big.bin"] {
        let mut w = v.open_write(&format!("/files/dir/{name}"), WriteMode::Overwrite).await.unwrap();
        w.write_all(if name == "a.txt" { b"hi" } else { &data }).await.unwrap();
        w.shutdown().await.unwrap();
    }
    assert_eq!(v.stat("/files/dir/big.bin").await.unwrap().size, data.len() as u64);
    v.remove("/files/dir", RemoveOpts { recursive: true, permanent: true }).await.unwrap();
    assert!(st.lock().unwrap().objects.is_empty());
}

/// The real thing when a MinIO or SILO binary is around (`ENVKIT_TEST_MINIO`, or EnvKit's own
/// install under %LOCALAPPDATA% / ~/Library): signatures, errors and multipart as S3 does them.
fn minio_binary() -> Option<std::path::PathBuf> {
    if let Ok(p) = std::env::var("ENVKIT_TEST_MINIO") {
        return Some(p.into()).filter(|p: &std::path::PathBuf| p.is_file());
    }
    let exe = if cfg!(windows) { ".exe" } else { "" };
    let bases = [std::env::var("LOCALAPPDATA").ok().map(|d| std::path::PathBuf::from(d).join("envkit")), std::env::var("HOME").ok().map(|h| std::path::PathBuf::from(h).join("Library/Application Support/envkit"))];
    for base in bases.into_iter().flatten() {
        for id in ["silo", "minio"] {
            let Ok(dirs) = std::fs::read_dir(base.join("services").join(id)) else { continue };
            for d in dirs.flatten() {
                let p = d.path().join(format!("{id}{exe}"));
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}

#[tokio::test(flavor = "multi_thread")]
async fn passes_the_conformance_suite_against_minio_when_installed() {
    let Some(bin) = minio_binary() else {
        crate::test_tools::skip("no MinIO or SILO (set ENVKIT_TEST_MINIO)");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let console = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut child = crate::base::process::std_command(&bin)
        .args(["server", &dir.path().join("data").to_string_lossy(), "--address", &format!("127.0.0.1:{port}"), "--console-address", &format!("127.0.0.1:{console}"), "--quiet"])
        .env("MINIO_ROOT_USER", "envkittest")
        .env("MINIO_ROOT_PASSWORD", "envkittest-secret")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let v = S3Vfs::new(cfg(&format!("127.0.0.1:{port}"), "envkittest", "envkittest-secret"));
    let mut up = false;
    for _ in 0..100 {
        if v.check("/").await.is_ok() {
            up = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    let result = async move {
        assert!(up, "MinIO answered");
        let bad = S3Vfs::new(cfg(&format!("127.0.0.1:{port}"), "envkittest", "wrong-secret"));
        assert!(matches!(bad.check("/").await, Err(VfsError::Auth(_))), "a wrong secret is Auth");
        v.mkdir("/envkit-test").await.unwrap();
        v.mkdir("/envkit-test/conf").await.unwrap();
        conformance::run(&v, "/envkit-test/conf").await;
        multipart_resume(&v, "/envkit-test/conf").await;
        v.remove("/envkit-test", RemoveOpts { recursive: true, permanent: true }).await.unwrap();
    };
    let r = tokio::spawn(result).await;
    let _ = child.kill();
    let _ = child.wait();
    if let Err(e) = r {
        std::panic::resume_unwind(e.into_panic());
    }
}
