//! Where a command writes. The binary uses the real stdout/stderr; tests capture both.

use std::sync::{Arc, Mutex};

pub trait Io: Send {
    fn out(&mut self, text: &str);
    fn err(&mut self, text: &str);
    /// A writer another task can print to (the "still working" lines of a long operation).
    fn shared_log(&self) -> Arc<dyn Fn(&str) + Send + Sync>;

    fn log(&mut self, line: &str) {
        self.out(&format!("{line}\n"));
    }
    fn error(&mut self, line: &str) {
        self.err(&format!("{line}\n"));
    }
}

pub struct StdIo;

impl Io for StdIo {
    fn out(&mut self, text: &str) {
        use std::io::Write;
        let mut o = std::io::stdout().lock();
        // A closed pipe (`envkit logs tail x | head`) ends the output quietly, like node's EPIPE.
        let _ = o.write_all(text.as_bytes());
        let _ = o.flush();
    }
    fn err(&mut self, text: &str) {
        use std::io::Write;
        let _ = std::io::stderr().lock().write_all(text.as_bytes());
    }
    fn shared_log(&self) -> Arc<dyn Fn(&str) + Send + Sync> {
        Arc::new(|line| println!("{line}"))
    }
}

/// Captures what a command printed.
#[derive(Clone, Default)]
pub struct BufIo {
    pub stdout: Arc<Mutex<String>>,
    pub stderr: Arc<Mutex<String>>,
}

impl BufIo {
    pub fn stdout(&self) -> String {
        self.stdout.lock().map(|s| s.clone()).unwrap_or_default()
    }
    pub fn stderr(&self) -> String {
        self.stderr.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

impl Io for BufIo {
    fn out(&mut self, text: &str) {
        if let Ok(mut s) = self.stdout.lock() {
            s.push_str(text);
        }
    }
    fn err(&mut self, text: &str) {
        if let Ok(mut s) = self.stderr.lock() {
            s.push_str(text);
        }
    }
    fn shared_log(&self) -> Arc<dyn Fn(&str) + Send + Sync> {
        let out = self.stdout.clone();
        Arc::new(move |line| {
            if let Ok(mut s) = out.lock() {
                s.push_str(line);
                s.push('\n');
            }
        })
    }
}
