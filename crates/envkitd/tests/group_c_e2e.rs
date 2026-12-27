//! Renderer batch 3, group C on its own (the full-stack tests run the same round): Environment
//! Path, runtime tools, Node's package managers, Composer-global tools and config export /
//! import, each against its own daemon with ENVKIT_PATH_TARGET in place of the registry and the
//! shell profiles and envkit-testsvc playing composer, node, go, rustc and cargo.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

#[tokio::test(flavor = "multi_thread")]
async fn group_c() {
    common::group_c_round().await;
}
