//! Windows (#203, #206): what the restricted launch starts gets a hidden console, and the console
//! programs it starts in turn share it instead of opening console windows of their own. Both ways a
//! launcher can be started: with a hidden console (CREATE_NO_WINDOW, how the supervisor starts it)
//! and with none at all (DETACHED_PROCESS), where it relaunches itself with a hidden console first.
//! With no console at all, each console child would get a visible window.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// cmd.exe (console) starting ping.exe (console) under the restricted launch, checked while ping
/// runs: one console host in the whole tree, parented by a launcher (envkitd.exe).
fn check(mut launcher: Command, how: &str) {
    let mut child = launcher.args(["cmd.exe", "/d", "/c", "ping -n 8 127.0.0.1 >nul"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let root = child.id();
    let until = Instant::now() + Duration::from_secs(15);
    let (tree, hosts) = loop {
        let (tree, hosts) = common::console_hosts_under(root);
        if tree.iter().any(|(_, n)| n == "ping.exe") {
            break (tree, hosts);
        }
        assert!(Instant::now() < until, "{how}: ping.exe never started under the launcher: {tree:?}");
        std::thread::sleep(Duration::from_millis(100));
    };
    eprintln!("{how}: tree {tree:?}, console hosts under {hosts:?}");
    assert_eq!(hosts.len(), 1, "{how}: one hidden console for the whole tree: {hosts:?} in {tree:?}");
    assert_eq!(hosts[0].1, "envkitd.exe", "{how}: the console belongs to a launcher, not to cmd/ping: {hosts:?}");
    let status = child.wait().unwrap();
    assert!(status.success(), "{how}: the program's exit code comes back: {status}");
}

/// The program's exit code comes back through the launcher (and through its relaunched copy).
fn forwards_exit_code(mut launcher: Command, how: &str) {
    let status = launcher.args(["cmd.exe", "/d", "/c", "exit 7"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap();
    assert_eq!(status.code(), Some(7), "{how}: {status}");
}

fn detached() -> Command {
    let mut cmd = Command::new(common::envkitd());
    cmd.arg(envkit_platform::restricted::MARKER).creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    cmd
}

#[test]
fn the_restricted_program_and_its_children_share_one_hidden_console() {
    check(common::restricted_launcher(), "launcher with a hidden console");
    check(detached(), "launcher without a console");
    forwards_exit_code(common::restricted_launcher(), "launcher with a hidden console");
    forwards_exit_code(detached(), "launcher without a console");
}
