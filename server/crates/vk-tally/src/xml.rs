//! A small element tree for Tally replies.
//!
//! Tally replies are modest in shape but not always clean: they can arrive as UTF-16 with a
//! byte-order mark, as UTF-8, or (older Tally.ERP 9 setups) as Windows-1252, and they can carry
//! control characters such as `&#4;` that strict XML parsers reject. `decode` and `sanitize`
//! deal with that before parsing.

use quick_xml::Reader;
use quick_xml::events::Event;

use crate::error::{Result, TallyError};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Node {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub text: String,
    pub children: Vec<Node>,
}

impl Node {
    /// First child with this tag name (Tally tags are upper case; matching ignores case).
    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(name))
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> + 'a {
        self.children
            .iter()
            .filter(move |c| c.name.eq_ignore_ascii_case(name))
    }

    /// Trimmed text of a child, or None when missing or blank.
    pub fn text_of(&self, name: &str) -> Option<&str> {
        self.child(name)
            .map(|c| c.text.trim())
            .filter(|t| !t.is_empty())
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// Depth-first search for the first descendant with this tag name.
    pub fn find(&self, name: &str) -> Option<&Node> {
        for c in &self.children {
            if c.name.eq_ignore_ascii_case(name) {
                return Some(c);
            }
            if let Some(n) = c.find(name) {
                return Some(n);
            }
        }
        None
    }
}

/// Turn the raw bytes of a reply into text, whatever encoding Tally used.
pub fn decode(bytes: &[u8]) -> String {
    if let Some((enc, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        let (text, _) = enc.decode_without_bom_handling(&bytes[bom_len..]);
        return text.into_owned();
    }
    // UTF-16 without a BOM: every other byte of plain ASCII markup is zero.
    if bytes.len() >= 4 && bytes[0] == b'<' && bytes[1] == 0 {
        let (text, _) = encoding_rs::UTF_16LE.decode_without_bom_handling(bytes);
        return text.into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned(),
    }
}

/// Remove characters XML 1.0 does not allow, written raw or as character references.
pub fn sanitize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find("&#") {
        out.extend(rest[..pos].chars().filter(|c| allowed(*c)));
        let tail = &rest[pos..];
        match tail.find(';') {
            Some(end) if end <= 10 => {
                let body = &tail[2..end];
                let code = if let Some(hex) = body.strip_prefix(['x', 'X']) {
                    u32::from_str_radix(hex, 16).ok()
                } else {
                    body.parse::<u32>().ok()
                };
                match code.and_then(char::from_u32) {
                    Some(c) if allowed(c) => out.push_str(&tail[..=end]),
                    Some(_) => {}
                    None => out.push_str(&tail[..=end]),
                }
                rest = &tail[end + 1..];
            }
            _ => {
                out.push_str("&#");
                rest = &tail[2..];
            }
        }
    }
    out.extend(rest.chars().filter(|c| allowed(*c)));
    out
}

fn allowed(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r') || (c >= ' ' && c != '\u{FFFE}' && c != '\u{FFFF}')
}

/// Parse a reply into a tree. The returned node is a synthetic root holding the top elements.
pub fn parse(bytes: &[u8]) -> Result<Node> {
    parse_str(&decode(bytes))
}

pub fn parse_str(text: &str) -> Result<Node> {
    let clean = sanitize(text);
    let mut reader = Reader::from_str(&clean);
    reader.config_mut().trim_text(false);
    let mut stack: Vec<Node> = vec![Node::default()];
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => stack.push(element(&e)?),
            Ok(Event::Empty(e)) => {
                let n = element(&e)?;
                stack.last_mut().expect("root").children.push(n);
            }
            Ok(Event::End(_)) => {
                if stack.len() < 2 {
                    return Err(TallyError::BadReply("unbalanced end tag".into()));
                }
                let n = stack.pop().expect("node");
                stack.last_mut().expect("parent").children.push(n);
            }
            Ok(Event::Text(t)) => {
                let s = t
                    .unescape()
                    .map_err(|e| TallyError::BadReply(format!("bad text: {e}")))?;
                stack.last_mut().expect("node").text.push_str(&s);
            }
            Ok(Event::CData(t)) => {
                let s = String::from_utf8_lossy(&t.into_inner()).into_owned();
                stack.last_mut().expect("node").text.push_str(&s);
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => {
                return Err(TallyError::BadReply(format!(
                    "at byte {}: {e}",
                    reader.buffer_position()
                )));
            }
        }
    }
    if stack.len() != 1 {
        return Err(TallyError::BadReply("reply ended early".into()));
    }
    Ok(stack.pop().expect("root"))
}

fn element(e: &quick_xml::events::BytesStart<'_>) -> Result<Node> {
    let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
    let mut attrs = Vec::new();
    for a in e.attributes().with_checks(false) {
        let a = a.map_err(|e| TallyError::BadReply(format!("bad attribute: {e}")))?;
        let key = String::from_utf8_lossy(a.key.as_ref()).into_owned();
        let val = a
            .unescape_value()
            .map(|v| v.into_owned())
            .unwrap_or_else(|_| String::from_utf8_lossy(&a.value).into_owned());
        attrs.push((key, val));
    }
    Ok(Node {
        name,
        attrs,
        ..Default::default()
    })
}

/// Escape text for use inside a request.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_control_characters_tally_sometimes_sends() {
        let t = parse_str("<A><B>x&#4;y</B><C>a\u{1}b &amp; c&#10;</C></A>").unwrap();
        let a = t.child("A").unwrap();
        assert_eq!(a.text_of("B"), Some("xy"));
        assert_eq!(a.child("C").unwrap().text, "ab & c\n");
    }

    #[test]
    fn reads_utf16_with_bom_and_windows_1252() {
        let s = "<A N=\"Café\">₹ 10</A>";
        let mut bytes = vec![0xFF, 0xFE];
        for u in s.encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        let t = parse(&bytes).unwrap();
        assert_eq!(t.child("A").unwrap().attr("n"), Some("Café"));
        assert_eq!(t.child("A").unwrap().text, "₹ 10");

        let t = parse(b"<A>Caf\xe9</A>").unwrap();
        assert_eq!(t.child("A").unwrap().text, "Café");
    }

    #[test]
    fn escapes_request_text() {
        assert_eq!(escape("A & B <Pvt>"), "A &amp; B &lt;Pvt&gt;");
    }
}
