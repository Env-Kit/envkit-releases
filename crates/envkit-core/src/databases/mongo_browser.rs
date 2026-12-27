//! The Databases page's MongoDB browser (Electron's engine/mongo/browser.ts + worker.ts +
//! client.ts). Electron downloads the Node driver and runs it in a worker; here the few
//! commands the page needs go straight over MongoDB's wire protocol (OP_MSG on 127.0.0.1, the
//! `bson` crate for documents), with the same validation, limits, timeout and error codes.
//! Documents leave as relaxed extended JSON (plain JSON values) and arrive as extended-JSON
//! text, so ObjectId / Date / Decimal128 round-trip. Expected conditions come back in the
//! `{ok:false, code, message}` envelope: stopped, timeout, gone, invalid, badJson, server
//! (`missing`, Electron's "driver module not installed", cannot happen: nothing is downloaded).

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use bson::{doc, Bson, Document};
use serde_json::{json, Map, Value};

use crate::databases::redis_browser::BrowserError;

pub const PAGE_DEFAULT: i64 = 50;
pub const PAGE_MAX: i64 = 200;
const TEXT_MAX: usize = 16 * 1024 * 1024;
const FILTER_MAX: usize = 64 * 1024;
/// The databases the browser hides: MongoDB's own.
pub const HIDDEN_DATABASES: &[&str] = &["admin", "config", "local"];
/// Electron's MongoWorkerClient request timeout.
pub const TIMEOUT: Duration = Duration::from_secs(15);
/// The driver's serverSelectionTimeoutMS / connectTimeoutMS.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const OP_MSG: i32 = 2013;
/// Bigger than any reply mongod sends (maxMessageSizeBytes is 48 MB).
const REPLY_MAX: usize = 64 * 1024 * 1024;

fn err(code: &'static str, message: impl Into<String>) -> BrowserError {
    BrowserError { code, message: message.into() }
}

fn invalid(message: impl Into<String>) -> BrowserError {
    err("invalid", message)
}

fn shown(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "undefined".into(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
    }
}

/// Electron's isValidDatabaseName: `^[A-Za-z0-9_$-]{1,64}$`.
pub fn valid_database_name(name: &str) -> bool {
    (1..=64).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'-'))
}

pub fn db_name(db: Option<&Value>) -> Result<String, BrowserError> {
    match db.and_then(Value::as_str) {
        Some(s) if valid_database_name(s) => Ok(s.to_string()),
        _ => Err(invalid(format!("Invalid database name \"{}\".", shown(db)))),
    }
}

/// Collection names: the database-name rules plus dots (`fs.files`), never empty or starting
/// with a dot.
pub fn collection_name(coll: Option<&Value>) -> Result<String, BrowserError> {
    let ok = |s: &str| {
        valid_database_name(s)
            || (s.len() <= 120 && s.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-')))
    };
    match coll.and_then(Value::as_str) {
        Some(s) if ok(s) => Ok(s.to_string()),
        _ => Err(invalid(format!("Invalid collection name \"{}\".", shown(coll)))),
    }
}

/// skip ≥ 0, limit clamped to 1..200 (default 50), whole numbers.
pub fn page_bounds(skip: Option<&Value>, limit: Option<&Value>) -> (i64, i64) {
    let num = |v: Option<&Value>| v.and_then(Value::as_f64).filter(|n| n.is_finite());
    let s = num(skip).map(|n| n.floor().max(0.0) as i64).unwrap_or(0);
    let l = num(limit).map(|n| (n.floor() as i64).clamp(1, PAGE_MAX)).unwrap_or(PAGE_DEFAULT);
    (s, l)
}

fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Extended-JSON text that must be one JSON object (a filter or a document).
pub fn object_text(text: Option<&Value>, max: usize, what: &str) -> Result<String, BrowserError> {
    let Some(text) = text.and_then(Value::as_str).filter(|t| js_len(t) <= max) else { return Err(invalid(format!("Invalid {what}."))) };
    match serde_json::from_str::<Value>(text) {
        Err(_) => Err(err("badJson", format!("The {what} is not valid JSON."))),
        Ok(Value::Object(_)) => Ok(text.to_string()),
        Ok(_) => Err(err("badJson", format!("The {what} must be a JSON object."))),
    }
}

/// An `_id` as extended-JSON text (`{"$oid":"…"}`, `"abc"`, `42`), required for replace/delete.
pub fn id_text(id: Option<&Value>) -> Result<String, BrowserError> {
    let Some(id) = id.and_then(Value::as_str).filter(|t| !t.trim().is_empty() && js_len(t) <= 4096) else {
        return Err(invalid("A document _id is required."));
    };
    serde_json::from_str::<Value>(id).map_err(|_| invalid("Invalid document _id."))?;
    Ok(id.to_string())
}

/// An empty filter field means "everything".
pub fn filter_text(filter: Option<&Value>) -> Result<String, BrowserError> {
    match filter {
        None | Some(Value::Null) => Ok("{}".into()),
        Some(Value::String(s)) if s.trim().is_empty() => Ok("{}".into()),
        f => object_text(f, FILTER_MAX, "filter"),
    }
}

// ---- extended JSON <-> BSON, as the driver's relaxed EJSON does it ----

/// Keys that make an object an extended-JSON value rather than a document.
const EXT_KEYS: &[&str] = &[
    "$oid", "$date", "$numberLong", "$numberInt", "$numberDouble", "$numberDecimal", "$binary", "$uuid", "$regularExpression", "$timestamp", "$minKey", "$maxKey", "$symbol", "$code", "$dbPointer",
    "$undefined", "$regex",
];

/// Parses extended-JSON text (relaxed) into BSON: a plain number is an Int32 when it fits,
/// else a Double (a JavaScript number), as the Node driver serializes it.
pub fn parse_ejson(text: &str) -> Result<Bson, BrowserError> {
    let v: Value = serde_json::from_str(text).map_err(|e| err("badJson", e.to_string()))?;
    to_bson(v)
}

fn to_bson(v: Value) -> Result<Bson, BrowserError> {
    Ok(match v {
        Value::Null => Bson::Null,
        Value::Bool(b) => Bson::Boolean(b),
        Value::String(s) => Bson::String(s),
        Value::Number(n) => {
            let f = n.as_f64().unwrap_or(f64::NAN);
            match n.as_i64() {
                Some(i) if i32::try_from(i).is_ok() => Bson::Int32(i as i32),
                // `1.0` is the JavaScript number 1.
                None if f.fract() == 0.0 && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&f) => Bson::Int32(f as i32),
                _ => Bson::Double(f),
            }
        }
        Value::Array(a) => Bson::Array(a.into_iter().map(to_bson).collect::<Result<_, _>>()?),
        Value::Object(o) => {
            if o.keys().next().is_some_and(|k| EXT_KEYS.contains(&k.as_str())) {
                return Bson::try_from(Value::Object(o)).map_err(|e| err("badJson", e.to_string()));
            }
            let mut d = Document::new();
            for (k, v) in o {
                d.insert(k, to_bson(v)?);
            }
            Bson::Document(d)
        }
    })
}

