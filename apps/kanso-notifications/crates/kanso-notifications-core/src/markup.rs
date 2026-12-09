//! Safe freedesktop notification body markup sanitizer & plain-text extractor.
//!
//! Preserves the freedesktop Desktop Notifications spec subset (`<b>`, `<i>`, `<u>`,
//! `<a href="...">...</a>`, plus `<br>` -> newline), strips unsupported HTML tags cleanly,
//! escapes stray `<`, `>`, `&`, and balances unclosed or mismatched tags so GTK/Pango
//! `Label::set_markup()` never fails on malformed Electron/browser/chat payloads.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenTag {
    Bold,
    Italic,
    Underline,
    Link,
}

impl OpenTag {
    fn close_str(self) -> &'static str {
        match self {
            Self::Bold => "</b>",
            Self::Italic => "</i>",
            Self::Underline => "</u>",
            Self::Link => "</a>",
        }
    }
}

/// Escapes plain text for safe inclusion in Pango markup.
pub fn escape_pango_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\0' => {}
            _ => out.push(ch),
        }
    }
    out
}

/// Escapes an XML attribute value (inside double quotes) for Pango `<a href="...">`.
fn escape_attr_value(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\0' => {}
            _ => out.push(ch),
        }
    }
    out
}

/// Decodes basic XML entities in already-raw text segments so re-encoding doesn't double-escape.
fn decode_xml_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if let Some(semi_rel) = input[i..].find(';') {
                if semi_rel <= 12 {
                    let entity = &input[i + 1..i + semi_rel];
                    let decoded = match entity {
                        "amp" => Some('&'),
                        "lt" => Some('<'),
                        "gt" => Some('>'),
                        "quot" => Some('"'),
                        "apos" => Some('\''),
                        "nbsp" => Some(' '),
                        _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                            u32::from_str_radix(&entity[2..], 16)
                                .ok()
                                .and_then(char::from_u32)
                        }
                        _ if entity.starts_with('#') => {
                            entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                        }
                        _ => None,
                    };
                    if let Some(ch) = decoded {
                        if ch != '\0' {
                            out.push(ch);
                        }
                        i += semi_rel + 1;
                        continue;
                    }
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        if ch != '\0' {
            out.push(ch);
        }
        i += ch.len_utf8();
    }
    out
}

fn is_safe_href(href: &str) -> bool {
    let lower = href.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")
}

fn extract_href(attrs: &str) -> Option<String> {
    let lower = attrs.to_ascii_lowercase();
    let idx = lower.find("href")?;
    let mut rest = attrs[idx + 4..].trim_start();
    if !rest.starts_with('=') {
        return None;
    }
    rest = rest[1..].trim_start();
    let raw = if let Some(after) = rest.strip_prefix('"') {
        let end = after.find('"')?;
        &after[..end]
    } else if let Some(after) = rest.strip_prefix('\'') {
        let end = after.find('\'')?;
        &after[..end]
    } else {
        rest.split_whitespace().next()?
    };
    let decoded = decode_xml_entities(raw.trim());
    if is_safe_href(&decoded) {
        Some(decoded)
    } else {
        None
    }
}

