//! Reads the small XML documents players send, as a flat list of elements with their text.

use quick_xml::{Reader, events::Event};

use crate::{Error, Result};

const MAX_DEPTH: usize = 32;
const MAX_NODES: usize = 20_000;

/// An element and the text directly in it. `path` runs from the root, by local names.
pub struct Node {
    pub path: Vec<String>,
    pub text: String,
}

impl Node {
    pub fn name(&self) -> &str {
        self.path.last().map_or("", String::as_str)
    }
}

fn local(name: &str) -> String {
    name.rsplit(':').next().unwrap_or_default().to_owned()
}

/// Every element, children before the parent that holds them. Entities other than the five
/// standard ones and character references are dropped, and a document type is refused.
pub fn elements(xml: &str) -> Result<Vec<Node>> {
    let mut reader = Reader::from_str(xml);
    let mut stack: Vec<(String, String)> = Vec::new();
    let mut nodes = Vec::new();
    let bad = |why: &str| Error::Invalid(why.to_owned());
    loop {
        match reader.read_event().map_err(|_| bad("badly formed XML"))? {
            Event::Start(start) => {
                if stack.len() >= MAX_DEPTH {
                    return Err(bad("too deeply nested"));
                }
                stack.push((local(start.name().as_ref()), String::new()));
            }
            Event::Empty(start) => {
                let mut path: Vec<String> = stack.iter().map(|(name, _)| name.clone()).collect();
                path.push(local(start.name().as_ref()));
                nodes.push(Node { path, text: String::new() });
            }
            Event::End(_) => {
                let path: Vec<String> = stack.iter().map(|(name, _)| name.clone()).collect();
                let Some((_, text)) = stack.pop() else {
                    return Err(bad("badly formed XML"));
                };
                nodes.push(Node { path, text: text.trim().to_owned() });
            }
            Event::Text(text) => {
                if let Some((_, buffer)) = stack.last_mut() {
                    buffer.push_str(&text.xml10_content());
                }
            }
            Event::CData(data) => {
                if let Some((_, buffer)) = stack.last_mut() {
                    buffer.push_str(&data.xml10_content());
                }
            }
            Event::GeneralRef(reference) => {
                let Some((_, buffer)) = stack.last_mut() else {
                    continue;
                };
                if let Ok(Some(c)) = reference.resolve_char_ref() {
                    buffer.push(c);
                } else {
                    match &*reference.xml10_content() {
                        "amp" => buffer.push('&'),
                        "lt" => buffer.push('<'),
                        "gt" => buffer.push('>'),
                        "quot" => buffer.push('"'),
                        "apos" => buffer.push('\''),
                        _ => {}
                    }
                }
            }
            Event::DocType(_) => return Err(bad("a document type isn't allowed")),
            Event::Eof => break,
            _ => {}
        }
        if nodes.len() > MAX_NODES {
            return Err(bad("too large"));
        }
    }
    if !stack.is_empty() {
        return Err(bad("badly formed XML"));
    }
    Ok(nodes)
}

/// The speakers in a Sonos system's account of its groups, by unique id, and whether each is hidden
/// as part of another, such as the second of a stereo pair.
pub fn group_members(xml: &str) -> Result<Vec<(String, bool)>> {
    let mut reader = Reader::from_str(xml);
    let mut members = Vec::new();
    let bad = |why: &str| Error::Invalid(why.to_owned());
    loop {
        match reader.read_event().map_err(|_| bad("badly formed XML"))? {
            Event::Start(element) | Event::Empty(element) => {
                if !matches!(local(element.name().as_ref()).as_str(), "ZoneGroupMember" | "Satellite") {
                    continue;
                }
                let (mut id, mut hidden) = (String::new(), false);
                for attribute in element.attributes().flatten() {
                    match local(attribute.key.as_ref()).as_str() {
                        "UUID" => id = attribute.value.to_string(),
                        "Invisible" => hidden = attribute.value == "1",
                        _ => {}
                    }
                }
                members.push((id, hidden));
            }
            Event::DocType(_) => return Err(bad("a document type isn't allowed")),
            Event::Eof => return Ok(members),
            _ => {}
        }
        if members.len() > MAX_NODES {
            return Err(bad("too large"));
        }
    }
}

/// Makes text safe to put in an XML document, as text or an attribute.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // Characters XML 1.0 can't hold at all.
            c if (c < ' ' && !matches!(c, '\t' | '\n' | '\r')) || c == '\u{fffe}' || c == '\u{ffff}' => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_text_with_entities_and_namespaces() {
        let nodes =
            elements(r#"<?xml version="1.0"?><a:r xmlns:a="x"><n>Kitchen &amp; Den &#233;</n><e/></a:r>"#).unwrap();
        let n = nodes.iter().find(|n| n.name() == "n").unwrap();
        assert_eq!(n.text, "Kitchen & Den é");
        assert_eq!(n.path, ["r", "n"]);
        assert!(nodes.iter().any(|n| n.name() == "e"));
    }

    #[test]
    fn finds_the_hidden_speakers_of_a_group() {
        let members = group_members(
            r#"<ZoneGroupState><ZoneGroups><ZoneGroup Coordinator="A"><ZoneGroupMember UUID="A" ZoneName="Bed"/>
            <ZoneGroupMember UUID="B" Invisible="1"/><ZoneGroupMember UUID="C"><Satellite UUID="D" Invisible="1"/>
            </ZoneGroupMember></ZoneGroup></ZoneGroups></ZoneGroupState>"#,
        )
        .unwrap();
        let hidden: Vec<_> = members.iter().filter(|(_, hidden)| *hidden).map(|(id, _)| id.as_str()).collect();
        assert_eq!(members.len(), 4);
        assert_eq!(hidden, ["B", "D"]);
    }

    #[test]
    fn refuses_a_document_type_and_broken_xml() {
        assert!(elements("<!DOCTYPE a [<!ENTITY x 'y'>]><a>&x;</a>").is_err());
        assert!(elements("<a><b></a>").is_err());
        assert!(elements("<a>").is_err());
    }

    #[test]
    fn escapes_what_would_break_a_document() {
        assert_eq!(escape("A&B <\"c\"> 'd'\u{1}"), "A&amp;B &lt;&quot;c&quot;&gt; &apos;d&apos;");
    }
}