fn to_doc(b: Bson) -> Result<Document, BrowserError> {
    match b {
        Bson::Document(d) => Ok(d),
        _ => Err(err("badJson", "expected an object")),
    }
}

/// A date as JavaScript's EJSON writes it in relaxed mode: ISO-8601 with milliseconds for
/// years 1970-9999, else the millisecond count.
fn relaxed_date(ms: i64) -> Value {
    let iso = time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok().filter(|t| (1970..=9999).contains(&t.year()));
    match iso {
        Some(t) => json!({ "$date": format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z", t.year(), u8::from(t.month()), t.day(), t.hour(), t.minute(), t.second(), t.millisecond()) }),
        None => json!({ "$date": { "$numberLong": ms.to_string() } }),
    }
}

fn relaxed_double(f: f64) -> Value {
    if !f.is_finite() {
        let s = if f.is_nan() { "NaN" } else if f > 0.0 { "Infinity" } else { "-Infinity" };
        return json!({ "$numberDouble": s });
    }
    // JavaScript has one number type: 5.0 is written 5.
    if f.fract() == 0.0 && f.abs() < 9_007_199_254_740_992.0 {
        return json!(f as i64);
    }
    json!(f)
}

/// BSON → relaxed extended JSON (plain JSON values where JavaScript has them).
pub fn to_relaxed(b: Bson) -> Value {
    match b {
        Bson::Double(f) => relaxed_double(f),
        Bson::Int32(i) => json!(i),
        Bson::Int64(i) => json!(i),
        Bson::DateTime(d) => relaxed_date(d.timestamp_millis()),
        Bson::Array(a) => Value::Array(a.into_iter().map(to_relaxed).collect()),
        Bson::Document(d) => Value::Object(d.into_iter().map(|(k, v)| (k, to_relaxed(v))).collect::<Map<_, _>>()),
        other => other.into_relaxed_extjson(),
    }
}

// ---- the wire protocol ----

/// One OP_MSG: header, flagBits 0, one body section (kind 0).
pub fn encode_msg(request_id: i32, cmd: &Document) -> Result<Vec<u8>, BrowserError> {
    let mut body = vec![];
    cmd.to_writer(&mut body).map_err(|e| err("server", e.to_string()))?;
    let len = i32::try_from(16 + 4 + 1 + body.len()).map_err(|_| invalid("The document is too large."))?;
    let mut out = Vec::with_capacity(len as usize);
    for n in [len, request_id, 0, OP_MSG] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    out.extend_from_slice(&0u32.to_le_bytes());
    out.push(0);
    out.extend_from_slice(&body);
    Ok(out)
}

/// The body document of an OP_MSG message (header included); document sequences (kind 1)
/// are skipped, a trailing checksum is ignored.
pub fn decode_msg(msg: &[u8]) -> Result<Document, BrowserError> {
    let bad = || err("server", "MongoDB sent a message this browser cannot read");
    let i32_at = |p: usize| msg.get(p..p + 4).and_then(|b| b.try_into().ok()).map(i32::from_le_bytes);
    if i32_at(12) != Some(OP_MSG) {
        return Err(bad());
    }
    let flags = i32_at(16).ok_or_else(bad)? as u32;
    let end = if flags & 1 == 1 { msg.len().saturating_sub(4) } else { msg.len() };
    let mut p = 20;
    while p < end {
        let kind = msg[p];
        let size = i32_at(p + 1).ok_or_else(bad)? as usize;
        let section = msg.get(p + 1..p + 1 + size).ok_or_else(bad)?;
        if kind == 0 {
            return Document::from_reader(section).map_err(|e| err("server", e.to_string()));
        }
        p += 1 + size;
    }
    Err(bad())
}

/// One connection to EnvKit's MongoDB; every command shares the request's deadline.
struct Conn {
    s: TcpStream,
    next_id: i32,
    deadline: Instant,
    timeout: Duration,
}

fn timed_out(timeout: Duration) -> BrowserError {
    err("timeout", format!("MongoDB did not answer within {} s", timeout.as_secs()))
}

impl Conn {
    fn open(port: u16, timeout: Duration) -> Result<Self, BrowserError> {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let s = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT.min(timeout)).map_err(|e| {
            // The worker's ECONNREFUSED / server selection / connect ETIMEDOUT: all `stopped`.
            let what = match e.kind() {
                std::io::ErrorKind::ConnectionRefused => "ECONNREFUSED".to_string(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => "ETIMEDOUT".to_string(),
                _ => e.to_string(),
            };
            err("stopped", format!("connect {what} 127.0.0.1:{port}"))
        })?;
        let _ = s.set_nodelay(true);
        Ok(Self { s, next_id: 1, deadline: Instant::now() + timeout, timeout })
    }

    fn io(&self, e: std::io::Error) -> BrowserError {
        match e.kind() {
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => timed_out(self.timeout),
            _ => err("server", format!("connection to MongoDB closed: {e}")),
        }
    }

    fn arm(&self) -> Result<(), BrowserError> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(timed_out(self.timeout));
        }
        self.s.set_read_timeout(Some(left)).map_err(|e| self.io(e))?;
        self.s.set_write_timeout(Some(left)).map_err(|e| self.io(e))
    }

    /// Runs `cmd` on `db`; a reply with `ok: 0` is the server's error message.
    fn command(&mut self, db: &str, mut cmd: Document) -> Result<Document, BrowserError> {
        cmd.insert("$db", db);
        let id = self.next_id;
        self.next_id += 1;
        let msg = encode_msg(id, &cmd)?;
        self.arm()?;
        self.s.write_all(&msg).map_err(|e| self.io(e))?;
        let mut head = [0u8; 4];
        self.s.read_exact(&mut head).map_err(|e| self.io(e))?;
        let len = i32::from_le_bytes(head) as usize;
        if !(21..=REPLY_MAX).contains(&len) {
            return Err(err("server", "MongoDB sent a message this browser cannot read"));
        }
        let mut reply = vec![0u8; len];
        reply[..4].copy_from_slice(&head);
        self.arm()?;
        self.s.read_exact(&mut reply[4..]).map_err(|e| self.io(e))?;
        let d = decode_msg(&reply)?;
        let ok = match d.get("ok") {
            Some(Bson::Double(f)) => *f == 1.0,
            Some(Bson::Int32(i)) => *i == 1,
            Some(Bson::Int64(i)) => *i == 1,
            Some(Bson::Boolean(b)) => *b,
            _ => false,
        };
        if !ok {
            return Err(err("server", d.get_str("errmsg").unwrap_or("MongoDB request failed").to_string()));
        }
        Ok(d)
    }

    /// Every document of a command's cursor (getMore until the server closes it).
    fn drain(&mut self, db: &str, reply: Document) -> Result<Vec<Document>, BrowserError> {
        let bad = || err("server", "MongoDB sent a reply without a cursor");
        let cursor = reply.get_document("cursor").map_err(|_| bad())?;
        let mut id = cursor.get_i64("id").map_err(|_| bad())?;
        let coll = cursor.get_str("ns").ok().and_then(|ns| ns.split_once('.')).map(|(_, c)| c.to_string()).unwrap_or_default();
        let mut out: Vec<Document> = docs_of(cursor.get_array("firstBatch").map_err(|_| bad())?);
        while id != 0 {
            let more = self.command(db, doc! { "getMore": id, "collection": coll.as_str() })?;
            let c = more.get_document("cursor").map_err(|_| bad())?;
            out.extend(docs_of(c.get_array("nextBatch").map_err(|_| bad())?));
            id = c.get_i64("id").map_err(|_| bad())?;
        }
        Ok(out)
    }
}