/// Sanitizes an arbitrary notification body into valid Pango markup and plain text.
/// Returns `(pango_markup, plain_text)`.
pub fn sanitize_notification_body(raw: &str) -> (String, String) {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut markup = String::with_capacity(normalized.len() + 16);
    let mut plain = String::with_capacity(normalized.len());
    let mut stack: Vec<OpenTag> = Vec::new();

    let mut pos = 0;
    let len = normalized.len();

    while pos < len {
        let slice = &normalized[pos..];
        let Some(lt_rel) = slice.find('<') else {
            let decoded = decode_xml_entities(slice);
            markup.push_str(&escape_pango_text(&decoded));
            plain.push_str(&decoded);
            break;
        };

        if lt_rel > 0 {
            let decoded = decode_xml_entities(&slice[..lt_rel]);
            markup.push_str(&escape_pango_text(&decoded));
            plain.push_str(&decoded);
            pos += lt_rel;
            continue;
        }

        // Current char is '<'. Find matching '>' before another '<'.
        let after_lt = &normalized[pos + 1..];
        let gt_rel = after_lt.find('>');
        let next_lt = after_lt.find('<');
        let valid_tag_bounds = match (gt_rel, next_lt) {
            (Some(gt), Some(nl)) if gt < nl => Some(gt),
            (Some(gt), None) => Some(gt),
            _ => None,
        };

        let Some(gt) = valid_tag_bounds else {
            // Bare '<' — treat as literal text.
            markup.push_str("&lt;");
            plain.push('<');
            pos += 1;
            continue;
        };

        let tag_inner = after_lt[..gt].trim();
        // Require tag to look like an HTML/XML tag (`[a-zA-Z]` or `/[a-zA-Z]` or `!--`).
        let looks_like_tag = tag_inner.starts_with("!--")
            || tag_inner
                .strip_prefix('/')
                .unwrap_or(tag_inner)
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic());

        if !looks_like_tag {
            markup.push_str("&lt;");
            plain.push('<');
            pos += 1;
            continue;
        }

        pos += gt + 2; // advance past '>'

        if tag_inner.starts_with("!--") {
            continue;
        }

        let is_closing = tag_inner.starts_with('/');
        let body_part = tag_inner
            .trim_start_matches('/')
            .trim_end_matches('/')
            .trim();
        let (name_raw, attrs) = match body_part.find(|c: char| c.is_whitespace()) {
            Some(sp) => (&body_part[..sp], body_part[sp..].trim()),
            None => (body_part, ""),
        };
        let name = name_raw.to_ascii_lowercase();

        if !is_closing {
            match name.as_str() {
                "b" | "strong" => {
                    if !stack.contains(&OpenTag::Bold) {
                        markup.push_str("<b>");
                        stack.push(OpenTag::Bold);
                    }
                }
                "i" | "em" => {
                    if !stack.contains(&OpenTag::Italic) {
                        markup.push_str("<i>");
                        stack.push(OpenTag::Italic);
                    }
                }
                "u" => {
                    if !stack.contains(&OpenTag::Underline) {
                        markup.push_str("<u>");
                        stack.push(OpenTag::Underline);
                    }
                }
                "a" => {
                    if !stack.contains(&OpenTag::Link) {
                        if let Some(href) = extract_href(attrs) {
                            markup.push_str("<a href=\"");
                            markup.push_str(&escape_attr_value(&href));
                            markup.push_str("\">");
                            stack.push(OpenTag::Link);
                        }
                    }
                }
                "br" => {
                    markup.push('\n');
                    plain.push('\n');
                }
                "p" | "div" | "li" if !plain.is_empty() && !plain.ends_with('\n') => {
                    markup.push('\n');
                    plain.push('\n');
                }
                // Unsupported tags (e.g. <img>, <span>, <font>) are stripped safely.
                _ => {}
            }
        } else {
            let target = match name.as_str() {
                "b" | "strong" => Some(OpenTag::Bold),
                "i" | "em" => Some(OpenTag::Italic),
                "u" => Some(OpenTag::Underline),
                "a" => Some(OpenTag::Link),
                _ => None,
            };
            if let Some(tag) = target {
                if let Some(idx) = stack.iter().rposition(|&t| t == tag) {
                    // Close inner mismatched tags cleanly, then reopen them if needed.
                    let reopened: Vec<OpenTag> = stack.drain(idx + 1..).collect();
                    for inner in reopened.iter().rev() {
                        markup.push_str(inner.close_str());
                    }
                    stack.pop(); // removes `tag`
                    markup.push_str(tag.close_str());
                    // Reopen only non-Link formatting tags that were nested inside.
                    for inner in reopened {
                        match inner {
                            OpenTag::Bold => {
                                markup.push_str("<b>");
                                stack.push(OpenTag::Bold);
                            }
                            OpenTag::Italic => {
                                markup.push_str("<i>");
                                stack.push(OpenTag::Italic);
                            }
                            OpenTag::Underline => {
                                markup.push_str("<u>");
                                stack.push(OpenTag::Underline);
                            }
                            OpenTag::Link => {}
                        }
                    }
                }
            }
        }
    }

    while let Some(open) = stack.pop() {
        markup.push_str(open.close_str());
    }

    (markup.trim().to_string(), plain.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_supported_tags_and_links() {
        let (m, p) = sanitize_notification_body(
            r#"<b>Build</b> passed &amp; ready: <a href="https://example.com?a=1&amp;b=2">Open</a>"#,
        );
        assert_eq!(
            m,
            r#"<b>Build</b> passed &amp; ready: <a href="https://example.com?a=1&amp;b=2">Open</a>"#
        );
        assert_eq!(p, "Build passed & ready: Open");
    }

    #[test]
    fn closes_unbalanced_tags_and_escapes_math() {
        let (m, p) = sanitize_notification_body("<b>Hello <i>world</b> & 2 < 5 > 1");
        assert_eq!(m, "<b>Hello <i>world</i></b><i> &amp; 2 &lt; 5 &gt; 1</i>");
        assert_eq!(p, "Hello world & 2 < 5 > 1");
    }

    #[test]
    fn strips_unsafe_links_and_unknown_tags() {
        let (m, p) = sanitize_notification_body(
            r#"<script>alert(1)</script><a href="javascript:evil()">Click</a><br/>Next line"#,
        );
        assert_eq!(m, "alert(1)Click\nNext line");
        assert_eq!(p, "alert(1)Click\nNext line");
    }

    #[test]
    fn allows_only_http_https_and_mailto_hrefs() {
        let (m, _) = sanitize_notification_body(
            r#"<a href="https://kanso.os">Web</a> <a href="http://example.com">Http</a> <a href="mailto:hi@example.com">Mail</a> <a href="file:///etc/passwd">File</a> <a href="tg://resolve?domain=x">Tg</a>"#,
        );
        assert!(m.contains(r#"<a href="https://kanso.os">Web</a>"#));
        assert!(m.contains(r#"<a href="http://example.com">Http</a>"#));
        assert!(m.contains(r#"<a href="mailto:hi@example.com">Mail</a>"#));
        assert!(!m.contains("file://"));
        assert!(!m.contains("tg://"));
        assert!(m.contains("File Tg"));
    }
}
