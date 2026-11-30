pub mod cli;
mod rpc;
mod tui;

use serde_json::Value;

pub fn text(value: &Value) -> String {
    match value {
        Value::String(value) => safe(value),
        other => safe(&serde_json::to_string_pretty(other).unwrap_or_default()),
    }
}

/// Preserve line breaks when rendering documents while removing terminal control bytes.
pub fn safe(s: &str) -> String {
    s.chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect()
}