fn docs_of(a: &[Bson]) -> Vec<Document> {
    a.iter().filter_map(|b| b.as_document().cloned()).collect()
}

/// The first write error of an insert/update/delete reply, as the driver throws it.
fn write_error(reply: &Document) -> Option<BrowserError> {
    let e = reply.get_array("writeErrors").ok()?.first()?.as_document()?;
    Some(err("server", e.get_str("errmsg").unwrap_or("write failed").to_string()))
}

fn count_of(reply: &Document, key: &str) -> i64 {
    match reply.get(key) {
        Some(Bson::Int32(i)) => i64::from(*i),
        Some(Bson::Int64(i)) => *i,
        Some(Bson::Double(f)) => *f as i64,
        _ => 0,
    }
}

/// EnvKit's own mongod on `127.0.0.1:port`. One connection per operation, as cheap as the
/// worker's (and nothing stays open while the page is idle).
/// `{$set, $unset}` for [`Browser::update`]. A name MongoDB reads as a path or an operator, and
/// `_id`, are refused.
fn field_changes(set: Option<&Value>, unset: Option<&Value>) -> Result<Document, BrowserError> {
    let set = match set {
        None | Some(Value::Null) => Document::new(),
        text => to_doc(parse_ejson(&object_text(text, TEXT_MAX, "document")?)?)?,
    };
    let mut gone = Document::new();
    for name in unset.and_then(Value::as_array).into_iter().flatten() {
        gone.insert(name.as_str().ok_or_else(|| invalid("Invalid field name."))?, "");
    }
    for name in set.keys().chain(gone.keys()) {
        if name.is_empty() || name == "_id" || name.starts_with('$') || name.contains(['.', '\0']) || (set.contains_key(name) && gone.contains_key(name)) {
            return Err(invalid(format!("The field \"{name}\" can't be changed on its own.")));
        }
    }
    let mut change = Document::new();
    for (op, fields) in [("$set", set), ("$unset", gone)] {
        if !fields.is_empty() {
            change.insert(op, fields);
        }
    }
    Ok(change)
}

