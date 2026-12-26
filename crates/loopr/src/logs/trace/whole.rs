//! The data of a line, whole, for `--full`. Text with line breaks is printed
//! as it reads, not as a JSON string full of `\n`.

use serde_json::Value;

/// Append `value` below `indent` spaces. Nothing is cut.
pub(super) fn push(out: &mut String, value: &Value, indent: usize) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                entry(out, &format!("{}:", printable(key)), value, indent);
            }
        }
        Value::Array(items) => {
            for item in items {
                entry(out, "-", item, indent);
            }
        }
        scalar => entry(out, "", scalar, indent),
    }
}

fn entry(out: &mut String, label: &str, value: &Value, indent: usize) {
    let pad = " ".repeat(indent);
    let space = if label.is_empty() { "" } else { " " };
    match value {
        Value::Object(map) if !map.is_empty() => {
            out.push_str(&format!("{pad}{label}\n"));
            push(out, value, indent + 2);
        }
        Value::Array(items) if !items.is_empty() => {
            out.push_str(&format!("{pad}{label}\n"));
            push(out, value, indent + 2);
        }
        Value::String(text) if text.contains('\n') => {
            out.push_str(&format!("{pad}{label}{space}|\n"));
            for line in text.lines() {
                out.push_str(&format!("{pad}  {}\n", printable(line)));
            }
        }
        Value::String(text) => out.push_str(&format!("{pad}{label}{space}{}\n", printable(text))),
        other => out.push_str(&format!("{pad}{label}{space}{other}\n")),
    }
}

/// The text with its control characters spelled out, so that the output of a
/// command cannot drive the terminal.
fn printable(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() && c != '\t' {
                c.escape_default().to_string()
            } else {
                c.to_string()
            }
        })
        .collect()
}
