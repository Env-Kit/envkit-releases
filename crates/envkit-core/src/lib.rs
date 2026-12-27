//! EnvKit engine core: config, service manifests, certificates, the supervisor
//! and the operation registry. The daemon (`envkitd`) and every client use this.

pub mod ai;
pub mod api;
pub mod app;
pub mod base;
pub mod databases;
pub mod importing;
pub mod os;
pub mod remote;
pub mod services;
pub mod settings;
pub mod sharing;
pub mod sites;
pub mod engine;
// The official download's private part, behind the feature `private-extensions` (extensions.rs).
pub mod extensions;
#[cfg(feature = "private-extensions")]
pub mod extensions_private;
#[cfg(test)]
mod test_engine;
#[cfg(test)]
mod test_live;
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod test_tools;

pub use engine::Engine;
/// This build's version (the workspace's), as the `version` op reports it. The window compares
/// it with a running daemon's to replace a daemon left over from another build.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

static BUILD_ID: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// The running binary's build identity (envkitd's build.rs bakes it; the daemon sets it at
/// start). The `version` op reports it as `build` (null when unset), so the window can tell two
/// builds of one version apart.
pub fn set_build_id(id: &'static str) {
    let _ = BUILD_ID.set(id);
}

pub fn build_id() -> Option<&'static str> {
    BUILD_ID.get().copied()
}
pub use base::paths::DataDir;