pub struct Browser {
    pub port: u16,
    pub timeout: Duration,
}

impl Browser {
    pub fn new(port: u16) -> Self {
        Self { port, timeout: TIMEOUT }
    }

    fn conn(&self) -> Result<Conn, BrowserError> {
        Conn::open(self.port, self.timeout)
    }

    /// Every database name, MongoDB's own included, sorted.
    pub fn list_all_databases(&self) -> Result<Vec<String>, BrowserError> {
        let r = self.conn()?.command("admin", doc! { "listDatabases": 1, "nameOnly": true })?;
        let mut names: Vec<String> = r.get_array("databases").map(|a| docs_of(a)).unwrap_or_default().iter().filter_map(|d| d.get_str("name").ok().map(str::to_string)).collect();
        names.sort();
        Ok(names)
    }

    /// Databases for the browser: MongoDB's own hidden.
    pub fn list_databases(&self) -> Result<Value, BrowserError> {
        Ok(json!(self.list_all_databases()?.into_iter().filter(|d| !HIDDEN_DATABASES.contains(&d.as_str())).collect::<Vec<_>>()))
    }

    /// Databases → Create on MongoDB (Electron's createDatabase): a database exists only once
    /// it holds a collection, so it is made with an empty `_envkit` one. An existing name gets
    /// the same calm message as MariaDB/Postgres.
    pub fn create_database(&self, name: &str) -> Result<(), BrowserError> {
        let db = db_name(Some(&json!(name)))?;
        if self.list_all_databases()?.iter().any(|d| d == &db) {
            return Err(invalid(crate::databases::db::db_exists_message(&db)));
        }
        self.conn()?.command(&db, doc! { "create": "_envkit" }).map(|_| ())
    }

    /// Databases → Drop on MongoDB (Electron's dropDatabase); MongoDB's own are refused.
    pub fn drop_database(&self, name: &str) -> Result<(), BrowserError> {
        let db = db_name(Some(&json!(name)))?;
        if HIDDEN_DATABASES.contains(&db.as_str()) {
            return Err(invalid(format!("Refusing to drop the system database \"{db}\".")));
        }
        self.conn()?.command(&db, doc! { "dropDatabase": 1 }).map(|_| ())
    }

    pub fn list_collections(&self, db: Option<&Value>) -> Result<Value, BrowserError> {
        let db = db_name(db)?;
        let mut c = self.conn()?;
        let r = c.command(&db, doc! { "listCollections": 1, "nameOnly": true, "cursor": {} })?;
        let mut names: Vec<String> = c.drain(&db, r)?.iter().filter_map(|d| d.get_str("name").ok().map(str::to_string)).filter(|n| !n.starts_with("system.")).collect();
        names.sort();
        Ok(json!(names))
    }

    /// One page of documents: `{docs}` in relaxed extended JSON.
    pub fn find(&self, db: Option<&Value>, coll: Option<&Value>, filter: Option<&Value>, skip: Option<&Value>, limit: Option<&Value>) -> Result<Value, BrowserError> {
        let (db, coll) = (db_name(db)?, collection_name(coll)?);
        let (skip, limit) = page_bounds(skip, limit);
        let filter = to_doc(parse_ejson(&filter_text(filter)?)?)?;
        let mut c = self.conn()?;
        let r = c.command(&db, doc! { "find": coll.as_str(), "filter": filter, "skip": skip, "limit": limit, "batchSize": limit, "maxTimeMS": 10_000 })?;
        let found = c.drain(&db, r)?;
        // As text: a JSON reader with double numbers only would lose the types again.
        let canonical: Vec<String> = found.iter().map(|d| Bson::Document(d.clone()).into_canonical_extjson().to_string()).collect();
        let docs: Vec<Value> = found.into_iter().map(|d| to_relaxed(Bson::Document(d))).collect();
        Ok(json!({ "docs": docs, "canonical": canonical }))
    }

