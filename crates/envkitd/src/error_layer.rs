//! The daemon's ERROR lines as error reports: Electron forwards every main/engine console.error
//! to error-reporter.ts (logger.ts initErrorLogging). Here a `tracing` ERROR event is that
//! console.error; warnings never report, so the reporter's own warnings can't loop.

use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::{Context, Layer};

pub struct ErrorReportLayer;

#[derive(Default)]
struct Message(String);

impl Visit for Message {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        } else {
            self.0.push_str(&format!(" {}={value:?}", field.name()));
        }
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.0 = value.to_string();
        } else {
            self.0.push_str(&format!(" {}={value}", field.name()));
        }
    }
}

impl<S: Subscriber> Layer<S> for ErrorReportLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        if *event.metadata().level() != Level::ERROR {
            return;
        }
        let mut m = Message::default();
        event.record(&mut m);
        let _ = envkit_core::app::error_report::report(envkit_core::app::error_report::Report { source: "console.error".into(), message: m.0, ..Default::default() });
    }
}
