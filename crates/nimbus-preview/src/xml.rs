//! A small bounded XML event scanner for Office Open XML and OpenDocument files. It
//! handles comments, CDATA, processing instructions, quoted attributes and the five
//! predefined entities plus numeric character references. Names are reduced to their
//! local part so `w:p` and `a:p` both read as `p`.

/// One scanned XML event.
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// An opening or self-closing tag.
    Start {
        /// Local tag name.
        name: String,
        /// Local attribute names and decoded values.
        attrs: Vec<(String, String)>,
        /// The tag ended with `/>`.
        self_closing: bool,
    },
    /// A closing tag.
    End {
        /// Local tag name.
        name: String,
    },
    /// Character data with entities decoded.
    Text(String),
}

/// Streams events from an XML string.
pub struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    /// A reader over `xml`.
    pub fn new(xml: &'a str) -> Self {
        Reader {
            bytes: xml.as_bytes(),
            pos: 0,
        }
    }

    /// The next event, or `None` at the end of input.
    pub fn next(&mut self) -> Option<Result<Event, String>> {
        loop {
            if self.pos >= self.bytes.len() {
                return None;
            }
            let rest = &self.bytes[self.pos..];
            let Some(open) = rest.iter().position(|b| *b == b'<') else {
                let text = decode_entities(&String::from_utf8_lossy(rest));
                self.pos = self.bytes.len();
                return Some(Ok(Event::Text(text)));
            };
            if open > 0 {
                let text = decode_entities(&String::from_utf8_lossy(&rest[..open]));
                self.pos += open;
                return Some(Ok(Event::Text(text)));
            }
            // Now at `<`.
            if rest.starts_with(b"<!--") {
                let Some(end) = find(&rest[4..], b"-->") else {
                    return Some(Err("Unclosed XML comment".into()));
                };
                self.pos += 4 + end + 3;
                continue;
            }
            if rest.starts_with(b"<![CDATA[") {
                let Some(end) = find(&rest[9..], b"]]>") else {
                    return Some(Err("Unclosed XML CDATA section".into()));
                };
                let text = String::from_utf8_lossy(&rest[9..9 + end]).into_owned();
                self.pos += 9 + end + 3;
                return Some(Ok(Event::Text(text)));
            }
            if rest.starts_with(b"<?") {
                let Some(end) = find(&rest[2..], b"?>") else {
                    return Some(Err("Unclosed XML processing instruction".into()));
                };
                self.pos += 2 + end + 2;
                continue;
            }
            if rest.starts_with(b"<!") {
                let Some(end) = find(&rest[2..], b">") else {
                    return Some(Err("Unclosed XML declaration".into()));
                };
                self.pos += 2 + end + 1;
                continue;
            }
            // Find the tag end, skipping `>` inside quotes.
            let mut quote: Option<u8> = None;
            let mut end = None;
            for (index, byte) in rest.iter().enumerate().skip(1) {
                match quote {
                    Some(q) if *byte == q => quote = None,
                    Some(_) => {}
                    None if *byte == b'"' || *byte == b'\'' => quote = Some(*byte),
                    None if *byte == b'>' => {
                        end = Some(index);
                        break;
                    }
                    None => {}
                }
            }
            let Some(end) = end else {
                return Some(Err("Unclosed XML tag".into()));
            };
            let inner = String::from_utf8_lossy(&rest[1..end]);
            self.pos += end + 1;
            let inner = inner.trim();
            if inner.is_empty() {
                continue;
            }
            if let Some(name) = inner.strip_prefix('/') {
                return Some(Ok(Event::End {
                    name: local_name(name.trim()),
                }));
            }
            let mut body = inner;
            let self_closing = body.ends_with('/');
            if self_closing {
                body = body[..body.len() - 1].trim_end();
            }
            // Split the tag name from the attributes.
            let split = body.find(|c: char| c.is_whitespace()).unwrap_or(body.len());
            let name = local_name(&body[..split]);
            let attrs = parse_attrs(&body[split..]);
            if name.is_empty() {
                continue;
            }
            return Some(Ok(Event::Start {
                name,
                attrs,
                self_closing,
            }));
        }
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn local_name(name: &str) -> String {
    name.rsplit(':').next().unwrap_or(name).to_string()
}

fn parse_attrs(text: &str) -> Vec<(String, String)> {
    let bytes = text.as_bytes();
    let mut attrs = Vec::new();
    let mut pos = 0usize;
    while pos < bytes.len() {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        let start = pos;
        while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() && bytes[pos] != b'=' {
            pos += 1;
        }
        if pos == start {
            pos += 1;
            continue;
        }
        let name = local_name(&text[start..pos]);
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        let mut value = String::new();
        if pos < bytes.len() && bytes[pos] == b'=' {
            pos += 1;
            while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                pos += 1;
            }
            if pos < bytes.len() && (bytes[pos] == b'"' || bytes[pos] == b'\'') {
                let quote = bytes[pos];
                pos += 1;
                let value_start = pos;
                while pos < bytes.len() && bytes[pos] != quote {
                    pos += 1;
                }
                value = decode_entities(&text[value_start..pos]);
                if pos < bytes.len() {
                    pos += 1;
                }
            } else {
                let value_start = pos;
                while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() {
                    pos += 1;
                }
                value = decode_entities(&text[value_start..pos]);
            }
        }
        if !name.is_empty() {
            attrs.push((name, value));
        }
    }
    attrs
}

/// Decodes the predefined XML entities and numeric references. Unknown references stay
/// as written.
pub fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find(';').filter(|end| *end <= 12) else {
            out.push('&');
            rest = after;
            continue;
        };
        let entity = &after[..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            other if other.starts_with("#x") || other.starts_with("#X") => {
                u32::from_str_radix(&other[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            other if other.starts_with('#') => {
                other[1..].parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        match decoded {
            Some(ch) => out.push(ch),
            None => {
                out.push('&');
                out.push_str(entity);
                out.push(';');
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_attributes_and_entities_are_scanned() {
        let mut reader = Reader::new(
            "<?xml version=\"1.0\"?><w:p a=\"1 &amp; 2\"><w:t>Hi &lt;there&gt; &#65;&#x42;</w:t><w:br/></w:p>",
        );
        let mut tags = Vec::new();
        let mut text = String::new();
        while let Some(event) = reader.next() {
            match event.expect("event") {
                Event::Start {
                    name,
                    attrs,
                    self_closing,
                } => {
                    if name == "p" {
                        assert_eq!(attrs, vec![("a".into(), "1 & 2".into())]);
                    }
                    tags.push((name, self_closing));
                }
                Event::End { name } => tags.push((name, false)),
                Event::Text(value) => text.push_str(&value),
            }
        }
        assert_eq!(text, "Hi <there> AB");
        assert!(tags.contains(&("p".to_string(), false)));
        assert!(tags.contains(&("t".to_string(), false)));
        assert!(tags.contains(&("br".to_string(), true)));
    }

    #[test]
    fn comments_and_cdata_are_handled() {
        let mut reader = Reader::new("<a><!-- ignore --><![CDATA[x < y]]></a>");
        let mut text = String::new();
        let mut count = 0;
        while let Some(event) = reader.next() {
            if let Event::Text(value) = event.expect("event") {
                text.push_str(&value);
            } else {
                count += 1;
            }
        }
        assert_eq!(text, "x < y");
        assert_eq!(count, 2);
    }

    #[test]
    fn broken_xml_is_an_error() {
        let mut reader = Reader::new("<a");
        assert!(reader.next().is_some_and(|event| event.is_err()));
    }
}