    /// The number of matching documents: the collection's estimate for an empty filter
    /// (estimatedDocumentCount), else an exact count (countDocuments' aggregation).
    pub fn count(&self, db: Option<&Value>, coll: Option<&Value>, filter: Option<&Value>) -> Result<Value, BrowserError> {
        let (db, coll) = (db_name(db)?, collection_name(coll)?);
        let filter = to_doc(parse_ejson(&filter_text(filter)?)?)?;
        let mut c = self.conn()?;
        if filter.is_empty() {
            let r = c.command(&db, doc! { "count": coll.as_str(), "maxTimeMS": 5_000 })?;
            return Ok(json!(count_of(&r, "n")));
        }
        let pipeline = vec![Bson::Document(doc! { "$match": filter }), Bson::Document(doc! { "$group": { "_id": 1, "n": { "$sum": 1 } } })];
        let r = c.command(&db, doc! { "aggregate": coll.as_str(), "pipeline": pipeline, "cursor": {}, "maxTimeMS": 5_000 })?;
        let docs = c.drain(&db, r)?;
        Ok(json!(docs.first().map(|d| count_of(d, "n")).unwrap_or(0)))
    }

    /// Inserts one document (an ObjectId `_id` is added first when it has none); returns the
    /// new `_id` as relaxed extended JSON.
    pub fn insert(&self, db: Option<&Value>, coll: Option<&Value>, doc: Option<&Value>) -> Result<Value, BrowserError> {
        let (db, coll) = (db_name(db)?, collection_name(coll)?);
        let mut d = to_doc(parse_ejson(&object_text(doc, TEXT_MAX, "document")?)?)?;
        if !d.contains_key("_id") {
            let mut with_id = doc! { "_id": bson::oid::ObjectId::new() };
            for (k, v) in d {
                with_id.insert(k, v);
            }
            d = with_id;
        }
        let id = d.get("_id").cloned().unwrap_or(Bson::Null);
        let r = self.conn()?.command(&db, doc! { "insert": coll.as_str(), "documents": [d] })?;
        if let Some(e) = write_error(&r) {
            return Err(e);
        }
        Ok(to_relaxed(id))
    }

    /// Replaces the document with this `_id` (the text's own `_id` is dropped); `gone` when it
    /// no longer exists.
    pub fn replace(&self, db: Option<&Value>, coll: Option<&Value>, id: Option<&Value>, doc: Option<&Value>) -> Result<Value, BrowserError> {
        let (db, coll) = (db_name(db)?, collection_name(coll)?);
        let id = parse_ejson(&id_text(id)?)?;
        let mut d = to_doc(parse_ejson(&object_text(doc, TEXT_MAX, "document")?)?)?;
        d.remove("_id");
        let r = self.conn()?.command(&db, doc! { "update": coll.as_str(), "updates": [{ "q": { "_id": id }, "u": d, "multi": false, "upsert": false }] })?;
        if let Some(e) = write_error(&r) {
            return Err(e);
        }
        if count_of(&r, "n") == 0 {
            return Err(err("gone", "This document no longer exists."));
        }
        Ok(Value::Null)
    }

    /// Changes only the named top-level fields: `set` is an object with their new values, `unset`
    /// lists the ones to take out. What the site wrote to other fields meanwhile stays.
    pub fn update(&self, db: Option<&Value>, coll: Option<&Value>, id: Option<&Value>, set: Option<&Value>, unset: Option<&Value>) -> Result<Value, BrowserError> {
        let (db, coll) = (db_name(db)?, collection_name(coll)?);
        let id = parse_ejson(&id_text(id)?)?;
        let change = field_changes(set, unset)?;
        let mut c = self.conn()?;
        let found = if change.is_empty() {
            let r = c.command(&db, doc! { "find": coll.as_str(), "filter": { "_id": id }, "projection": { "_id": 1 }, "limit": 1 })?;
            c.drain(&db, r)?.len() as i64
        } else {
            let r = c.command(&db, doc! { "update": coll.as_str(), "updates": [{ "q": { "_id": id }, "u": change, "multi": false, "upsert": false }] })?;
            if let Some(e) = write_error(&r) {
                return Err(e);
            }
            count_of(&r, "n")
        };
        if found == 0 {
            return Err(err("gone", "This document no longer exists."));
        }
        Ok(Value::Null)
    }

