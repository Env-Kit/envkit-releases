//! The Logs viewer's entries on their own (the full-stack tests run the same round inside group
//! B): logs.entries windows, format detection and parsing, and logs.list's per-site sources and
//! labels, against a daemon on a throwaway data folder and HOME.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

#[tokio::test(flavor = "multi_thread")]
async fn logs_entries() {
    common::logs_entries_round().await;
}
