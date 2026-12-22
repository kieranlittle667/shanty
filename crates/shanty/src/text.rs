//! Turning server data into what is read out.

use serde_json::Value;

/// Server text on one line, without control or direction-changing characters.
pub fn clean(value: &str) -> String {
    value
        .chars()
        .map(|c| if matches!(c, '\n' | '\r' | '\t') { ' ' } else { c })
        .filter(|c| !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect()
}

/// Joins the parts that aren't empty.
pub fn join(parts: &[String]) -> String {
    clean(&parts.iter().filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>().join(", "))
}

/// `3:05` or `1:02:09`.
pub fn clock(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// Reads `90`, `1:30` or `1:02:09` as seconds.
pub fn parse_clock(text: &str) -> Option<u64> {
    let parts: Vec<_> = text.trim().split(':').collect();
    if parts.len() > 3 {
        return None;
    }
    parts.iter().try_fold(0u64, |total, part| total.checked_mul(60)?.checked_add(part.parse().ok()?))
}

pub fn count(number: i64, one: &str, many: &str) -> String {
    format!("{number} {}", if number == 1 { one } else { many })
}

/// HTML from outside services, as plain text. Nothing in it is ever rendered or followed.
pub fn strip_html(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        let (before, from) = rest.split_at(at);
        out.push_str(before);
        // Plain text, such as lyrics, can hold a `<` that starts no tag.
        let tag = from[1..].starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'));
        match from.find('>').filter(|_| tag) {
            Some(end) => {
                if from[1..end].get(..2).is_some_and(|name| name.eq_ignore_ascii_case("br")) {
                    out.push('\n');
                }
                rest = &from[end + 1..];
            }
            None => {
                out.push('<');
                rest = &from[1..];
            }
        }
    }
    out.push_str(rest);
    for (entity, plain) in
        [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'"), ("&nbsp;", " "), ("&amp;", "&")]
    {
        out = out.replace(entity, plain);
    }
    out.chars().filter(|c| *c == '\n' || !c.is_control()).collect::<String>().trim().to_owned()
}

/// `samplingRate` as "Sampling rate".
fn heading(key: &str) -> String {
    let mut out = String::new();
    for (i, c) in key.chars().enumerate() {
        if i == 0 {
            out.extend(c.to_uppercase());
        } else if c.is_uppercase() {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else if c == '_' {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

fn is_secret(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    ["password", "secret", "token", "apikey", "api_key"].iter().any(|s| key.contains(s)) && key != "hasapikey"
}

/// Every filled-in field of a value, one "Name: value" line each, for a details window.
pub fn details(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, "", value, 0);
    out
}

fn write_value(out: &mut String, name: &str, value: &Value, depth: usize) {
    // Deeply nested data is not worth reading, and bounds recursion.
    if depth > 6 {
        return;
    }
    let indent = "  ".repeat(depth.saturating_sub(1));
    let mut line = |text: &str| {
        out.push_str(&indent);
        if !name.is_empty() {
            out.push_str(&heading(name));
            out.push_str(": ");
        }
        out.push_str(text);
        out.push('\n');
    };
    match value {
        _ if is_secret(name) => {}
        // Zero is how the server says it doesn't know these.
        Value::Number(n) if matches!(name, "bpm" | "bitDepth") && n.as_i64() == Some(0) => {}
        Value::Null => {}
        Value::Bool(b) => line(if *b { "yes" } else { "no" }),
        Value::Number(n) => line(&n.to_string()),
        Value::String(s) if s.is_empty() => {}
        Value::String(s) => line(&clean(s)),
        Value::Array(items) if items.is_empty() => {}
        Value::Array(items) if items.iter().all(|i| i.is_string() || i.is_number()) => {
            let parts: Vec<_> = items.iter().map(|i| i.as_str().map_or_else(|| i.to_string(), str::to_owned)).collect();
            line(&join(&parts));
        }
        Value::Array(items) => {
            line(&count(items.len() as i64, "entry", "entries"));
            for item in items.iter().take(200) {
                write_value(out, "", item, depth + 1);
            }
        }
        Value::Object(map) if map.values().all(Value::is_null) => {}
        Value::Object(map) => {
            if !name.is_empty() {
                line("");
            }
            for (key, item) in map {
                write_value(out, key, item, depth + 1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn clocks_round_trip() {
        assert_eq!(clock(185), "3:05");
        assert_eq!(clock(3729), "1:02:09");
        assert_eq!(parse_clock("1:02:09"), Some(3729));
        assert_eq!(parse_clock("90"), Some(90));
        assert_eq!(parse_clock("a:1"), None);
        assert_eq!(parse_clock("1:1:1:1"), None);
    }

    #[test]
    fn details_leave_out_secrets_and_empties() {
        let text = details(&json!({"userName": "a", "password": "p", "token": "t", "apiKey": "k", "email": ""}));
        assert_eq!(text, "User name: a\n");
    }

    #[test]
    fn html_is_reduced_to_text() {
        assert_eq!(strip_html("A <a href=\"x\">link</a> &amp; <script>b</script>"), "A link & b");
        assert_eq!(strip_html("one<br>two<BR />three"), "one\ntwo\nthree");
        assert_eq!(strip_html("I <3 you\nand 1 < 2 > 0, <b"), "I <3 you\nand 1 < 2 > 0, <b");
        assert_eq!(clean("a\u{202e}b\nc"), "ab c");
    }
}
