use serde_json::{Value, json};
use tokio::time::Instant;

/// Records when things happened, but never what was said. Callers pass numbers
/// and fixed names. Server IDs are replaced by `r1`, `r2` and so on.
pub struct Trace {
    started: Instant,
    replies: Vec<String>,
    events: Vec<Value>,
}

impl Trace {
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            replies: Vec::new(),
            events: Vec::new(),
        }
    }

    /// `fields` must be an object.
    pub fn record(&mut self, event: &str, mut fields: Value) {
        fields["at_ms"] = json!(self.started.elapsed().as_millis() as u64);
        fields["event"] = json!(event);
        self.events.push(fields);
    }

    pub fn record_reply(&mut self, event: &str, response_id: &str, mut fields: Value) {
        fields["reply"] = json!(self.alias(response_id));
        self.record(event, fields);
    }

    pub fn alias(&mut self, response_id: &str) -> String {
        let known = self.replies.iter().position(|id| id == response_id);
        let index = known.unwrap_or_else(|| {
            self.replies.push(response_id.to_owned());
            self.replies.len() - 1
        });
        format!("r{}", index + 1)
    }

    pub fn into_events(self) -> Vec<Value> {
        self.events
    }
}
