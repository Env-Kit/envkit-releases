//! Live progress for a running op: the daemon scopes each request in a `Sink`, and code that
//! reports progress (an import's lines, nvm's streamed output) sends each line as an
//! `Event::Progress` as it happens. The op's result still carries the whole list, so a client
//! that missed events (or never listened) loses nothing.
use serde::Serialize;
use tokio::sync::broadcast;

use crate::services::supervisor::Event;

/// One progress line of an op. `opId` is the caller's id from the request params, so a client
/// can tell its own op's lines from another window's.
#[derive(Debug, Clone, Serialize)]
pub struct ProgressEvent {
    pub op: String,
    #[serde(rename = "opId")]
    pub op_id: Option<String>,
    pub message: String,
    pub percent: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct Sink {
    tx: broadcast::Sender<Event>,
    op: String,
    op_id: Option<String>,
}

tokio::task_local! {
    static SINK: Sink;
}

impl Sink {
    pub fn new(tx: broadcast::Sender<Event>, op: &str, op_id: Option<String>) -> Self {
        Self { tx, op: op.to_string(), op_id }
    }

    pub fn send(&self, message: &str, percent: Option<f64>) {
        // No subscriber is fine: the lines are in the result too.
        let _ = self.tx.send(Event::Progress(ProgressEvent { op: self.op.clone(), op_id: self.op_id.clone(), message: message.to_string(), percent }));
    }
}

/// The running op's sink, when called inside `scope` on the op's own task. A blocking task
/// doesn't see it: take it with `current()` first and move it in (as `Progress` does).
pub fn current() -> Option<Sink> {
    SINK.try_with(Sink::clone).ok()
}

pub async fn scope<F: std::future::Future>(sink: Sink, f: F) -> F::Output {
    SINK.scope(sink, f).await
}

/// An op's lines, in order, each also sent live to the op's sink (taken when it is made, on the
/// op's task). Cheap to clone into a blocking task; outside an op it only records.
#[derive(Debug, Clone)]
pub struct Recorder(std::sync::Arc<std::sync::Mutex<Vec<String>>>, Option<Sink>);

impl Default for Recorder {
    fn default() -> Self {
        Self(std::sync::Arc::default(), current())
    }
}

impl Recorder {
    pub fn say(&self, message: &str, percent: Option<f64>) {
        use crate::base::sync::Lock;
        if let Some(s) = &self.1 {
            s.send(message, percent);
        }
        self.0.guard().push(message.to_string());
    }

    pub fn lines(&self) -> Vec<String> {
        use crate::base::sync::Lock;
        self.0.guard().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sends_inside_the_scope_only() {
        let (tx, mut rx) = broadcast::channel(8);
        assert!(current().is_none());
        scope(Sink::new(tx, "sites.migrateFromLaragon", Some("op-1".into())), async {
            // Taken on the op's task, it still sends from a blocking thread.
            let s = current().unwrap();
            tokio::task::spawn_blocking(move || s.send("Linking blog…", None)).await.unwrap();
        })
        .await;
        let Event::Progress(p) = rx.recv().await.unwrap() else { panic!("not a progress event") };
        assert_eq!((p.op.as_str(), p.op_id.as_deref(), p.message.as_str()), ("sites.migrateFromLaragon", Some("op-1"), "Linking blog…"));
        let json = serde_json::to_value(Event::Progress(p)).unwrap();
        assert_eq!(json["type"], "progress");
        assert_eq!(json["data"]["opId"], "op-1");
    }

    #[tokio::test]
    async fn a_recorder_keeps_and_sends_its_lines() {
        let (tx, mut rx) = broadcast::channel(8);
        // Outside an op it only records.
        let quiet = Recorder::default();
        quiet.say("kept", None);
        assert_eq!(quiet.lines(), ["kept"]);
        let lines = scope(Sink::new(tx, "services.install", Some("op-2".into())), async {
            let r = Recorder::default();
            let r2 = r.clone();
            tokio::task::spawn_blocking(move || r2.say("Downloading… 1.0 KB / 2.0 KB", Some(35.0))).await.unwrap();
            r.say("Extracting archive…", Some(72.0));
            r.lines()
        })
        .await;
        assert_eq!(lines, ["Downloading… 1.0 KB / 2.0 KB", "Extracting archive…"]);
        for (msg, pct) in [("Downloading… 1.0 KB / 2.0 KB", 35.0), ("Extracting archive…", 72.0)] {
            let Event::Progress(p) = rx.recv().await.unwrap() else { panic!("not a progress event") };
            assert_eq!((p.op.as_str(), p.op_id.as_deref(), p.message.as_str(), p.percent), ("services.install", Some("op-2"), msg, Some(pct)));
        }
    }
}