    pub fn delete(&self, db: Option<&Value>, coll: Option<&Value>, id: Option<&Value>) -> Result<Value, BrowserError> {
        let (db, coll) = (db_name(db)?, collection_name(coll)?);
        let id = parse_ejson(&id_text(id)?)?;
        let r = self.conn()?.command(&db, doc! { "delete": coll.as_str(), "deletes": [{ "q": { "_id": id }, "limit": 1 }] })?;
        if let Some(e) = write_error(&r) {
            return Err(e);
        }
        if count_of(&r, "n") == 0 {
            return Err(err("gone", "This document no longer exists."));
        }
        Ok(Value::Null)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// An in-test OP_MSG server: each command document is handed to `answer`, whose reply is
    /// framed back (responseTo set). Commands seen are kept for the assertions.
    fn fake(answer: impl Fn(&Document) -> Document + Send + Sync + 'static) -> (u16, Arc<Mutex<Vec<Document>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(vec![]));
        let (log, answer) = (seen.clone(), Arc::new(answer));
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { break };
                let (log, answer) = (log.clone(), answer.clone());
                std::thread::spawn(move || loop {
                    let mut head = [0u8; 4];
                    if s.read_exact(&mut head).is_err() {
                        return;
                    }
                    let mut msg = vec![0u8; i32::from_le_bytes(head) as usize];
                    msg[..4].copy_from_slice(&head);
                    s.read_exact(&mut msg[4..]).unwrap();
                    let req_id = i32::from_le_bytes(msg[4..8].try_into().unwrap());
                    let cmd = decode_msg(&msg).unwrap();
                    log.lock().unwrap().push(cmd.clone());
                    let mut out = encode_msg(99, &answer(&cmd)).unwrap();
                    out[8..12].copy_from_slice(&req_id.to_le_bytes());
                    s.write_all(&out).unwrap();
                });
            }
        });
        (port, seen)
    }

    fn s(v: &str) -> Value {
        json!(v)
    }

    #[test]
    fn canonical_text_keeps_every_type() {
        let d = doc! { "price": 5.0, "n": 7_i32, "big": 9_007_199_254_740_993_i64, "small": 5_i64, "when": bson::DateTime::from_millis(1), "in": { "x": [1.0, f64::NAN] } };
        let text = Bson::Document(d.clone()).into_canonical_extjson().to_string();
        let back = to_doc(parse_ejson(&text).unwrap()).unwrap();
        assert_eq!(format!("{back:?}"), format!("{d:?}"));
    }

    #[test]
    fn an_update_names_only_the_changed_fields() {
        let set = json!("{\"price\":{\"$numberDouble\":\"6.0\"}}");
        assert_eq!(field_changes(Some(&set), Some(&json!(["old"]))).unwrap(), doc! { "$set": { "price": 6.0 }, "$unset": { "old": "" } });
        assert!(field_changes(Some(&json!("{}")), Some(&json!([]))).unwrap().is_empty());
        for bad in ["{\"_id\":1}", "{\"a.b\":1}", "{\"$x\":1}", "{\"\":1}"] {
            assert_eq!(field_changes(Some(&json!(bad)), None).unwrap_err().code, "invalid", "{bad}");
        }
        assert_eq!(field_changes(Some(&json!("{\"a\":1}")), Some(&json!(["a"]))).unwrap_err().code, "invalid");
        assert_eq!(field_changes(Some(&json!("{")), None).unwrap_err().code, "badJson");
    }

    #[test]
    fn frames_round_trip_and_a_checksum_is_ignored() {
        let d = doc! { "ping": 1, "$db": "admin" };
        let mut msg = encode_msg(7, &d).unwrap();
        assert_eq!(i32::from_le_bytes(msg[0..4].try_into().unwrap()) as usize, msg.len());
        assert_eq!(i32::from_le_bytes(msg[12..16].try_into().unwrap()), 2013);
        assert_eq!(decode_msg(&msg).unwrap(), d);
        msg[16] = 1; // checksumPresent
        msg.extend_from_slice(&[0, 0, 0, 0]);
        assert_eq!(decode_msg(&msg).unwrap(), d);
        assert_eq!(decode_msg(&msg[..10]).unwrap_err().code, "server");
    }

    #[test]
    fn extended_json_in_and_out_like_the_drivers_relaxed_ejson() {
        let b = parse_ejson(r#"{"b":1,"a":{"$oid":"64b7f0c2a1b2c3d4e5f60718"},"big":4294967296,"f":1.5,"d":{"$date":"2024-05-01T10:20:30.123Z"},"q":{"$gt":5},"l":{"$numberLong":"7"},"dec":{"$numberDecimal":"1.10"}}"#).unwrap();
        let d = b.as_document().unwrap();
        assert_eq!(d.keys().collect::<Vec<_>>(), ["b", "a", "big", "f", "d", "q", "l", "dec"], "key order kept");
        assert_eq!(d.get("b"), Some(&Bson::Int32(1)));
        assert_eq!(d.get("big"), Some(&Bson::Double(4294967296.0)), "a JavaScript number past int32");
        assert!(matches!(d.get("a"), Some(Bson::ObjectId(_))));
        assert!(matches!(d.get("d"), Some(Bson::DateTime(_))));
        assert_eq!(d.get("l"), Some(&Bson::Int64(7)));
        assert_eq!(d.get_document("q").unwrap(), &doc! { "$gt": 5 }, "a query operator is a document");
        let out = to_relaxed(b);
        assert_eq!(
            out,
            json!({ "b": 1, "a": { "$oid": "64b7f0c2a1b2c3d4e5f60718" }, "big": 4294967296i64, "f": 1.5, "d": { "$date": "2024-05-01T10:20:30.123Z" }, "q": { "$gt": 5 }, "l": 7, "dec": { "$numberDecimal": "1.10" } })
        );
        assert_eq!(to_relaxed(Bson::DateTime(bson::DateTime::from_millis(-1))), json!({ "$date": { "$numberLong": "-1" } }));
        assert_eq!(to_relaxed(Bson::Double(f64::INFINITY)), json!({ "$numberDouble": "Infinity" }));
        assert_eq!(parse_ejson(r#"{"a":{"$oid":"nope"}}"#).unwrap_err().code, "badJson");
    }

    #[test]
    fn validation_matches_electrons_messages() {
        let b = Browser::new(1);
        let e = b.list_collections(Some(&s("bad name"))).unwrap_err();
        assert_eq!((e.code, e.message.as_str()), ("invalid", "Invalid database name \"bad name\"."));
        assert_eq!(b.find(Some(&s("app")), Some(&s(".x")), None, None, None).unwrap_err().message, "Invalid collection name \".x\".");
        assert!(collection_name(Some(&s("fs.files"))).is_ok() && collection_name(Some(&s("users.v2"))).is_ok());
        let e = b.find(Some(&s("app")), Some(&s("users")), Some(&s("{oops")), None, None).unwrap_err();
        assert_eq!((e.code, e.message.as_str()), ("badJson", "The filter is not valid JSON."));
        assert_eq!(b.count(Some(&s("app")), Some(&s("users")), Some(&s("[1]"))).unwrap_err().message, "The filter must be a JSON object.");
        assert_eq!(b.insert(Some(&s("app")), Some(&s("users")), Some(&json!(5))).unwrap_err().message, "Invalid document.");
        assert_eq!(b.replace(Some(&s("app")), Some(&s("users")), Some(&s(" ")), Some(&s("{}"))).unwrap_err().message, "A document _id is required.");
        assert_eq!(b.delete(Some(&s("app")), Some(&s("users")), Some(&s("{x"))).unwrap_err().message, "Invalid document _id.");
        assert_eq!(page_bounds(Some(&json!(-3.7)), Some(&json!(999))), (0, 200));
        assert_eq!(page_bounds(Some(&json!(10.9)), None), (10, 50));
        assert_eq!(page_bounds(None, Some(&json!(0))), (0, 1));
        assert_eq!(filter_text(Some(&s("  "))).unwrap(), "{}");
    }

    #[test]
    fn a_stopped_server_is_stopped_and_a_silent_one_times_out() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let e = Browser::new(port).list_databases().unwrap_err();
        assert_eq!((e.code, e.message), ("stopped", format!("connect ECONNREFUSED 127.0.0.1:{port}")));
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let b = Browser { port: l.local_addr().unwrap().port(), timeout: Duration::from_secs(2) };
        let e = b.list_databases().unwrap_err();
        assert_eq!(e.code, "timeout");
        drop(l);
    }

    // Databases → MongoDB → Create went down the SQL path.
    // "Error occurred in handler for 'envkit:db:create': Error: unknown database engine \"mongodb\""
    #[test]
    fn create_and_drop_a_database_like_electrons_mongo_worker() {
        let (port, seen) = fake(|c| match c.keys().next().map(String::as_str) {
            Some("listDatabases") => doc! { "ok": 1.0, "databases": [{ "name": "admin" }, { "name": "shop" }] },
            _ => doc! { "ok": 1.0 },
        });
        let b = Browser::new(port);
        b.create_database("blog").unwrap();
        b.drop_database("blog").unwrap();
        let sent = seen.lock().unwrap().clone();
        assert_eq!(sent[1], doc! { "create": "_envkit", "$db": "blog" }, "a database exists once it holds a collection");
        assert_eq!(sent[2], doc! { "dropDatabase": 1, "$db": "blog" });
        let e = b.create_database("shop").unwrap_err();
        assert_eq!(e.message, "A database named \"shop\" already exists.");
        assert!(crate::app::error_report::is_benign(&format!("Error occurred in handler for 'envkit:db:create': Error: {}", e.message)));
        assert_eq!(b.drop_database("admin").unwrap_err().message, "Refusing to drop the system database \"admin\".");
        assert_eq!(b.create_database("bad name").unwrap_err().message, "Invalid database name \"bad name\".");
        assert_eq!(seen.lock().unwrap().len(), 4, "refused names never reach the server");
    }

    #[test]
    fn every_operation_sends_the_drivers_command_and_reads_its_reply() {
        let (port, seen) = fake(|c| {
            let name = c.keys().next().cloned().unwrap_or_default();
            match name.as_str() {
                "listDatabases" => doc! { "ok": 1.0, "databases": [{ "name": "shop" }, { "name": "admin" }, { "name": "app" }, { "name": "local" }, { "name": "config" }] },
                "listCollections" => doc! { "ok": 1.0, "cursor": { "id": 5i64, "ns": "app.$cmd.listCollections", "firstBatch": [{ "name": "users" }, { "name": "system.views" }] } },
                "getMore" => doc! { "ok": 1.0, "cursor": { "id": 0i64, "ns": "app.$cmd.listCollections", "nextBatch": [{ "name": "fs.files" }] } },
                "find" => doc! { "ok": 1, "cursor": { "id": 0i64, "ns": "app.users", "firstBatch": [{ "_id": bson::oid::ObjectId::parse_str("64b7f0c2a1b2c3d4e5f60718").unwrap(), "name": "Ada", "n": 2.0 }] } },
                "count" => doc! { "ok": 1.0, "n": 3 },
                "aggregate" => doc! { "ok": 1.0, "cursor": { "id": 0i64, "ns": "app.users", "firstBatch": [{ "_id": 1, "n": 2 }] } },
                "insert" => doc! { "ok": 1.0, "n": 1 },
                "update" => {
                    let q = c.get_array("updates").unwrap()[0].as_document().unwrap().get_document("q").unwrap().clone();
                    doc! { "ok": 1.0, "n": if q.get_str("_id") == Ok("gone") { 0 } else { 1 }, "nModified": 1 }
                }
                "delete" => doc! { "ok": 1.0, "n": 0 },
                _ => doc! { "ok": 0.0, "errmsg": format!("no such command: '{name}'"), "code": 59 },
            }
        });
        let b = Browser::new(port);
        assert_eq!(b.list_databases().unwrap(), json!(["app", "shop"]));
        assert_eq!(b.list_all_databases().unwrap(), ["admin", "app", "config", "local", "shop"]);
        assert_eq!(b.list_collections(Some(&s("app"))).unwrap(), json!(["fs.files", "users"]));
        let page = b.find(Some(&s("app")), Some(&s("users")), Some(&s(r#"{"name":{"$regex":"^A"}}"#)), Some(&json!(10)), None).unwrap();
        assert_eq!(page, json!({ "docs": [{ "_id": { "$oid": "64b7f0c2a1b2c3d4e5f60718" }, "name": "Ada", "n": 2 }], "canonical": [r#"{"_id":{"$oid":"64b7f0c2a1b2c3d4e5f60718"},"name":"Ada","n":{"$numberDouble":"2.0"}}"#] }));
        assert_eq!(b.count(Some(&s("app")), Some(&s("users")), None).unwrap(), json!(3));
        assert_eq!(b.count(Some(&s("app")), Some(&s("users")), Some(&s(r#"{"a":1}"#))).unwrap(), json!(2));
        let id = b.insert(Some(&s("app")), Some(&s("users")), Some(&s(r#"{"name":"Bo"}"#))).unwrap();
        assert!(id["$oid"].as_str().is_some_and(|o| o.len() == 24), "{id}");
        assert_eq!(b.insert(Some(&s("app")), Some(&s("users")), Some(&s(r#"{"_id":"mine","x":1}"#))).unwrap(), json!("mine"));
        assert_eq!(b.replace(Some(&s("app")), Some(&s("users")), Some(&s(r#""x""#)), Some(&s(r#"{"_id":"x","name":"C"}"#))).unwrap(), Value::Null);
        assert_eq!(b.replace(Some(&s("app")), Some(&s("users")), Some(&s(r#""gone""#)), Some(&s("{}"))).unwrap_err().code, "gone");
        let e = b.delete(Some(&s("app")), Some(&s("users")), Some(&s("42"))).unwrap_err();
        assert_eq!((e.code, e.message.as_str()), ("gone", "This document no longer exists."));

        let seen = seen.lock().unwrap().clone();
        let by = |name: &str| seen.iter().filter(|c| c.contains_key(name)).cloned().collect::<Vec<_>>();
        assert_eq!(by("listDatabases")[0], doc! { "listDatabases": 1, "nameOnly": true, "$db": "admin" });
        assert_eq!(by("getMore")[0], doc! { "getMore": 5i64, "collection": "$cmd.listCollections", "$db": "app" });
        assert_eq!(by("find")[0], doc! { "find": "users", "filter": { "name": { "$regex": "^A" } }, "skip": 10i64, "limit": 50i64, "batchSize": 50i64, "maxTimeMS": 10_000, "$db": "app" });
        assert_eq!(by("count")[0], doc! { "count": "users", "maxTimeMS": 5_000, "$db": "app" });
        assert_eq!(by("aggregate")[0].get_array("pipeline").unwrap()[0], Bson::Document(doc! { "$match": { "a": 1 } }));
        let inserted = by("insert")[0].get_array("documents").unwrap()[0].as_document().unwrap().clone();
        assert_eq!(inserted.keys().collect::<Vec<_>>(), ["_id", "name"], "the new _id goes first");
        assert_eq!(by("insert")[1].get_array("documents").unwrap()[0], Bson::Document(doc! { "_id": "mine", "x": 1 }));
        assert_eq!(by("update")[0].get_array("updates").unwrap()[0], Bson::Document(doc! { "q": { "_id": "x" }, "u": { "name": "C" }, "multi": false, "upsert": false }));
        assert_eq!(by("delete")[0].get_array("deletes").unwrap()[0], Bson::Document(doc! { "q": { "_id": 42 }, "limit": 1 }));
    }

    #[test]
    fn server_errors_carry_the_servers_message() {
        let (port, _) = fake(|c| {
            if c.contains_key("insert") {
                doc! { "ok": 1.0, "n": 0, "writeErrors": [{ "index": 0, "code": 11000, "errmsg": "E11000 duplicate key error collection: app.users index: _id_ dup key: { _id: \"a\" }" }] }
            } else {
                doc! { "ok": 0.0, "errmsg": "unknown operator: $bogus", "code": 2 }
            }
        });
        let b = Browser::new(port);
        let e = b.find(Some(&s("app")), Some(&s("users")), Some(&s(r#"{"$bogus":1}"#)), None, None).unwrap_err();
        assert_eq!((e.code, e.message.as_str()), ("server", "unknown operator: $bogus"));
        let e = b.insert(Some(&s("app")), Some(&s("users")), Some(&s(r#"{"_id":"a"}"#))).unwrap_err();
        assert!(e.code == "server" && e.message.starts_with("E11000"), "{e:?}");
    }
}
