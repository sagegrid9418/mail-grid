use crate::auth::normalize_address;
use crate::types::{
    Attachment, ComposeRequest, ExtractedArtifacts, ExtractedCode, ExtractedLink, MessageDetail,
    MAX_MESSAGE_BYTES,
};
use base64::Engine;
use mail_parser::{Addr, HeaderValue, MessageParser, MimeHeaders};
use rand::RngCore;
use regex::Regex;
use std::collections::HashSet;
use std::sync::OnceLock;

/// Validate that the message begins with valid RFC 5322 headers before body separator.
/// Matches the strictness tested by `tests/integration.py` (rejects malformed header lines).
pub fn validate_raw_headers(raw: &[u8]) -> Result<(), String> {
    let header_block = if let Some(idx) = find_subsequence(raw, b"\r\n\r\n") {
        &raw[..idx]
    } else if let Some(idx) = find_subsequence(raw, b"\n\n") {
        &raw[..idx]
    } else {
        raw
    };

    if header_block.is_empty() {
        return Err("empty message headers".to_string());
    }

    let mut saw_header = false;
    let mut prev_was_header = false;
    for raw_line in header_block.split(|&b| b == b'\n') {
        let line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        if line.is_empty() {
            continue;
        }
        // Folded header continuation starts with SP or HTAB
        if line[0] == b' ' || line[0] == b'\t' {
            if !prev_was_header {
                return Err("malformed header continuation".to_string());
            }
            continue;
        }
        let Some(colon) = line.iter().position(|&b| b == b':') else {
            return Err("malformed MIME header".to_string());
        };
        if colon == 0 {
            return Err("empty MIME header name".to_string());
        }
        let name = &line[..colon];
        if !name.iter().all(|&b| (33..=126).contains(&b) && b != b':') {
            return Err("invalid character in MIME header name".to_string());
        }
        saw_header = true;
        prev_was_header = true;
    }

    if !saw_header {
        return Err("no valid headers found".to_string());
    }
    Ok(())
}

pub fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

pub fn extract_headers_raw(raw: &[u8]) -> String {
    if let Some(idx) = find_subsequence(raw, b"\r\n\r\n") {
        String::from_utf8_lossy(&raw[..idx]).into_owned()
    } else if let Some(idx) = find_subsequence(raw, b"\n\n") {
        String::from_utf8_lossy(&raw[..idx]).into_owned()
    } else {
        String::from_utf8_lossy(raw).into_owned()
    }
}

