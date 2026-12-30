//! S3-compatible storage for Files (AWS, Cloudflare R2, DigitalOcean Spaces, Backblaze B2,
//! Wasabi, MinIO / SILO): a small SigV4 client on ureq (already in the daemon for downloads),
//! run on the blocking pool so no request holds a runtime thread.
//!
//! Paths are `/<bucket>/<key>`; `/` lists the buckets. A folder is a key prefix; an empty one
//! is kept by a zero-byte `<prefix>/` marker. Writes appear only when complete (`atomic_put`):
//! a file smaller than [`PART`] goes up in one PUT, a bigger one as a multipart upload whose
//! finished parts a later write picks up again (a paused or dropped transfer resumes from them).
use std::any::Any;
use std::fmt;
use std::future::Future;
use std::io::Read;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use super::{Caps, Child, Children, Entry, Kind, Reader, RemoveOpts, Vfs, VfsError, WriteMode, Writer};
use crate::remote::ssh::rpath;

/// A multipart upload's part size (S3's minimum is 5 MiB; 10,000 parts make 80 GiB per file).
pub const PART: usize = 8 << 20;
/// A listing stops after this many entries (S3 pages 1,000 at a time).
const LIST_CAP: usize = 100_000;
/// `open_write(Resume)` of an object without an unfinished upload re-sends its first bytes;
/// past this it refuses instead.
const RESUME_COPY_CAP: u64 = 64 << 20;

#[derive(Clone)]
pub struct S3Config {
    /// `host` or `host:port`, without the scheme.
    pub endpoint: String,
    pub https: bool,
    /// `endpoint/bucket/key` instead of `bucket.endpoint/key`.
    pub path_style: bool,
    pub region: String,
    pub access_key: String,
    pub secret_key: String,
}

impl fmt::Debug for S3Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("S3Config")
            .field("endpoint", &self.endpoint)
            .field("https", &self.https)
            .field("path_style", &self.path_style)
            .field("region", &self.region)
            .field("access_key", &self.access_key)
            .finish_non_exhaustive()
    }
}

// ---- SigV4 ----

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

fn hmac(key: &[u8], data: &str) -> Vec<u8> {
    ring::hmac::sign(&ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key), data.as_bytes()).as_ref().to_vec()
}

/// RFC 3986 percent-encoding as SigV4 wants it (`/` kept when `slash` is false).
pub fn uri_encode(s: &str, encode_slash: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) || (b == b'/' && !encode_slash) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The `Authorization` header for a request. `headers` are lowercase names with trimmed
/// values and must hold `host`, `x-amz-date` and `x-amz-content-sha256`; `query` is unencoded.
#[allow(clippy::too_many_arguments)]
pub fn authorization(access: &str, secret: &str, region: &str, method: &str, uri: &str, query: &[(String, String)], headers: &[(String, String)], payload_hash: &str, amz_date: &str) -> String {
    let mut q: Vec<(String, String)> = query.iter().map(|(k, v)| (uri_encode(k, true), uri_encode(v, true))).collect();
    q.sort();
    let cq = q.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&");
    let mut h: Vec<(String, String)> = headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_string())).collect();
    h.sort();
    let ch: String = h.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let signed = h.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(";");
    let canonical = format!("{method}\n{uri}\n{cq}\n{ch}\n{signed}\n{payload_hash}");
    let date = amz_date.get(..8).unwrap_or_default();
    let scope = format!("{date}/{region}/s3/aws4_request");
    let to_sign = format!("AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}", sha256_hex(canonical.as_bytes()));
    let k = hmac(&hmac(&hmac(&hmac(format!("AWS4{secret}").as_bytes(), date), region), "s3"), "aws4_request");
    format!("AWS4-HMAC-SHA256 Credential={access}/{scope}, SignedHeaders={signed}, Signature={}", hex(&hmac(&k, &to_sign)))
}

fn amz_now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default();
    let d = super::ftp::format_mdtm(secs);
    format!("{}T{}Z", &d[..8], &d[8..14])
}

/// `2024-01-02T03:04:05.000Z` → seconds since the epoch.
fn parse_iso(v: &str) -> Option<u64> {
    let digits: String = v.get(..19)?.chars().filter(char::is_ascii_digit).collect();
    super::ftp::parse_mdtm(&digits)
}

// ---- A little XML: S3's answers are flat, so a tag finder is all it takes ----

/// The inner text of every `<name>…</name>` in `xml` (not nested in one another).
fn tags<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
    let open = format!("<{name}");
    let close = format!("</{name}>");
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find(&open) {
        let after = &rest[i + open.len()..];
        let Some(gt) = after.find('>') else { break };
        let head = &after[..gt];
        if !(head.is_empty() || head.starts_with(' ') || head == "/") {
            rest = after;
            continue;
        }
        if head.ends_with('/') {
            out.push("");
            rest = &after[gt + 1..];
            continue;
        }
        let body = &after[gt + 1..];
        let Some(end) = body.find(&close) else { break };
        out.push(&body[..end]);
        rest = &body[end + close.len()..];
    }
    out
}

fn tag(xml: &str, name: &str) -> Option<String> {
    tags(xml, name).first().map(|s| unescape(s))
}

fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let Some(semi) = tail.find(';').filter(|&n| n <= 10) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let ent = &tail[1..semi];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => ent
                .strip_prefix("#x")
                .or_else(|| ent.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &tail[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

// ---- Errors ----

/// A refused request in words: S3's error code decides the kind.
fn s3_error(status: u16, body: &str, region_hint: Option<&str>, what: &str) -> VfsError {
    let code = tag(body, "Code").unwrap_or_default();
    let msg = tag(body, "Message").filter(|m| !m.is_empty());
    let said = msg.clone().unwrap_or_else(|| if code.is_empty() { format!("HTTP {status}") } else { code.clone() });
    match code.as_str() {
        "NoSuchKey" | "NoSuchBucket" | "NoSuchUpload" => return VfsError::NotFound(format!("{what}: no such file or folder.")),
        "InvalidAccessKeyId" | "SignatureDoesNotMatch" | "InvalidToken" | "ExpiredToken" | "InvalidSecurity" => {
            return VfsError::Auth(format!("The storage refused the access key or secret: {said}"));
        }
        "AuthorizationHeaderMalformed" | "PermanentRedirect" | "IllegalLocationConstraintException" => {
            let r = region_hint.map(|r| format!(" It is in {r}: set that region on the connection.")).unwrap_or_else(|| " Check the connection's region.".into());
            return VfsError::Other(format!("{what}: the storage answered for another region.{r}"));
        }
        "AccessDenied" | "AllAccessDisabled" | "AccountProblem" => return VfsError::Denied(format!("{what}: access denied ({said}).")),
        "BucketAlreadyOwnedByYou" | "BucketAlreadyExists" => return VfsError::Exists(format!("{what}: that bucket already exists.")),
        "BucketNotEmpty" => return VfsError::Other(format!("{what}: the bucket isn't empty.")),
        "NotImplemented" | "MethodNotAllowed" => return VfsError::Unsupported(format!("{what}: this storage doesn't support that ({said}).")),
        "SlowDown" | "InternalError" | "ServiceUnavailable" | "RequestTimeout" | "RequestTimeTooSkewed" => {
            return VfsError::Network(format!("{what}: the storage is busy ({said}); trying again."));
        }
        _ => {}
    }
    match status {
        404 => VfsError::NotFound(format!("{what}: no such file or folder.")),
        301 | 307 => VfsError::Other(format!("{what}: the storage answered for another region.{}", region_hint.map(|r| format!(" It is in {r}: set that region on the connection.")).unwrap_or_default())),
        401 => VfsError::Auth(format!("The storage refused the access key or secret: {said}")),
        403 => VfsError::Denied(format!("{what}: access denied ({said}).")),
        405 | 501 => VfsError::Unsupported(format!("{what}: this storage doesn't support that ({said}).")),
        500..=599 => VfsError::Network(format!("{what}: the storage answered {status} ({said}).")),
        _ => VfsError::Other(format!("{what}: {said}")),
    }
}

fn transport(e: &ureq::Transport, cfg: &S3Config) -> VfsError {
    let m = e.to_string();
    let lower = m.to_ascii_lowercase();
    if lower.contains("certificate") || lower.contains("invalidcert") || lower.contains("unknownissuer") {
        return VfsError::Other(format!("{}: its HTTPS certificate can't be trusted ({m}).", cfg.endpoint));
    }
    VfsError::Network(format!("Couldn't reach {}: {m}.", cfg.endpoint))
}

// ---- The client ----

struct Inner {
    cfg: S3Config,
    agent: ureq::Agent,
}

/// One answer: its status, the headers asked for and the response (its body still to read).
struct Answer {
    resp: ureq::Response,
}

impl Answer {
    fn header(&self, name: &str) -> Option<String> {
        self.resp.header(name).map(str::to_string)
    }
    /// The whole body. One that is cut off, or longer than any S3 answer, is an error: half a
    /// listing reads like a complete one. `what` names the thing asked for in the message.
    fn text(self, what: &str) -> Result<String, VfsError> {
        const MAX: u64 = 16 << 20;
        let mut s = String::new();
        self.resp.into_reader().take(MAX + 1).read_to_string(&mut s).map_err(|e| VfsError::stream(&e, what))?;
        if s.len() as u64 > MAX {
            return Err(VfsError::Other(format!("{what}: the storage's answer is too long.")));
        }
        Ok(s)
    }
}

#[derive(Default)]
struct Listing {
    /// (key, size, mtime)
    files: Vec<(String, u64, Option<u64>)>,
    prefixes: Vec<String>,
    truncated: bool,
}

impl Inner {
    fn host_and_uri(&self, bucket: Option<&str>, key: &str) -> (String, String) {
        let ek = uri_encode(key, false);
        match bucket {
            Some(b) if !self.cfg.path_style => (format!("{b}.{}", self.cfg.endpoint), format!("/{ek}")),
            Some(b) => (self.cfg.endpoint.clone(), if key.is_empty() { format!("/{}", uri_encode(b, true)) } else { format!("/{}/{ek}", uri_encode(b, true)) }),
            None => (self.cfg.endpoint.clone(), "/".into()),
        }
    }

    /// A signed request; any answer but 2xx is an error.
    #[allow(clippy::too_many_arguments)]
    fn call(&self, method: &str, bucket: Option<&str>, key: &str, query: &[(&str, &str)], extra: &[(&str, String)], body: &[u8], what: &str) -> Result<Answer, VfsError> {
        let (host, uri) = self.host_and_uri(bucket, key);
        let query: Vec<(String, String)> = query.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect();
        let hash = sha256_hex(body);
        let date = amz_now();
        let mut headers: Vec<(String, String)> = vec![("host".into(), host.clone()), ("x-amz-content-sha256".into(), hash.clone()), ("x-amz-date".into(), date.clone())];
        headers.extend(extra.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.clone())));
        let auth = authorization(&self.cfg.access_key, &self.cfg.secret_key, &self.cfg.region, method, &uri, &query, &headers, &hash, &date);
        let qs = query.iter().map(|(k, v)| format!("{}={}", uri_encode(k, true), uri_encode(v, true))).collect::<Vec<_>>().join("&");
        let scheme = if self.cfg.https { "https" } else { "http" };
        let url = if qs.is_empty() { format!("{scheme}://{host}{uri}") } else { format!("{scheme}://{host}{uri}?{qs}") };
        let mut req = self.agent.request(method, &url);
        for (k, v) in &headers {
            if k != "host" {
                req = req.set(k, v);
            }
        }
        req = req.set("Authorization", &auth);
        let res = if body.is_empty() && method != "PUT" && method != "POST" { req.call() } else { req.send_bytes(body) };
        match res {
            Ok(resp) => Ok(Answer { resp }),
            Err(ureq::Error::Status(code, resp)) => {
                let region = resp.header("x-amz-bucket-region").map(str::to_string);
                let a = Answer { resp };
                // Without its text the status code still says what went wrong.
                let text = if method == "HEAD" { String::new() } else { a.text(what).unwrap_or_default() };
                Err(s3_error(code, &text, region.as_deref(), what))
            }
            Err(ureq::Error::Transport(t)) => Err(transport(&t, &self.cfg)),
        }
    }

    fn list_buckets(&self) -> Result<Vec<(String, Option<u64>)>, VfsError> {
        let xml = self.call("GET", None, "", &[], &[], &[], "/")?.text("/")?;
        Ok(tags(&xml, "Bucket").into_iter().filter_map(|b| Some((tag(b, "Name")?, tag(b, "CreationDate").and_then(|d| parse_iso(&d))))).collect())
    }

    /// Keys under `prefix`: one level (`delimiter`) or all of them; at most `max` (0: no limit).
    fn list(&self, bucket: &str, prefix: &str, delimiter: bool, max: usize) -> Result<Listing, VfsError> {
        let mut out = Listing::default();
        let mut token: Option<String> = None;
        let page = if max > 0 && max < 1000 { max.to_string() } else { "1000".to_string() };
        loop {
            let mut q: Vec<(&str, &str)> = vec![("list-type", "2"), ("prefix", prefix), ("max-keys", &page)];
            if delimiter {
                q.push(("delimiter", "/"));
            }
            if let Some(t) = token.as_deref() {
                q.push(("continuation-token", t));
            }
            let xml = self.call("GET", Some(bucket), "", &q, &[], &[], bucket)?.text(bucket)?;
            for c in tags(&xml, "Contents") {
                let Some(key) = tag(c, "Key") else { continue };
                let size = tag(c, "Size").and_then(|s| s.parse().ok()).unwrap_or(0);
                out.files.push((key, size, tag(c, "LastModified").and_then(|d| parse_iso(&d))));
            }
            for p in tags(&xml, "CommonPrefixes") {
                if let Some(p) = tag(p, "Prefix") {
                    out.prefixes.push(p);
                }
            }
            let more = tag(&xml, "IsTruncated").is_some_and(|t| t == "true");
            token = tag(&xml, "NextContinuationToken").filter(|t| !t.is_empty());
            let n = out.files.len() + out.prefixes.len();
            if !more || token.is_none() {
                break;
            }
            if (max > 0 && n >= max) || n >= LIST_CAP {
                out.truncated = true;
                break;
            }
        }
        Ok(out)
    }

    /// (size, mtime) of an object; None when there is none.
    fn head(&self, bucket: &str, key: &str) -> Result<Option<(u64, Option<u64>)>, VfsError> {
        match self.call("HEAD", Some(bucket), key, &[], &[], &[], key) {
            Ok(a) => {
                let size = a.header("content-length").and_then(|s| s.parse().ok()).unwrap_or(0);
                let mtime = a.header("last-modified").and_then(|d| parse_http_date(&d));
                Ok(Some((size, mtime)))
            }
            Err(VfsError::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn bucket_exists(&self, bucket: &str) -> Result<bool, VfsError> {
        match self.call("HEAD", Some(bucket), "", &[], &[], &[], bucket) {
            Ok(_) => Ok(true),
            Err(VfsError::NotFound(_)) => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn put(&self, bucket: &str, key: &str, body: &[u8]) -> Result<(), VfsError> {
        self.call("PUT", Some(bucket), key, &[], &[], body, key).map(|_| ())
    }

    fn delete(&self, bucket: &str, key: &str) -> Result<(), VfsError> {
        self.call("DELETE", Some(bucket), key, &[], &[], &[], key).map(|_| ())
    }

    /// Deletes `keys` 1,000 at a time; how many went. One by one on a storage that has no
    /// multi-object delete (some S3 lookalikes answer 405 or 501 to it).
    fn delete_many(&self, bucket: &str, keys: &[String]) -> Result<u64, VfsError> {
        let mut n = 0;
        for chunk in keys.chunks(1000) {
            let mut body = String::from("<Delete><Quiet>true</Quiet>");
            for k in chunk {
                body.push_str(&format!("<Object><Key>{}</Key></Object>", escape(k)));
            }
            body.push_str("</Delete>");
            use base64::Engine as _;
            let md5 = base64::engine::general_purpose::STANDARD.encode(<md5::Md5 as md5::Digest>::digest(body.as_bytes()));
            let xml = match self.call("POST", Some(bucket), "", &[("delete", "")], &[("content-md5", md5)], body.as_bytes(), bucket) {
                Ok(a) => a.text(bucket)?,
                Err(VfsError::Unsupported(_)) => {
                    for k in chunk {
                        self.delete(bucket, k)?;
                        n += 1;
                    }
                    continue;
                }
                Err(e) => return Err(e),
            };
            if let Some(e) = tags(&xml, "Error").first() {
                let key = tag(e, "Key").unwrap_or_default();
                return Err(s3_error(400, e, None, &key));
            }
            n += chunk.len() as u64;
        }
        Ok(n)
    }

    fn copy(&self, bucket: &str, from: &str, to_bucket: &str, to: &str) -> Result<(), VfsError> {
        let src = format!("/{}/{}", uri_encode(bucket, true), uri_encode(from, false));
        let xml = self.call("PUT", Some(to_bucket), to, &[], &[("x-amz-copy-source", src)], &[], from)?.text(from)?;
        if xml.contains("<Error>") {
            return Err(s3_error(200, &xml, None, from));
        }
        Ok(())
    }

    fn create_upload(&self, bucket: &str, key: &str) -> Result<String, VfsError> {
        for (id, _) in self.uploads(bucket, key)? {
            let _ = self.abort(bucket, key, &id);
        }
        let xml = self.call("POST", Some(bucket), key, &[("uploads", "")], &[], &[], key)?.text(key)?;
        tag(&xml, "UploadId").filter(|i| !i.is_empty()).ok_or_else(|| VfsError::Other(format!("{key}: the storage didn't start the upload.")))
    }

    fn upload_part(&self, bucket: &str, key: &str, id: &str, n: u32, body: &[u8]) -> Result<String, VfsError> {
        let num = n.to_string();
        let a = self.call("PUT", Some(bucket), key, &[("partNumber", &num), ("uploadId", id)], &[], body, key)?;
        a.header("etag").ok_or_else(|| VfsError::Other(format!("{key}: the storage gave no ETag for a part.")))
    }

    fn complete(&self, bucket: &str, key: &str, id: &str, parts: &[(u32, String)]) -> Result<(), VfsError> {
        let mut body = String::from("<CompleteMultipartUpload>");
        for (n, etag) in parts {
            body.push_str(&format!("<Part><PartNumber>{n}</PartNumber><ETag>{}</ETag></Part>", escape(etag)));
        }
        body.push_str("</CompleteMultipartUpload>");
        let xml = self.call("POST", Some(bucket), key, &[("uploadId", id)], &[], body.as_bytes(), key)?.text(key)?;
        if xml.contains("<Error>") {
            return Err(s3_error(200, &xml, None, key));
        }
        Ok(())
    }

    fn abort(&self, bucket: &str, key: &str, id: &str) -> Result<(), VfsError> {
        match self.call("DELETE", Some(bucket), key, &[("uploadId", id)], &[], &[], key) {
            Ok(_) | Err(VfsError::NotFound(_)) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Unfinished uploads of exactly `key`, newest first: (upload id, started).
    fn uploads(&self, bucket: &str, key: &str) -> Result<Vec<(String, Option<u64>)>, VfsError> {
        let xml = match self.call("GET", Some(bucket), "", &[("uploads", ""), ("prefix", key)], &[], &[], key) {
            Ok(a) => a.text(key)?,
            // Some S3 lookalikes don't list uploads: nothing to resume then.
            Err(VfsError::Unsupported(_)) => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut out: Vec<(String, Option<u64>)> =
            tags(&xml, "Upload").into_iter().filter(|u| tag(u, "Key").as_deref() == Some(key)).filter_map(|u| Some((tag(u, "UploadId")?, tag(u, "Initiated").and_then(|d| parse_iso(&d))))).collect();
        out.sort_by_key(|u| std::cmp::Reverse(u.1));
        Ok(out)
    }

    /// An upload's finished parts in order: (number, size, ETag).
    fn parts(&self, bucket: &str, key: &str, id: &str) -> Result<Vec<(u32, u64, String)>, VfsError> {
        let mut out = Vec::new();
        let mut marker = String::new();
        loop {
            let mut q: Vec<(&str, &str)> = vec![("uploadId", id)];
            if !marker.is_empty() {
                q.push(("part-number-marker", &marker));
            }
            let xml = self.call("GET", Some(bucket), key, &q, &[], &[], key)?.text(key)?;
            for p in tags(&xml, "Part") {
                let (Some(n), Some(etag)) = (tag(p, "PartNumber").and_then(|n| n.parse().ok()), tag(p, "ETag")) else { continue };
                out.push((n, tag(p, "Size").and_then(|s| s.parse().ok()).unwrap_or(0), etag));
            }
            let more = tag(&xml, "IsTruncated").is_some_and(|t| t == "true");
            marker = tag(&xml, "NextPartNumberMarker").unwrap_or_default();
            if !more || marker.is_empty() {
                break;
            }
        }
        out.sort_by_key(|p| p.0);
        Ok(out)
    }

    fn create_bucket(&self, bucket: &str) -> Result<(), VfsError> {
        let r = self.cfg.region.as_str();
        let body = if r.is_empty() || r == "us-east-1" || r == "auto" {
            String::new()
        } else {
            format!("<CreateBucketConfiguration><LocationConstraint>{}</LocationConstraint></CreateBucketConfiguration>", escape(r))
        };
        self.call("PUT", Some(bucket), "", &[], &[], body.as_bytes(), bucket).map(|_| ())
    }

    fn delete_bucket(&self, bucket: &str) -> Result<(), VfsError> {
        self.call("DELETE", Some(bucket), "", &[], &[], &[], bucket).map(|_| ())
    }
}

/// `Tue, 02 Jan 2024 03:04:05 GMT` → seconds since the epoch.
fn parse_http_date(v: &str) -> Option<u64> {
    let p: Vec<&str> = v.split_whitespace().collect();
    if p.len() < 5 {
        return None;
    }
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let m = MONTHS.iter().position(|x| x.eq_ignore_ascii_case(p[2]))? + 1;
    let day: u32 = p[1].parse().ok()?;
    let year: u32 = p[3].parse().ok()?;
    let t: String = p[4].chars().filter(char::is_ascii_digit).collect();
    super::ftp::parse_mdtm(&format!("{year:04}{m:02}{day:02}{t}"))
}

type BlockingJob = Box<dyn FnOnce(&Inner) -> Result<Box<dyn Any + Send>, VfsError> + Send>;

/// A cloneable handle; every request runs on the blocking pool.
#[derive(Clone)]
pub struct Client(Arc<Inner>);

impl Client {
    pub fn new(cfg: S3Config) -> Self {
        let scheme = if cfg.https { "https" } else { "http" };
        let agent = crate::base::http_client::builder(&format!("{scheme}://{}/", cfg.endpoint)).timeout_connect(Duration::from_secs(15)).timeout_read(Duration::from_secs(120)).timeout_write(Duration::from_secs(120)).redirects(0).build();
        Self(Arc::new(Inner { cfg, agent }))
    }

    async fn run<T: Send + 'static>(&self, f: impl FnOnce(&Inner) -> Result<T, VfsError> + Send + 'static) -> Result<T, VfsError> {
        let out = self.run_boxed(Box::new(move |i| f(i).map(|t| Box::new(t) as Box<dyn Any + Send>))).await?;
        out.downcast::<T>().map(|t| *t).map_err(|_| VfsError::Other("The storage request stopped.".into()))
    }

    /// One blocking-pool task type for every request (a generic one per call site costs binary size).
    async fn run_boxed(&self, f: BlockingJob) -> Result<Box<dyn Any + Send>, VfsError> {
        let i = self.0.clone();
        tokio::task::spawn_blocking(move || f(&i)).await.map_err(|_| VfsError::Other("The storage request stopped.".into()))?
    }
}

/// `/bucket/a/b` → (Some("bucket"), "a/b"); `/` → (None, "").
fn split(path: &str) -> (Option<String>, String) {
    let t = path.trim_matches('/');
    if t.is_empty() {
        return (None, String::new());
    }
    match t.split_once('/') {
        Some((b, k)) => (Some(b.to_string()), k.trim_end_matches('/').to_string()),
        None => (Some(t.to_string()), String::new()),
    }
}

fn dir_entry(path: String, name: String, mtime: Option<u64>) -> Entry {
    Entry { name, path, kind: Kind::Dir, size: 0, mtime, perm: None, uid: None, gid: None, owner: None, group: None, target: None }
}

fn file_entry(path: String, name: String, size: u64, mtime: Option<u64>) -> Entry {
    Entry { name, path, kind: Kind::File, size, mtime, perm: None, uid: None, gid: None, owner: None, group: None, target: None }
}

pub struct S3Vfs {
    c: Client,
}

impl S3Vfs {
    pub fn new(cfg: S3Config) -> Self {
        Self { c: Client::new(cfg) }
    }

    /// A sign-in check: the bucket in `home` (or the bucket list when there is none) answers.
    pub async fn check(&self, home: &str) -> Result<(), VfsError> {
        let (bucket, _) = split(home);
        self.c
            .run(move |i| match bucket {
                Some(b) => i.list(&b, "", true, 1).map(|_| ()),
                None => i.list_buckets().map(|_| ()),
            })
            .await
    }

    fn need_bucket(path: &str) -> Result<(String, String), VfsError> {
        match split(path) {
            (Some(b), k) => Ok((b, k)),
            (None, _) => Err(VfsError::Denied("Pick a bucket first.".into())),
        }
    }
}

impl S3Vfs {
    /// A folder's entries, and whether there are more than `LIST_CAP`.
    async fn entries(&self, path: &str) -> Result<(Vec<Entry>, bool), VfsError> {
        let (bucket, key) = split(path);
        let Some(bucket) = bucket else {
            let b = self.c.run(|i| i.list_buckets()).await?;
            return Ok((b.into_iter().map(|(n, t)| dir_entry(format!("/{n}"), n, t)).collect(), false));
        };
        let base = path.trim_end_matches('/').to_string();
        let base = if base.is_empty() { "/".to_string() } else { base };
        let prefix = if key.is_empty() { String::new() } else { format!("{key}/") };
        let (b2, p2) = (bucket.clone(), prefix.clone());
        let l = self.c.run(move |i| i.list(&b2, &p2, true, 0)).await?;
        let mut marker = false;
        let mut out = Vec::new();
        for p in &l.prefixes {
            let name = p.strip_prefix(&prefix).unwrap_or(p).trim_end_matches('/').to_string();
            if !name.is_empty() {
                out.push(dir_entry(rpath::join(&base, &name), name, None));
            }
        }
        for (k, size, mtime) in &l.files {
            if *k == prefix {
                marker = true;
                continue;
            }
            let name = k.strip_prefix(&prefix).unwrap_or(k).to_string();
            if name.is_empty() || name.contains('/') {
                continue;
            }
            out.push(file_entry(rpath::join(&base, &name), name, *size, *mtime));
        }
        if out.is_empty() && !marker {
            let (b3, k3) = (bucket.clone(), key.clone());
            let file = !key.is_empty() && self.c.run(move |i| i.head(&b3, &k3)).await?.is_some();
            if file {
                return Err(VfsError::Other(format!("{} is a file.", rpath::base_name(path))));
            }
            if !key.is_empty() || !self.c.run(move |i| i.bucket_exists(&bucket)).await? {
                return Err(VfsError::NotFound(format!("{}: no such file or folder.", rpath::base_name(path))));
            }
        }
        Ok((out, l.truncated))
    }
}

#[async_trait]
impl Vfs for S3Vfs {
    fn caps(&self) -> Caps {
        Caps { resume_up: true, resume_down: true, server_copy: true, atomic_put: true, ..Caps::default() }
    }

    async fn list(&self, path: &str) -> Result<Vec<Entry>, VfsError> {
        Ok(self.entries(path).await?.0)
    }

    async fn children(&self, path: &str) -> Result<Children, VfsError> {
        let (entries, cut) = self.entries(path).await?;
        Ok(Children { names: entries.into_iter().map(|e| Child { name: e.name, kind: e.kind, id: None }).collect(), unknown: 0, cut })
    }

    async fn stat(&self, path: &str) -> Result<Entry, VfsError> {
        let (bucket, key) = split(path);
        let name = rpath::base_name(path);
        let Some(bucket) = bucket else { return Ok(dir_entry("/".into(), String::new(), None)) };
        let p = path.trim_end_matches('/').to_string();
        if key.is_empty() {
            return if self.c.run(move |i| i.bucket_exists(&bucket)).await? { Ok(dir_entry(p, name, None)) } else { Err(VfsError::NotFound(format!("{name}: no such bucket."))) };
        }
        self.c
            .run(move |i| {
                if let Some((size, mtime)) = i.head(&bucket, &key)? {
                    return Ok(file_entry(p, name, size, mtime));
                }
                let l = i.list(&bucket, &format!("{key}/"), false, 1)?;
                if l.files.is_empty() && l.prefixes.is_empty() {
                    return Err(VfsError::NotFound(format!("{name}: no such file or folder.")));
                }
                Ok(dir_entry(p, name, None))
            })
            .await
    }

    async fn mkdir(&self, path: &str) -> Result<(), VfsError> {
        let (bucket, key) = split(path);
        let Some(bucket) = bucket else { return Err(VfsError::Exists("/ already exists.".into())) };
        if key.is_empty() {
            return self.c.run(move |i| i.create_bucket(&bucket)).await;
        }
        if self.exists(path).await? {
            return Err(VfsError::Exists(format!("{}: something with that name already exists.", rpath::base_name(path))));
        }
        let parent = rpath::parent(path).unwrap_or_else(|| "/".into());
        if !self.stat(&parent).await?.is_dir() {
            return Err(VfsError::Other(format!("{} is a file.", rpath::base_name(&parent))));
        }
        self.c.run(move |i| i.put(&bucket, &format!("{key}/"), &[])).await
    }

    async fn rename(&self, from: &str, to: &str, overwrite: bool) -> Result<(), VfsError> {
        let (fb, fk) = Self::need_bucket(from)?;
        let (tb, tk) = Self::need_bucket(to)?;
        if fk.is_empty() || tk.is_empty() {
            return Err(VfsError::Unsupported("A bucket can't be renamed.".into()));
        }
        let st = self.stat(from).await?;
        let taken = self.stat(to).await.ok();
        if let Some(t) = &taken {
            if !overwrite || t.is_dir() || st.is_dir() {
                return Err(VfsError::Exists(format!("{}: something with that name already exists.", rpath::base_name(to))));
            }
        }
        if !st.is_dir() {
            return self
                .c
                .run(move |i| {
                    i.copy(&fb, &fk, &tb, &tk)?;
                    i.delete(&fb, &fk)
                })
                .await;
        }
        // A folder: every key under it, copied then deleted.
        self.c
            .run(move |i| {
                let src = format!("{fk}/");
                let l = i.list(&fb, &src, false, 0)?;
                if l.truncated {
                    return Err(VfsError::Other("That folder is too big to rename here.".into()));
                }
                let mut keys = Vec::new();
                for (k, _, _) in &l.files {
                    let rest = k.strip_prefix(&src).unwrap_or(k);
                    i.copy(&fb, k, &tb, &format!("{tk}/{rest}"))?;
                    keys.push(k.clone());
                }
                i.delete_many(&fb, &keys).map(|_| ())
            })
            .await
    }

    async fn remove(&self, path: &str, opts: RemoveOpts) -> Result<u64, VfsError> {
        let (bucket, key) = split(path);
        let Some(bucket) = bucket else { return Err(VfsError::Denied("The bucket list can't be deleted.".into())) };
        let name = rpath::base_name(path);
        self.c
            .run(move |i| {
                if key.is_empty() {
                    if !i.bucket_exists(&bucket)? {
                        return Err(VfsError::NotFound(format!("{name}: no such bucket.")));
                    }
                    let mut n = 0;
                    if opts.recursive {
                        let l = i.list(&bucket, "", false, 0)?;
                        n = i.delete_many(&bucket, &l.files.into_iter().map(|f| f.0).collect::<Vec<_>>())?;
                    }
                    i.delete_bucket(&bucket)?;
                    return Ok(n + 1);
                }
                if i.head(&bucket, &key)?.is_some() {
                    i.delete(&bucket, &key)?;
                    return Ok(1);
                }
                let prefix = format!("{key}/");
                let l = i.list(&bucket, &prefix, false, if opts.recursive { 0 } else { 2 })?;
                let keys: Vec<String> = l.files.into_iter().map(|f| f.0).collect();
                if keys.is_empty() {
                    return Err(VfsError::NotFound(format!("{name}: no such file or folder.")));
                }
                if !opts.recursive && keys.iter().any(|k| *k != prefix) {
                    return Err(VfsError::Other(format!("{name} isn't empty.")));
                }
                i.delete_many(&bucket, &keys)
            })
            .await
    }

    async fn open_read(&self, path: &str, offset: u64) -> Result<Reader, VfsError> {
        let st = self.stat(path).await?;
        if st.is_dir() {
            return Err(VfsError::Other(format!("{} is a folder.", st.name)));
        }
        if offset >= st.size {
            return Ok(Box::new(tokio::io::empty()));
        }
        let (bucket, key) = Self::need_bucket(path)?;
        let resp = self
            .c
            .run(move |i| {
                let range = [("range", format!("bytes={offset}-"))];
                i.call("GET", Some(&bucket), &key, &[], if offset > 0 { &range } else { &[] }, &[], &key)
            })
            .await?;
        let (tx, rx) = tokio::sync::mpsc::channel::<std::io::Result<Vec<u8>>>(4);
        tokio::task::spawn_blocking(move || {
            let mut r = resp.resp.into_reader();
            loop {
                let mut buf = vec![0u8; 256 << 10];
                match r.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.truncate(n);
                        if tx.blocking_send(Ok(buf)).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = tx.blocking_send(Err(e));
                        break;
                    }
                }
            }
        });
        Ok(Box::new(ChanReader { rx, buf: Vec::new(), pos: 0 }))
    }

    async fn open_write(&self, path: &str, mode: WriteMode) -> Result<Writer, VfsError> {
        let (bucket, key) = Self::need_bucket(path)?;
        if key.is_empty() {
            return Err(VfsError::Other("Pick a folder in the bucket.".into()));
        }
        let mut w = S3Writer { c: self.c.clone(), bucket: bucket.clone(), key: key.clone(), buf: Vec::new(), upload: None, parts: Vec::new(), busy: None, done: false };
        match mode {
            WriteMode::CreateNew => {
                if self.exists(path).await? {
                    return Err(VfsError::Exists(format!("{}: something with that name already exists.", rpath::base_name(path))));
                }
            }
            WriteMode::Overwrite | WriteMode::Resume(0) => {}
            WriteMode::Resume(off) => {
                let (b, k) = (bucket.clone(), key.clone());
                let found = self
                    .c
                    .run(move |i| {
                        for (id, _) in i.uploads(&b, &k)? {
                            let parts = i.parts(&b, &k, &id)?;
                            if parts.iter().map(|p| p.1).sum::<u64>() == off {
                                return Ok(Some((id, parts)));
                            }
                        }
                        Ok(None)
                    })
                    .await?;
                if let Some((id, parts)) = found {
                    w.upload = Some(id);
                    w.parts = parts.into_iter().map(|p| (p.0, p.2)).collect();
                } else {
                    // No unfinished upload: keep the object's first bytes by sending them again.
                    let st = self.stat(path).await?;
                    if st.size < off || off > RESUME_COPY_CAP {
                        return Err(VfsError::Other(format!("{}: there is nothing to resume.", rpath::base_name(path))));
                    }
                    let (b, k) = (bucket.clone(), key.clone());
                    w.buf = self
                        .c
                        .run(move |i| {
                            let resp = i.call("GET", Some(&b), &k, &[], &[("range", format!("bytes=0-{}", off - 1))], &[], &k)?;
                            let mut head = Vec::new();
                            resp.resp.into_reader().take(off).read_to_end(&mut head).map_err(|e| VfsError::stream(&e, &k))?;
                            Ok(head)
                        })
                        .await?;
                }
            }
        }
        Ok(Box::new(w))
    }

    async fn copy_within(&self, from: &str, to: &str) -> Result<(), VfsError> {
        let (fb, fk) = Self::need_bucket(from)?;
        let (tb, tk) = Self::need_bucket(to)?;
        if self.exists(to).await? {
            return Err(VfsError::Exists(format!("{}: something with that name already exists.", rpath::base_name(to))));
        }
        if self.stat(from).await?.is_dir() {
            return Err(VfsError::unsupported());
        }
        self.c.run(move |i| i.copy(&fb, &fk, &tb, &tk)).await
    }

    async fn partial(&self, path: &str) -> Result<Option<u64>, VfsError> {
        let (bucket, key) = Self::need_bucket(path)?;
        self.c
            .run(move |i| {
                let Some((id, _)) = i.uploads(&bucket, &key)?.into_iter().next() else { return Ok(None) };
                Ok(Some(i.parts(&bucket, &key, &id)?.iter().map(|p| p.1).sum()))
            })
            .await
    }

    async fn drop_partial(&self, path: &str) -> Result<(), VfsError> {
        let (bucket, key) = Self::need_bucket(path)?;
        self.c
            .run(move |i| {
                for (id, _) in i.uploads(&bucket, &key)? {
                    i.abort(&bucket, &key, &id)?;
                }
                Ok(())
            })
            .await
    }
}

/// The body of a GET, read on the blocking pool.
struct ChanReader {
    rx: tokio::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>,
    buf: Vec<u8>,
    pos: usize,
}

impl AsyncRead for ChanReader {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, out: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        while self.pos >= self.buf.len() {
            match self.rx.poll_recv(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(None) => return Poll::Ready(Ok(())),
                Poll::Ready(Some(Err(e))) => return Poll::Ready(Err(e)),
                Poll::Ready(Some(Ok(b))) => {
                    self.buf = b;
                    self.pos = 0;
                }
            }
        }
        let n = out.remaining().min(self.buf.len() - self.pos);
        let pos = self.pos;
        out.put_slice(&self.buf[pos..pos + n]);
        self.pos += n;
        Poll::Ready(Ok(()))
    }
}

/// A VfsError as an io::Error the transfer queue maps back (a network one stays retryable).
fn as_io(e: VfsError) -> std::io::Error {
    use std::io::ErrorKind as K;
    let kind = match e {
        VfsError::Network(_) => K::ConnectionReset,
        VfsError::Denied(_) | VfsError::Auth(_) => K::PermissionDenied,
        VfsError::NotFound(_) => K::NotFound,
        _ => K::Other,
    };
    std::io::Error::new(kind, e.message().to_string())
}

enum Step {
    Started(String),
    Part(u32, String),
    Finished,
}

type StepFuture = Pin<Box<dyn Future<Output = Result<Step, VfsError>> + Send>>;

/// Buffers a part, sends it, then the next; `shutdown` sends the rest and completes. Dropped
/// without `shutdown`, the parts sent so far stay on the storage for a resume.
struct S3Writer {
    c: Client,
    bucket: String,
    key: String,
    buf: Vec<u8>,
    upload: Option<String>,
    parts: Vec<(u32, String)>,
    busy: Option<StepFuture>,
    done: bool,
}

impl S3Writer {
    fn apply(&mut self, s: Step) {
        match s {
            Step::Started(id) => self.upload = Some(id),
            Step::Part(n, etag) => self.parts.push((n, etag)),
            Step::Finished => self.done = true,
        }
    }

    /// Drives the request in flight; Ready once there is none.
    fn drive(&mut self, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        if let Some(f) = self.busy.as_mut() {
            match f.as_mut().poll(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(r) => {
                    self.busy = None;
                    match r {
                        Ok(s) => self.apply(s),
                        Err(e) => return Poll::Ready(Err(as_io(e))),
                    }
                }
            }
        }
        Poll::Ready(Ok(()))
    }

    fn start_upload(&mut self) {
        let (c, b, k) = (self.c.clone(), self.bucket.clone(), self.key.clone());
        self.busy = Some(Box::pin(async move { c.run(move |i| i.create_upload(&b, &k)).await.map(Step::Started) }));
    }

    fn send_part(&mut self, len: usize) {
        let body: Vec<u8> = self.buf.drain(..len).collect();
        let n = self.parts.last().map_or(1, |p| p.0 + 1);
        let (c, b, k, id) = (self.c.clone(), self.bucket.clone(), self.key.clone(), self.upload.clone().unwrap_or_default());
        self.busy = Some(Box::pin(async move { c.run(move |i| i.upload_part(&b, &k, &id, n, &body)).await.map(|e| Step::Part(n, e)) }));
    }
}

impl AsyncWrite for S3Writer {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, data: &[u8]) -> Poll<std::io::Result<usize>> {
        loop {
            match self.drive(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Ready(Ok(())) => {}
            }
            if self.buf.len() < PART {
                break;
            }
            if self.upload.is_none() {
                self.start_upload();
            } else {
                self.send_part(PART);
            }
        }
        self.buf.extend_from_slice(data);
        Poll::Ready(Ok(data.len()))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.drive(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        loop {
            match self.drive(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Ready(Ok(())) => {}
            }
            if self.done {
                return Poll::Ready(Ok(()));
            }
            if self.upload.is_none() && self.buf.len() < PART {
                let body = std::mem::take(&mut self.buf);
                let (c, b, k) = (self.c.clone(), self.bucket.clone(), self.key.clone());
                self.busy = Some(Box::pin(async move { c.run(move |i| i.put(&b, &k, &body)).await.map(|_| Step::Finished) }));
            } else if self.upload.is_none() {
                self.start_upload();
            } else if !self.buf.is_empty() {
                let n = self.buf.len().min(PART);
                self.send_part(n);
            } else {
                let (c, b, k, id, parts) = (self.c.clone(), self.bucket.clone(), self.key.clone(), self.upload.clone().unwrap_or_default(), self.parts.clone());
                self.busy = Some(Box::pin(async move { c.run(move |i| i.complete(&b, &k, &id, &parts)).await.map(|_| Step::Finished) }));
            }
        }
    }
}

#[cfg(test)]
#[path = "s3_tests.rs"]
pub(crate) mod tests;
