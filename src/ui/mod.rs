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
        .filter(|c| *c == '\n' || (!c.is_control() && !matches!(*c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')))
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn terminal_text_preserves_document_lines_and_removes_direction_controls() {
        assert_eq!(
            super::safe("first\nsecond\u{202e}!\u{2069}\u{7}"),
            "first\nsecond!"
        );
    }
}