fn format_addr_list(addrs: &[Addr<'_>]) -> String {
    addrs
        .iter()
        .filter_map(|a| {
            let email = a.address()?;
            if let Some(name) = a.name() {
                if !name.trim().is_empty() {
                    return Some(format!("{} <{}>", name.trim(), email));
                }
            }
            Some(email.to_string())
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_addr_emails_only(addrs: &[Addr<'_>]) -> String {
    addrs
        .iter()
        .filter_map(|a| a.address().map(|s| s.to_string()))
        .collect::<Vec<_>>()
        .join(", ")
}

fn header_addrs(val: Option<&HeaderValue<'_>>, with_names: bool) -> String {
    let Some(HeaderValue::Address(addr)) = val else {
        return String::new();
    };
    let list = addr.iter().cloned().collect::<Vec<_>>();
    if with_names {
        format_addr_list(&list)
    } else {
        format_addr_emails_only(&list)
    }
}

pub struct ParsedMetadata {
    pub subject: String,
    pub from: String,
    pub to: String,
    pub delivered_to: String,
    pub date_str: String,
    pub text_preview: String,
}

pub fn parse_message_lenient<'a>(raw: &'a [u8]) -> Option<mail_parser::Message<'static>> {
    let parser = MessageParser::default();
    let header_block = if let Some(idx) = find_subsequence(raw, b"\r\n\r\n") {
        &raw[..idx]
    } else if let Some(idx) = find_subsequence(raw, b"\n\n") {
        &raw[..idx]
    } else {
        raw
    };
    let header_lower = String::from_utf8_lossy(header_block).to_ascii_lowercase();
    let needs_mime_version = !header_lower.contains("mime-version:")
        && (header_lower.contains("content-type:")
            || header_lower.contains("content-transfer-encoding:"));
    if needs_mime_version {
        let mut buf = Vec::with_capacity(raw.len() + 18);
        buf.extend_from_slice(b"MIME-Version: 1.0\r\n");
        buf.extend_from_slice(raw);
        parser.parse(&buf).map(|m| m.into_owned())
    } else {
        parser.parse(raw).map(|m| m.into_owned())
    }
}

pub fn parse_metadata(raw: &[u8]) -> ParsedMetadata {
    if let Some(msg) = parse_message_lenient(raw) {
        let subject = msg.subject().unwrap_or("").to_string();
        let from = header_addrs(msg.from().map(|a| HeaderValue::Address(a.clone())).as_ref(), false);
        let to = header_addrs(msg.to().map(|a| HeaderValue::Address(a.clone())).as_ref(), false);
        let delivered_to = msg
            .header("X-MailGrid-Recipients")
            .and_then(|v| v.as_text())
            .unwrap_or("")
            .trim()
            .to_string();
        let date_str = msg
            .date()
            .map(|d| d.to_rfc3339())
            .unwrap_or_default();
        let text_preview = msg
            .body_text(0)
            .map(|c| c.chars().take(4096).collect::<String>())
            .unwrap_or_default();
        ParsedMetadata {
            subject,
            from,
            to,
            delivered_to,
            date_str,
            text_preview,
        }
    } else {
        ParsedMetadata {
            subject: String::new(),
            from: String::new(),
            to: String::new(),
            delivered_to: String::new(),
            date_str: String::new(),
            text_preview: String::new(),
        }
    }
}

pub fn parse_detail(uid: u32, raw: &[u8], include_data: bool) -> MessageDetail {
    let headers = extract_headers_raw(raw);
    let raw_str = String::from_utf8_lossy(raw).into_owned();
    let mut detail = MessageDetail {
        uid,
        subject: String::new(),
        from: String::new(),
        to: String::new(),
        delivered_to: String::new(),
        date: String::new(),
        text: String::new(),
        html: String::new(),
        raw: raw_str,
        headers,
        attachments: Vec::new(),
    };

    let Some(msg) = parse_message_lenient(raw) else {
        return detail;
    };

    detail.subject = msg.subject().unwrap_or("").to_string();
    detail.from = msg
        .from()
        .map(|a| format_addr_list(&a.iter().cloned().collect::<Vec<_>>()))
        .unwrap_or_default();
    detail.to = msg
        .to()
        .map(|a| format_addr_list(&a.iter().cloned().collect::<Vec<_>>()))
        .unwrap_or_default();
    detail.delivered_to = msg
        .header("X-MailGrid-Recipients")
        .and_then(|v| v.as_text())
        .unwrap_or("")
        .trim()
        .to_string();
    detail.date = msg
        .header("Date")
        .and_then(|v| v.as_text())
        .map(|s| s.trim().to_string())
        .or_else(|| msg.date().map(|d| d.to_rfc3339()))
        .unwrap_or_default();

    if let Some(text) = msg.body_text(0) {
        detail.text = text.into_owned();
    }
    if let Some(html) = msg.body_html(0) {
        detail.html = html.into_owned();
    }
    if detail.html.is_empty() {
        for part in &msg.parts {
            let is_html = part
                .content_type()
                .map(|ct| {
                    ct.ctype().eq_ignore_ascii_case("text")
                        && ct.subtype().map(|s| s.eq_ignore_ascii_case("html")).unwrap_or(false)
                })
                .unwrap_or(false);
            if is_html {
                if let Some(body) = part.text_contents() {
                    detail.html = body.to_string();
                    break;
                }
                let raw_part = part.contents();
                if !raw_part.is_empty() {
                    detail.html = String::from_utf8_lossy(raw_part).into_owned();
                    break;
                }
            }
        }
    }

    for (index, att) in msg.attachments().enumerate() {
        let name = att
            .attachment_name()
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("attachment-{}", index + 1));
        let mime_type = att
            .content_type()
            .map(|ct| {
                if let Some(sub) = ct.subtype() {
                    format!("{}/{}", ct.ctype(), sub)
                } else {
                    ct.ctype().to_string()
                }
            })
            .unwrap_or_else(|| "application/octet-stream".to_string());
        let bytes = att.contents();
        let content_id = att
            .content_id()
            .map(|s| s.trim_matches(|c| c == '<' || c == '>').to_string());
        let data = if include_data {
            Some(base64::engine::general_purpose::STANDARD.encode(bytes))
        } else {
            None
        };
        detail.attachments.push(Attachment {
            index,
            name,
            mime_type,
            size: bytes.len(),
            data,
            content_id,
        });
    }

    detail
}

/// Find an inline MIME part matching a `cid:` reference (for rendering embedded images).
pub fn find_cid_part(raw: &[u8], cid: &str) -> Option<(String, Vec<u8>)> {
    let normalized = cid.trim().trim_start_matches("cid:").trim_matches(|c| c == '<' || c == '>');
    let msg = parse_message_lenient(raw)?;
    for part in &msg.parts {
        if let Some(part_cid) = part.content_id() {
            let clean = part_cid.trim().trim_matches(|c| c == '<' || c == '>');
            if clean.eq_ignore_ascii_case(normalized) {
                let mime = part
                    .content_type()
                    .map(|ct| {
                        if let Some(sub) = ct.subtype() {
                            format!("{}/{}", ct.ctype(), sub)
                        } else {
                            ct.ctype().to_string()
                        }
                    })
                    .unwrap_or_else(|| "application/octet-stream".to_string());
                return Some((mime, part.contents().to_vec()));
            }
        }
    }
    None
}

pub fn decode_header_value(raw_header_value: &str) -> String {
    let synthetic = format!("Subject: {}\r\n\r\n", raw_header_value);
    MessageParser::default()
        .parse(synthetic.as_bytes())
        .and_then(|m| m.subject().map(|s| s.to_string()))
        .unwrap_or_else(|| raw_header_value.to_string())
}

pub fn normalize_crlf(input: &str) -> String {
    let lf = input.replace("\r\n", "\n").replace('\r', "\n");
    lf.replace('\n', "\r\n")
}

fn encode_rfc2047_subject(subject: &str) -> String {
    if subject.is_ascii() && !subject.contains("=?") {
        return subject.to_string();
    }
    let encoded = base64::engine::general_purpose::STANDARD.encode(subject.as_bytes());
    format!("=?utf-8?B?{}?=", encoded)
}

pub fn build_compose_raw(req: &ComposeRequest) -> Result<(String, Vec<String>, Vec<u8>), String> {
    let from = normalize_address(&req.from)?;
    if req.to.is_empty() {
        return Err("add a recipient".to_string());
    }
    let mut to = Vec::with_capacity(req.to.len());
    for raw_rcpt in &req.to {
        to.push(normalize_address(raw_rcpt)?);
    }
    if req.subject.contains('\r') || req.subject.contains('\n') {
        return Err("invalid subject".to_string());
    }
    if req.text.len() + req.html.len() > MAX_MESSAGE_BYTES - 4096 {
        return Err("message too large".to_string());
    }
    let mut id = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut id);
    let id_hex = hex::encode(id);
    let date = chrono::Utc::now().to_rfc2822();
    let encoded_subject = encode_rfc2047_subject(&req.subject);

    let mut out = String::new();
    out.push_str(&format!(
        "From: <{}>\r\nTo: {}\r\nSubject: {}\r\nDate: {}\r\nMessage-ID: <{}@mailgrid.test>\r\nMIME-Version: 1.0\r\n",
        from,
        to.join(", "),
        encoded_subject,
        date,
        id_hex
    ));

    if !req.html.is_empty() {
        let boundary = format!("mailgrid-{}", id_hex);
        out.push_str(&format!(
            "Content-Type: multipart/alternative; boundary=\"{}\"\r\n\r\n",
            boundary
        ));
        out.push_str(&format!(
            "--{}\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{}\r\n",
            boundary,
            normalize_crlf(&req.text)
        ));
        out.push_str(&format!(
            "--{}\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{}\r\n--{}--\r\n",
            boundary,
            normalize_crlf(&req.html),
            boundary
        ));
    } else {
        out.push_str(&format!(
            "Content-Type: text/plain; charset=utf-8\r\n\r\n{}\r\n",
            normalize_crlf(&req.text)
        ));
    }

    Ok((from, to, out.into_bytes()))
}

pub fn prepend_recipients_header(raw: &[u8], originals: &[String]) -> Vec<u8> {
    let header = format!("X-MailGrid-Recipients: {}\r\n", originals.join(", "));
    let mut out = Vec::with_capacity(header.len() + raw.len());
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(raw);
    out
}

pub fn extract_links_and_codes(text: &str, html: &str) -> ExtractedArtifacts {
    static URL_RE: OnceLock<Regex> = OnceLock::new();
    static ANCHOR_RE: OnceLock<Regex> = OnceLock::new();
    static OTP_RE: OnceLock<Regex> = OnceLock::new();
    static TAG_RE: OnceLock<Regex> = OnceLock::new();

    let url_re = URL_RE.get_or_init(|| Regex::new(r#"https?://[^\s<>"'`]+"#).unwrap());
    let anchor_re = ANCHOR_RE.get_or_init(|| {
        Regex::new(r#"(?is)<a\b[^>]*href=["'](https?://[^"']+)["'][^>]*>(.*?)</a>"#).unwrap()
    });
    let tag_re = TAG_RE.get_or_init(|| Regex::new(r"(?s)<[^>]+>").unwrap());
    let otp_re = OTP_RE.get_or_init(|| {
        Regex::new(r"(?i)(?:verification\s+code|code|otp|pin|token|passcode|confirm)[^0-9\r\n]{0,24}?\b([0-9]{3}-[0-9]{3}|[0-9]{4,8}|(?-i:[A-Z0-9]{6,8}))\b").unwrap()
    });

    let mut seen_urls = HashSet::new();
    let mut links = Vec::new();

    for cap in anchor_re.captures_iter(html) {
        let url = cap[1].trim().to_string();
        if seen_urls.insert(url.clone()) {
            let label = tag_re
                .replace_all(&cap[2], "")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            links.push(ExtractedLink {
                url,
                label: if label.is_empty() { None } else { Some(label) },
            });
        }
    }

    for source in [text, html] {
        for mat in url_re.find_iter(source) {
            let mut url = mat
                .as_str()
                .trim_end_matches(|c| matches!(c, '.' | ',' | ';' | '!' | ')' | ']'))
                .to_string();
            while url.ends_with(')')
                && url.matches(')').count() > url.matches('(').count()
            {
                url.pop();
            }
            if seen_urls.insert(url.clone()) {
                links.push(ExtractedLink { url, label: None });
            }
        }
    }

    let plain_from_html = tag_re.replace_all(html, " ");
    let combined = format!("{}\n{}", text, plain_from_html);
    let mut seen_codes = HashSet::new();
    let mut codes = Vec::new();

    for cap in otp_re.captures_iter(&combined) {
        let code = cap[1].to_string();
        if !code.chars().any(|c| c.is_ascii_digit()) {
            continue;
        }
        if seen_codes.insert(code.clone()) {
            let full = cap.get(0).unwrap();
            let start = combined[..full.start()]
                .char_indices()
                .rev()
                .nth(24)
                .map(|(i, _)| i)
                .unwrap_or(0);
            let end = combined[full.end()..]
                .char_indices()
                .nth(24)
                .map(|(i, _)| full.end() + i)
                .unwrap_or(combined.len());
            let context = combined[start..end]
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            codes.push(ExtractedCode { code, context });
        }
    }

    ExtractedArtifacts { links, codes }
}
