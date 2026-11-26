//! A small reader for the XML plist `plutil -convert xml1 -o - <path>`
//! prints (the macOS software update plist, B-11 §4.5). Dates stay text,
//! so they need no JSON conversion (`plutil … json` fails on dates, K2
//! Q28) and product keys with dots stay whole. No entity other than XML's
//! five and character references is resolved; nesting is bounded.

use quick_xml::events::Event;

/// One plist value. Integers and booleans are parsed but no collector
/// reads them yet.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(super) enum PlistValue {
    Dict(Vec<(String, PlistValue)>),
    Array(Vec<PlistValue>),
    String(String),
    /// ISO 8601 text, e.g. `2026-11-09T10:11:12Z`.
    Date(String),
    Integer(i64),
    Bool(bool),
    /// `real`, `data`: not read.
    Other,
}

impl PlistValue {
    pub fn get(&self, key: &str) -> Option<&PlistValue> {
        match self {
            PlistValue::Dict(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            PlistValue::String(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_date(&self) -> Option<&str> {
        match self {
            PlistValue::Date(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_array(&self) -> Option<&[PlistValue]> {
        match self {
            PlistValue::Array(a) => Some(a),
            _ => None,
        }
    }
}

const MAX_DEPTH: usize = 32;

enum Frame {
    Dict(Vec<(String, PlistValue)>, Option<String>),
    Array(Vec<PlistValue>),
}

fn push(stack: &mut [Frame], root: &mut Option<PlistValue>, v: PlistValue) -> Result<(), ()> {
    match stack.last_mut() {
        Some(Frame::Dict(entries, key)) => {
            let k = key.take().ok_or(())?;
            entries.push((k, v));
            Ok(())
        }
        Some(Frame::Array(items)) => {
            items.push(v);
            Ok(())
        }
        None => {
            if root.is_some() {
                return Err(());
            }
            *root = Some(v);
            Ok(())
        }
    }
}

/// Parse a plist's XML. `Err` when it isn't one.
pub(super) fn parse(xml: &str) -> Result<PlistValue, ()> {
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut stack: Vec<Frame> = Vec::new();
    let mut root: Option<PlistValue> = None;
    // The scalar element being read and its text so far.
    let mut scalar: Option<(String, String)> = None;
    loop {
        let ev = reader.read_event().map_err(|_| ())?;
        match ev {
            Event::Eof => break,
            Event::Decl(_) | Event::PI(_) | Event::Comment(_) | Event::DocType(_) => {}
            Event::Start(e) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                if scalar.is_some() {
                    return Err(());
                }
                match name.as_str() {
                    "plist" => {}
                    "dict" | "array" => {
                        if stack.len() >= MAX_DEPTH {
                            return Err(());
                        }
                        if let Some(Frame::Dict(_, None)) = stack.last() {
                            return Err(());
                        }
                        stack.push(if name == "dict" { Frame::Dict(Vec::new(), None) } else { Frame::Array(Vec::new()) });
                    }
                    "key" | "string" | "date" | "integer" | "real" | "data" => scalar = Some((name, String::new())),
                    _ => return Err(()),
                }
            }
            Event::Empty(e) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                let v = match name.as_str() {
                    "true" => PlistValue::Bool(true),
                    "false" => PlistValue::Bool(false),
                    "dict" => PlistValue::Dict(Vec::new()),
                    "array" => PlistValue::Array(Vec::new()),
                    "string" => PlistValue::String(String::new()),
                    "key" => {
                        match stack.last_mut() {
                            Some(Frame::Dict(_, key @ None)) => *key = Some(String::new()),
                            _ => return Err(()),
                        }
                        continue;
                    }
                    _ => PlistValue::Other,
                };
                push(&mut stack, &mut root, v)?;
            }
            Event::Text(t) => {
                if let Some((_, text)) = scalar.as_mut() {
                    text.push_str(&t.decode().map_err(|_| ())?);
                }
            }
            Event::CData(c) => {
                if let Some((_, text)) = scalar.as_mut() {
                    text.push_str(&String::from_utf8_lossy(&c));
                }
            }
            Event::GeneralRef(r) => {
                let Some((_, text)) = scalar.as_mut() else { continue };
                if r.is_char_ref() {
                    text.push(r.resolve_char_ref().map_err(|_| ())?.ok_or(())?);
                } else {
                    let name = r.decode().map_err(|_| ())?;
                    text.push(match name.as_ref() {
                        "lt" => '<',
                        "gt" => '>',
                        "amp" => '&',
                        "quot" => '"',
                        "apos" => '\'',
                        _ => return Err(()),
                    });
                }
            }
            Event::End(e) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                if let Some((open, text)) = scalar.take() {
                    if open != name {
                        return Err(());
                    }
                    let v = match name.as_str() {
                        "key" => {
                            match stack.last_mut() {
                                Some(Frame::Dict(_, key @ None)) => *key = Some(text),
                                _ => return Err(()),
                            }
                            continue;
                        }
                        "string" => PlistValue::String(text),
                        "date" => PlistValue::Date(text.trim().to_string()),
                        "integer" => PlistValue::Integer(text.trim().parse().map_err(|_| ())?),
                        _ => PlistValue::Other,
                    };
                    push(&mut stack, &mut root, v)?;
                    continue;
                }
                match name.as_str() {
                    "plist" => {}
                    "dict" | "array" => {
                        let v = match stack.pop() {
                            Some(Frame::Dict(entries, None)) if name == "dict" => PlistValue::Dict(entries),
                            Some(Frame::Array(items)) if name == "array" => PlistValue::Array(items),
                            _ => return Err(()),
                        };
                        push(&mut stack, &mut root, v)?;
                    }
                    _ => return Err(()),
                }
            }
        }
    }
    if !stack.is_empty() || scalar.is_some() {
        return Err(());
    }
    root.ok_or(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_dicts_arrays_dates_and_entities() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>LastSuccessfulDate</key>
	<date>2026-11-20T08:00:00Z</date>
	<key>RecommendedUpdates</key>
	<array>
		<dict>
			<key>Display Name</key>
			<string>Safari &amp; WebKit</string>
			<key>Product Key</key>
			<string>MSU_UPDATE_26B131_patch_27.2.1_minor</string>
		</dict>
	</array>
	<key>Count</key>
	<integer>1</integer>
	<key>Auto</key>
	<true/>
	<key>Empty</key>
	<string/>
</dict>
</plist>"#;
        let v = parse(xml).expect("plist");
        assert_eq!(v.get("LastSuccessfulDate").and_then(PlistValue::as_date), Some("2026-11-20T08:00:00Z"));
        let first = &v.get("RecommendedUpdates").and_then(PlistValue::as_array).expect("array")[0];
        assert_eq!(first.get("Display Name").and_then(PlistValue::as_str), Some("Safari & WebKit"));
        assert_eq!(first.get("Product Key").and_then(PlistValue::as_str), Some("MSU_UPDATE_26B131_patch_27.2.1_minor"));
        assert_eq!(v.get("Count"), Some(&PlistValue::Integer(1)));
        assert_eq!(v.get("Auto"), Some(&PlistValue::Bool(true)));
        assert_eq!(v.get("Empty").and_then(PlistValue::as_str), Some(""));
    }

    #[test]
    fn rejects_what_isnt_a_plist() {
        assert!(parse("not xml at all <").is_err());
        assert!(parse("<plist><dict><key>a</key></plist>").is_err());
        assert!(parse("<plist><dict><string>no key</string></dict></plist>").is_err());
        assert!(parse("<plist><dict><key>a</key><string>&custom;</string></dict></plist>").is_err());
        assert!(parse("").is_err());
    }
}
