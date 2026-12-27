//! The one door to code that isn't in this repository. The official EnvKit download carries a
//! small private part (a partner integration): the folder `extensions_private/`, compiled in only
//! with the cargo feature `private-extensions`. It fills one [`Extension`]; without the feature
//! there is none, and every function here answers with nothing.
//!
//! This is a table of names and functions, not a plug-in system: nothing is loaded at run time.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

use serde_json::{Map, Value};

use crate::engine::Engine;
use crate::api::ops::{OpDef, OpError};

pub type OpFuture<'a> = Pin<Box<dyn Future<Output = Result<Value, OpError>> + Send + 'a>>;

/// What the private part brings.
pub struct Extension {
    /// Its operations, and the one function that runs them.
    pub ops: &'static [&'static [OpDef]],
    pub call: for<'a> fn(&'a Arc<Engine>, &'a str, Value) -> OpFuture<'a>,
    /// Background work, started once with the daemon.
    pub start: fn(&Arc<Engine>),
    /// Its keys in a settings.save patch: checked and brought to the form that is stored.
    pub normalize_settings: fn(&mut Map<String, Value>) -> Result<(), String>,
    pub setting_keys: &'static [&'static str],
    /// The clean properties of one of its telemetry events (None: not on its list).
    pub event: fn(&str, &Value) -> Option<Value>,
    /// The desktop notice for one of its daemon events, or None: `{ kind, id, title, body, open }`,
    /// where `open` is the operation a click runs, `{ op, params }`.
    pub notice: fn(&Value) -> Option<Value>,
    /// Failures only the user can act on, kept out of error reports: (operation, the whole
    /// message as a regular expression).
    pub user_failures: &'static [(&'static str, &'static str)],
    /// Its secret in the OS credential store (`secret_store::Scope::Extension`): what it is, the
    /// sentence for a Linux without a keyring, and the variable that keeps it in memory in tests.
    pub secret: &'static str,
    pub secret_unavailable: &'static str,
    pub keystore_env: &'static str,
    /// Its folder in the data folder. EnvKit's own SSH key is in it too.
    pub data_folder: &'static str,
    pub servers: Servers,
}

/// What it adds to the Servers section.
pub struct Servers {
    /// Asked before the saved sessions are read; its fields go into the answer of `ssh.sessions`.
    pub list: fn(&Path) -> Map<String, Value>,
    /// Its key in a terminal tab's view and in `ssh.connect`'s quick fields.
    pub tab_key: &'static str,
    /// Its key in `ai.json` and in `ssh.aiSettings`, and the servers the user allowed under it.
    pub ai_key: &'static str,
    pub ai_servers: fn(&Value) -> Vec<crate::remote::ssh::ai::Server>,
    /// How those servers' ids start for the AI tools.
    pub ai_prefix: &'static str,
    /// Where the user allows one, added to the AI tools' refusals.
    pub ai_hint: &'static str,
    /// What to do when a server refuses EnvKit's key.
    pub key_hint: &'static str,
}

#[cfg(feature = "private-extensions")]
const ACTIVE: Option<&Extension> = Some(&crate::extensions_private::EXTENSION);
#[cfg(not(feature = "private-extensions"))]
const ACTIVE: Option<&Extension> = None;

// ENVKIT_EXTENSIONS names the private part for the window's pages (vite.config.ts; `none` leaves it
// out). A build that names one and is made without the feature stops here, instead of coming out
// with half of it.
const _: () = assert!(
    ACTIVE.is_some() || match option_env!("ENVKIT_EXTENSIONS") { Some(v) => v.is_empty() || crate::base::identity::same(v, "none"), None => true },
    "ENVKIT_EXTENSIONS needs the cargo feature private-extensions (and its folder, src/extensions_private)"
);

pub fn active() -> Option<&'static Extension> {
    ACTIVE
}

pub fn ops() -> impl Iterator<Item = &'static OpDef> {
    active().into_iter().flat_map(|x| x.ops.iter().copied().flatten())
}

pub fn handles(name: &str) -> bool {
    ops().any(|o| o.name == name)
}

pub async fn call(engine: &Arc<Engine>, name: &str, params: Value) -> Result<Value, OpError> {
    match active() {
        Some(x) => (x.call)(engine, name, params).await,
        None => Err(OpError::new("UNKNOWN_OP", format!("no operation {name:?}"))),
    }
}

pub fn start(engine: &Arc<Engine>) {
    if let Some(x) = active() {
        (x.start)(engine);
    }
}

pub fn notice(event: &Value) -> Option<Value> {
    active().and_then(|x| (x.notice)(event))
}

pub fn normalize_settings(general: &mut Map<String, Value>) -> Result<(), String> {
    active().map_or(Ok(()), |x| (x.normalize_settings)(general))
}
