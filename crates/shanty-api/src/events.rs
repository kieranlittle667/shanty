//! Navidrome's live event stream (server-sent events): scan progress and changed resources.

use std::io::{BufRead, BufReader, Read};

use serde_json::Value;

use crate::{Result, native::Native};

/// The longest line accepted from the stream, so a broken server can't use up memory.
const MAX_LINE: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    /// `scanStatus`, `refreshResource`, `serverStart`, `keepAlive` or `nowPlayingCount`.
    pub name: String,
    pub data: Value,
}

/// Listens until the server closes the connection or `each` returns `false`. The server sends a
/// keep-alive every 15 seconds, so `each` is called at least that often.
pub fn read_events(native: &Native, each: impl FnMut(Event) -> bool) -> Result<()> {
    let response = native.event_stream()?;
    parse(response.into_body().into_reader(), each)
}

fn parse(reader: impl Read, mut each: impl FnMut(Event) -> bool) -> Result<()> {
    let mut reader = BufReader::new(reader);
    let mut name = String::new();
    let mut data = String::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = (&mut reader).take(MAX_LINE).read_until(b'\n', &mut line)?;
        if read == 0 || line.last() != Some(&b'\n') {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end_matches(['\r', '\n']);
        if text.is_empty() {
            if !name.is_empty() {
                let event =
                    Event { name: std::mem::take(&mut name), data: serde_json::from_str(&data).unwrap_or(Value::Null) };
                if !each(event) {
                    return Ok(());
                }
            }
            data.clear();
        } else if let Some(value) = text.strip_prefix("event:") {
            value.trim().clone_into(&mut name);
        } else if let Some(value) = text.strip_prefix("data:")
            && data.len() + value.len() <= MAX_LINE as usize
        {
            data.push_str(value.trim_start());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_split_at_blank_lines() {
        let stream = b"id: 1\nevent: scanStatus\ndata: {\"scanning\":true}\n\nevent: keepAlive\r\ndata: {}\r\n\r\n";
        let mut seen = Vec::new();
        parse(&stream[..], |e| {
            seen.push(e);
            true
        })
        .unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].name, "scanStatus");
        assert_eq!(seen[0].data["scanning"], true);
        assert_eq!(seen[1].name, "keepAlive");
    }
}
