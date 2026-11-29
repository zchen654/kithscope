//! Bounded retained-log presentation. Parsing never replaces the retained raw line.
use crate::log_session::{Target, bounded_query};
use regex::{Regex, RegexBuilder};
use std::ops::Range;

pub(crate) const MAX_FORMAT_BYTES: usize = 64 * 1024;
pub(crate) const MAX_HIGHLIGHTS: usize = 256;
pub const MAX_AGGREGATE_STREAMS: usize = 8;

fn prefix(text: &str, limit: usize) -> &str {
    &text[..text.floor_char_boundary(limit)]
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchMode {
    #[default]
    Literal,
    Regex,
}

/// Compile once on the worker. Rust regex has no backtracking or executable patterns.
#[derive(Clone, Debug)]
pub struct SearchMatcher {
    query: String,
    mode: SearchMode,
    regex: Option<Regex>,
}
impl Default for SearchMatcher {
    fn default() -> Self {
        Self::literal("")
    }
}
impl SearchMatcher {
    pub(crate) fn literal(query: &str) -> Self {
        Self {
            query: bounded_query(query).to_owned(),
            mode: SearchMode::Literal,
            regex: None,
        }
    }
    pub fn new(query: &str, mode: SearchMode) -> Result<Self, String> {
        let query = bounded_query(query).to_owned();
        let regex = if mode == SearchMode::Regex && !query.is_empty() {
            Some(
                RegexBuilder::new(&query)
                    .size_limit(1024 * 1024)
                    .dfa_size_limit(1024 * 1024)
                    .nest_limit(64)
                    .build()
                    .map_err(|_| "Invalid or overly complex regular expression".to_owned())?,
            )
        } else {
            None
        };
        Ok(Self { query, mode, regex })
    }
    pub fn query(&self) -> &str {
        &self.query
    }
    pub(crate) fn mode(&self) -> SearchMode {
        self.mode
    }
    pub(crate) fn is_match(&self, raw: &str) -> bool {
        let text = prefix(raw, MAX_FORMAT_BYTES);
        self.regex
            .as_ref()
            .map_or_else(|| text.contains(&self.query), |re| re.is_match(text))
    }
    /// Byte ranges into the original input; empty matches do not receive a highlight.
    pub fn spans(&self, raw: &str) -> Vec<Range<usize>> {
        if self.query.is_empty() {
            return Vec::new();
        }
        let text = prefix(raw, MAX_FORMAT_BYTES);
        if let Some(re) = &self.regex {
            re.find_iter(text)
                .filter(|m| !m.is_empty())
                .take(MAX_HIGHLIGHTS)
                .map(|m| m.range())
                .collect()
        } else {
            text.match_indices(&self.query)
                .take(MAX_HIGHLIGHTS)
                .map(|(start, found)| start..start + found.len())
                .collect()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Fatal,
}
impl Severity {
    pub fn parse(value: &str) -> Option<Self> {
        if value.len() > 16 {
            return None;
        }
        match value.to_ascii_lowercase().as_str() {
            "trace" => Some(Self::Trace),
            "debug" => Some(Self::Debug),
            "info" | "information" => Some(Self::Info),
            "warn" | "warning" => Some(Self::Warn),
            "error" | "err" => Some(Self::Error),
            "fatal" | "critical" | "crit" | "panic" => Some(Self::Fatal),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SeverityFilter {
    #[default]
    All,
    AtLeast(Severity),
    Only(Severity),
    Unknown,
}
impl SeverityFilter {
    pub(crate) fn accepts(self, severity: Option<Severity>) -> bool {
        match self {
            Self::All => true,
            Self::AtLeast(level) => severity.is_some_and(|s| s >= level),
            Self::Only(level) => severity == Some(level),
            Self::Unknown => severity.is_none(),
        }
    }
}

/// Validated RFC3339 with an actual UTC ordering key; no guessed application time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Timestamp {
    pub raw: String,
    pub unix_seconds: i64,
    pub nanos: u32,
}
impl Timestamp {
    pub fn parse(text: &str) -> Option<Self> {
        if !(20..=35).contains(&text.len()) || !text.is_ascii() {
            return None;
        }
        let b = text.as_bytes();
        if b[4] != b'-'
            || b[7] != b'-'
            || !matches!(b[10], b'T' | b't')
            || b[13] != b':'
            || b[16] != b':'
        {
            return None;
        }
        let number = |r: Range<usize>| -> Option<i64> {
            let value = text.get(r)?;
            value.bytes().all(|c| c.is_ascii_digit()).then_some(())?;
            value.parse().ok()
        };
        let year = number(0..4)?;
        let month = number(5..7)?;
        let day = number(8..10)?;
        let hour = number(11..13)?;
        let minute = number(14..16)?;
        let second = number(17..19)?;
        if !(1..=12).contains(&month) || hour > 23 || minute > 59 || second > 59 {
            return None;
        }
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let days = match month {
            2 if leap => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
        if !(1..=days).contains(&day) {
            return None;
        }
        let mut at = 19;
        let mut nanos = 0;
        if b.get(at) == Some(&b'.') {
            at += 1;
            let start = at;
            while b.get(at).is_some_and(u8::is_ascii_digit) {
                at += 1;
            }
            let count = at - start;
            if !(1..=9).contains(&count) {
                return None;
            }
            nanos = text[start..at].parse::<u32>().ok()? * 10u32.pow((9 - count) as u32);
        }
        let offset = match b.get(at)? {
            b'Z' | b'z' if at + 1 == b.len() => 0,
            sign @ (b'+' | b'-') if at + 6 == b.len() && b[at + 3] == b':' => {
                let h = number(at + 1..at + 3)?;
                let m = number(at + 4..at + 6)?;
                if h > 23 || m > 59 {
                    return None;
                }
                // RFC3339 -00:00 means unknown local offset, so cannot supply ordering.
                if *sign == b'-' && h == 0 && m == 0 {
                    return None;
                }
                (h * 3600 + m * 60) * if *sign == b'+' { 1 } else { -1 }
            }
            _ => return None,
        };
        // Gregorian civil date to epoch days, including dates before 1970.
        let y = year - i64::from(month <= 2);
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = month + if month > 2 { -3 } else { 9 };
        let doy = (153 * mp + 2) / 5 + day - 1;
        let epoch_days = era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468;
        Some(Self {
            raw: text.to_owned(),
            unix_seconds: epoch_days * 86400 + hour * 3600 + minute * 60 + second - offset,
            nanos,
        })
    }
    pub(crate) fn time_only(&self) -> &str {
        &self.raw[11..]
    }
}

pub struct ParsedLine<'a> {
    pub raw: &'a str,
    /// Only a validated leading transport timestamp is removed from message.
    pub message: &'a str,
    pub timestamp: Option<Timestamp>,
    pub severity: Option<Severity>,
    pub input_truncated: bool,
}
fn transport_prefix(raw: &str) -> (Option<Timestamp>, &str) {
    if let Some((stamp, rest)) = raw.split_once(' ')
        && let Some(timestamp) = Timestamp::parse(stamp)
    {
        return (Some(timestamp), rest);
    }
    (None, raw)
}
fn json_object(text: &str) -> Option<serde_json::Map<String, serde_json::Value>> {
    match serde_json::from_str::<serde_json::Value>(text).ok()? {
        serde_json::Value::Object(object) => Some(object),
        _ => None,
    }
}
fn severity_token(token: &str) -> Option<Severity> {
    let token = token.strip_suffix(':').unwrap_or(token);
    let token = if token.starts_with('[') {
        token.strip_prefix('[')?.strip_suffix(']')?
    } else if token.starts_with('(') {
        token.strip_prefix('(')?.strip_suffix(')')?
    } else {
        token
    };
    Severity::parse(token)
}

/// Ruby's standard Logger formatter, also used by Rails. A timezone-less
/// application timestamp is metadata, never the authoritative ordering clock.
/// Validate the entire prefix so prose containing `INFO -- :` is not a level.
struct RubyRecord<'a> {
    level: Severity,
    level_range: Range<usize>,
    message: &'a str,
    pid: &'a str,
}
fn ruby_record(text: &str) -> Option<RubyRecord<'_>> {
    static RUBY: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = RUBY.get_or_init(|| {
        Regex::new(concat!(
            r"^([DIWEF]), \[([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}",
            r"(?:\.[0-9]{1,9})?) #([0-9]+)\] +",
            r"(DEBUG|INFO|WARN|ERROR|FATAL) -- : "
        ))
        .expect("fixed Ruby Logger prefix")
    });
    let captures = re.captures(text)?;
    // Validate the civil date without assigning the application a timezone.
    Timestamp::parse(&format!("{}Z", captures.get(2)?.as_str()))?;
    let marker = captures.get(1)?.as_str();
    let level = captures.get(4)?;
    if !level.as_str().starts_with(marker) {
        return None;
    }
    Some(RubyRecord {
        level: Severity::parse(level.as_str())?,
        level_range: level.range(),
        message: &text[captures.get(0)?.end()..],
        pid: captures.get(3)?.as_str(),
    })
}

/// The same explicit field drives filtering and highlighting. Never scan message words.
fn plain_severity_span(text: &str) -> Option<(Severity, Range<usize>)> {
    if let Some(record) = ruby_record(text) {
        return Some((record.level, record.level_range));
    }
    let leading = text.len() - text.trim_start().len();
    let trimmed = &text[leading..];
    let first = trimmed.split_ascii_whitespace().next()?;
    if let Some(level) = severity_token(first) {
        return Some((level, leading..leading + first.len()));
    }
    // Only leading logfmt metadata before the message is recognized.
    let mut offset = leading;
    for token in trimmed.split_ascii_whitespace().take(16) {
        offset += text[offset..].find(token)?;
        let Some((key, value)) = token.split_once('=') else {
            break;
        };
        if matches!(key, "msg" | "message") {
            break;
        }
        if matches!(key, "level" | "severity") {
            let level = Severity::parse(value.trim_matches('"'))?;
            return Some((level, offset + key.len() + 1..offset + token.len()));
        }
        offset += token.len();
    }
    // Redis serverLogRaw: PID:role day month year HH:MM:SS.mmm level message.
    // A fixed anchored format prevents a '#' or '*' in arbitrary prose becoming a level.
    static REDIS: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let redis = REDIS.get_or_init(|| Regex::new(
        r"^\s*[0-9]+:[MXSC] +[0-9]{1,2} +(Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) +[0-9]{4} +[0-9]{2}:[0-9]{2}:[0-9]{2}\.[0-9]{3} +([.\-*#]) "
    ).expect("fixed Redis log prefix"));
    let marker = redis.captures(text)?.get(2)?;
    let level = match marker.as_str() {
        "." | "-" => Severity::Debug,
        "*" => Severity::Info,
        "#" => Severity::Warn,
        _ => return None,
    };
    Some((level, marker.range()))
}
fn plain_severity(text: &str) -> Option<Severity> {
    plain_severity_span(text).map(|(level, _)| level)
}
pub fn parse_line(raw: &str) -> ParsedLine<'_> {
    let bounded = prefix(raw, MAX_FORMAT_BYTES);
    let (mut timestamp, message) = transport_prefix(bounded);
    let mut severity = plain_severity(message);
    if raw.len() <= MAX_FORMAT_BYTES
        && let Some(object) = json_object(message)
    {
        severity = ["level", "severity", "log.level"]
            .iter()
            .filter_map(|key| object.get(*key)?.as_str().and_then(Severity::parse))
            .next();
        if timestamp.is_none() {
            timestamp = ["timestamp", "time", "@timestamp"]
                .iter()
                .filter_map(|key| Timestamp::parse(object.get(*key)?.as_str()?))
                .next();
        }
    }
    ParsedLine {
        raw,
        message,
        timestamp,
        severity,
        input_truncated: raw.len() > bounded.len(),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimestampDisplay {
    #[default]
    Raw,
    TimeOnly,
    Utc,
    Local,
    Hidden,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisplayOptions {
    pub timestamps: TimestampDisplay,
    pub pretty_json: bool,
    pub structured: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HighlightKind {
    Timestamp,
    Severity(Severity),
    JsonKey,
    JsonString,
    JsonNumber,
    JsonLiteral,
    Search,
    Source,
    Metadata,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HighlightSpan {
    pub range: Range<usize>,
    pub kind: HighlightKind,
}
pub struct FormattedLine {
    /// Byte offset of the message lane for native hanging indentation.
    pub message_offset: usize,
    pub text: String,
    pub spans: Vec<HighlightSpan>,
    pub truncated: bool,
}

/// Lexical JSON highlighting is used only after strict JSON validation.
fn json_spans(text: &str, offset: usize) -> Vec<HighlightSpan> {
    let b = text.as_bytes();
    let mut at = 0;
    let mut spans = Vec::new();
    let mut depth = 0usize;
    let mut severity_value = false;
    while at < b.len() && spans.len() < MAX_HIGHLIGHTS {
        let start = at;
        let kind = match b[at] {
            b'"' => {
                at += 1;
                while at < b.len() {
                    match b[at] {
                        b'\\' => at = (at + 2).min(b.len()),
                        b'"' => {
                            at += 1;
                            break;
                        }
                        _ => at += 1,
                    }
                }
                let mut next = at;
                while b.get(next).is_some_and(u8::is_ascii_whitespace) {
                    next += 1;
                }
                if b.get(next) == Some(&b':') {
                    severity_value = depth == 1
                        && serde_json::from_str::<String>(&text[start..at])
                            .ok()
                            .is_some_and(|key| {
                                matches!(key.as_str(), "level" | "severity" | "log.level")
                            });
                    HighlightKind::JsonKey
                } else {
                    let severity = severity_value
                        .then(|| {
                            serde_json::from_str::<String>(&text[start..at])
                                .ok()
                                .and_then(|value| Severity::parse(&value))
                        })
                        .flatten();
                    severity_value = false;
                    severity.map_or(HighlightKind::JsonString, HighlightKind::Severity)
                }
            }
            b'-' | b'0'..=b'9' => {
                at += 1;
                while b.get(at).is_some_and(|c| {
                    c.is_ascii_digit() || matches!(c, b'.' | b'e' | b'E' | b'+' | b'-')
                }) {
                    at += 1;
                }
                HighlightKind::JsonNumber
            }
            b't' | b'f' | b'n' => {
                at += 1;
                while b.get(at).is_some_and(u8::is_ascii_alphabetic) {
                    at += 1;
                }
                HighlightKind::JsonLiteral
            }
            b'{' | b'[' => {
                depth += 1;
                severity_value = false;
                at += 1;
                continue;
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                severity_value = false;
                at += 1;
                continue;
            }
            _ => {
                at += 1;
                continue;
            }
        };
        spans.push(HighlightSpan {
            range: start + offset..at + offset,
            kind,
        });
    }
    spans
}

pub fn display_timestamp(timestamp: &Timestamp, mode: TimestampDisplay) -> String {
    use chrono::{DateTime, Local, Utc};
    match mode {
        TimestampDisplay::Raw => timestamp.raw.clone(),
        TimestampDisplay::TimeOnly => timestamp.time_only().into(),
        TimestampDisplay::Hidden => String::new(),
        TimestampDisplay::Utc | TimestampDisplay::Local => {
            let Some(date) =
                DateTime::<Utc>::from_timestamp(timestamp.unix_seconds, timestamp.nanos)
            else {
                return timestamp.raw.clone();
            };
            if mode == TimestampDisplay::Local {
                date.with_timezone(&Local)
                    .format("%m-%d %H:%M:%S%.3f")
                    .to_string()
            } else {
                date.format("%m-%d %H:%M:%S%.3f").to_string()
            }
        }
    }
}

/// Explicit offsets win. Wall-clock entry uses the chosen timezone and rejects
/// nonexistent/ambiguous local times instead of guessing during DST changes.
pub fn parse_time_input(value: &str, local: bool) -> Result<Timestamp, String> {
    use chrono::{Local, NaiveDateTime, TimeZone, Utc};
    let value = value.trim();
    if value.len() > 40 {
        return Err("Enter a date and time, such as 2026-11-12 16:30:00.".into());
    }
    if let Some(stamp) = Timestamp::parse(value) {
        return Ok(stamp);
    }
    let date = ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f"]
        .into_iter()
        .find_map(|format| NaiveDateTime::parse_from_str(value, format).ok())
        .ok_or("Use YYYY-MM-DD HH:MM:SS, or an RFC3339 time with an explicit offset.")?;
    let utc = if local {
        Local.from_local_datetime(&date).single()
            .ok_or("This local time is missing or ambiguous. Enter an RFC3339 time with an explicit offset.")?
            .with_timezone(&Utc)
    } else {
        Utc.from_utc_datetime(&date)
    };
    Timestamp::parse(&utc.to_rfc3339()).ok_or("Enter a valid date and time.".into())
}

pub fn current_time_input(local: bool) -> String {
    if local {
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
    } else {
        chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string()
    }
}

/// Structured display is derived from recognized fields. Every source byte is
/// still retained for raw mode/export; unknown formats use the literal fallback.
fn structured_line(raw: &str, options: &DisplayOptions) -> Option<FormattedLine> {
    let parsed = parse_line(raw);
    let ruby = ruby_record(parsed.message).filter(|_| parsed.timestamp.is_some());
    let object = json_object(parsed.message);
    let json_message = object.as_ref().and_then(|o| {
        ["message", "msg"]
            .into_iter()
            .find_map(|key| o.get(key)?.as_str().map(|value| (key, value)))
    });
    let leading = parsed
        .message
        .trim_start()
        .split_once(' ')
        .and_then(|(token, body)| severity_token(token).map(|_| body.trim_start()));
    let redis = plain_severity_span(parsed.message).and_then(|(_, range)| {
        (parsed.timestamp.is_some()
            && matches!(&parsed.message[range.clone()], "." | "-" | "*" | "#"))
        .then(|| {
            (
                parsed.message.get(range.end + 1..).unwrap_or_default(),
                parsed
                    .message
                    .split_ascii_whitespace()
                    .next()
                    .unwrap_or_default(),
            )
        })
    });
    let (message, pid) = if let Some(ruby) = &ruby {
        (ruby.message, Some(ruby.pid))
    } else if let Some((_, value)) = json_message {
        (value, None)
    } else if let Some(body) = leading {
        (body, None)
    } else if let Some((body, _)) = redis {
        (body, None)
    } else {
        return None;
    };
    let mut text = String::new();
    let mut spans = Vec::new();
    if let Some(stamp) = &parsed.timestamp {
        text.push_str(&display_timestamp(stamp, options.timestamps));
        if !text.is_empty() {
            spans.push(HighlightSpan {
                range: 0..text.len(),
                kind: HighlightKind::Timestamp,
            });
            text.push_str("  ");
        }
    }
    if let Some(level) = parsed.severity {
        let label = match level {
            Severity::Trace => "TRACE",
            Severity::Debug => "DEBUG",
            Severity::Info => "INFO",
            Severity::Warn => "WARN",
            Severity::Error => "ERROR",
            Severity::Fatal => "FATAL",
        };
        let start = text.len();
        text.push_str(&format!("{label:<5}"));
        spans.push(HighlightSpan {
            range: start..text.len(),
            kind: HighlightKind::Severity(level),
        });
        text.push_str("  ");
    }
    let message_offset = text.len();
    text.push_str(message);
    // Rails request IDs are searchable/copyable but visually secondary.
    if message.starts_with('[')
        && let Some(end) = message.find(']')
    {
        let id = &message[1..end];
        if id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
            spans.push(HighlightSpan {
                range: message_offset..message_offset + end + 1,
                kind: HighlightKind::Metadata,
            });
        }
    }
    let metadata = text.len();
    if let Some(pid) = pid {
        text.push_str(&format!("  · pid={pid}"));
    }
    if let Some((_, process)) = redis {
        text.push_str(&format!("  · process={process}"));
    }
    if let (Some(object), Some((message_key, _))) = (object.as_ref(), json_message) {
        // Remove only fields actually represented in the timestamp/level lanes.
        for (key, value) in object {
            let represented_time = matches!(key.as_str(), "timestamp" | "time" | "@timestamp")
                && value.as_str().and_then(Timestamp::parse).is_some();
            let represented_level = matches!(key.as_str(), "level" | "severity" | "log.level")
                && value.as_str().and_then(Severity::parse) == parsed.severity
                && parsed.severity.is_some();
            if key == message_key || represented_level || represented_time {
                continue;
            }
            text.push_str(&format!("  {key}={value}"));
        }
    }
    if text.len() > metadata {
        spans.push(HighlightSpan {
            range: metadata..text.len(),
            kind: HighlightKind::Metadata,
        });
    }
    let end = prefix(&text, MAX_FORMAT_BYTES).len();
    let truncated = parsed.input_truncated || end < text.len();
    text.truncate(end);
    spans.retain(|span| span.range.end <= end);
    Some(FormattedLine {
        text,
        spans,
        message_offset,
        truncated,
    })
}

pub fn format_line(raw: &str, options: &DisplayOptions) -> FormattedLine {
    let bounded = prefix(raw, MAX_FORMAT_BYTES);
    let (transport_time, message) = transport_prefix(bounded);
    if options.structured
        && let Some(formatted) = structured_line(raw, options)
    {
        return formatted;
    }
    let mut text = String::new();
    let mut spans = Vec::new();
    if let Some(timestamp) = &transport_time {
        let stamp = display_timestamp(timestamp, options.timestamps);
        if !stamp.is_empty() {
            text.push_str(&stamp);
            spans.push(HighlightSpan {
                range: 0..text.len(),
                kind: HighlightKind::Timestamp,
            });
            text.push(' ');
        }
    }
    let offset = text.len();
    let object = (raw.len() <= MAX_FORMAT_BYTES)
        .then(|| json_object(message))
        .flatten();
    struct CappedWriter(Vec<u8>);
    impl std::io::Write for CappedWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > MAX_FORMAT_BYTES.saturating_sub(self.0.len()) {
                return Err(std::io::Error::other(
                    "JSON formatting exceeds display bound",
                ));
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut formatting_limited = false;
    let formatted = if options.pretty_json {
        object.as_ref().and_then(|value| {
            let mut output = CappedWriter(Vec::new());
            match serde_json::to_writer_pretty(&mut output, value) {
                Ok(()) => String::from_utf8(output.0).ok(),
                Err(_) => {
                    formatting_limited = true;
                    None
                }
            }
        })
    } else {
        None
    };
    let body = formatted.as_deref().unwrap_or(message);
    let available = MAX_FORMAT_BYTES.saturating_sub(offset);
    let visible = prefix(body, available);
    text.push_str(visible);
    let truncated = formatting_limited || raw.len() > bounded.len() || visible.len() < body.len();
    if object.is_some() {
        spans.extend(json_spans(visible, offset));
    } else if let Some((severity, range)) = plain_severity_span(message) {
        let start = offset + range.start;
        let end = (offset + range.end).min(text.len());
        if start < end {
            spans.push(HighlightSpan {
                range: start..end,
                kind: HighlightKind::Severity(severity),
            });
        }
    }
    spans.truncate(MAX_HIGHLIGHTS);
    FormattedLine {
        message_offset: offset,
        text,
        spans,
        truncated,
    }
}

/// Aggregation is explicit and confined to one immutable connection/namespace.
pub(crate) fn validate_sources(sources: &[Target]) -> Result<(), String> {
    if sources.is_empty() || sources.len() > MAX_AGGREGATE_STREAMS {
        return Err("Select between one and eight log sources".into());
    }
    let first = &sources[0];
    for (index, source) in sources.iter().enumerate() {
        if source.connection != first.connection
            || source.epoch != first.epoch
            || source.namespace != first.namespace
        {
            return Err("Log sources must share one connection and namespace".into());
        }
        if [&source.pod, &source.uid, &source.container]
            .iter()
            .any(|value| value.is_empty())
        {
            return Err("Each log source requires a Pod UID and container".into());
        }
        if sources[..index].iter().any(|other| {
            other.uid == source.uid
                && other.container == source.container
                && other.previous == source.previous
        }) {
            return Err("Duplicate log source".into());
        }
    }
    Ok(())
}
pub fn source_label(target: &Target) -> String {
    let clean = |text: &str| {
        prefix(text, 256)
            .chars()
            .map(|c| if c.is_control() { '�' } else { c })
            .collect::<String>()
    };
    format!(
        "{}/{}{}",
        clean(&target.pod),
        clean(&target.container),
        if target.previous { " · previous" } else { "" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_time_entry_validates_calendar_and_respects_explicit_offsets() {
        let utc = parse_time_input("2026-11-12 08:30:00.123", false).unwrap();
        let offset = parse_time_input("2026-11-12T16:30:00.123+08:00", true).unwrap();
        assert_eq!(
            (utc.unix_seconds, utc.nanos),
            (offset.unix_seconds, offset.nanos)
        );
        assert_eq!(
            display_timestamp(&offset, TimestampDisplay::Utc),
            "11-12 08:30:00.123"
        );
        for invalid in [
            "2026-02-30 08:30:00",
            "2026-11-12 25:00:00",
            "16:30",
            "yesterday",
            "2026-11-12T08:30:00-00:00",
        ] {
            assert!(parse_time_input(invalid, false).is_err(), "{invalid}");
        }
        assert!(parse_time_input(&"x".repeat(1000), true).is_err());
    }
    #[test]
    fn structured_rails_uses_one_compact_clock_and_a_colored_level_without_touching_raw() {
        let raw = "2026-11-12T16:28:53.755287668+08:00 I, [2026-11-12T16:28:53.755111 #1]  INFO -- : [d74c2c74-d2c0-4560-9d82-5cb9ae0af939] Completed 200 OK 界";
        let options = DisplayOptions {
            timestamps: TimestampDisplay::Utc,
            structured: true,
            ..Default::default()
        };
        let rendered = format_line(raw, &options);
        assert_eq!(
            rendered.text,
            "11-12 08:28:53.755  INFO   [d74c2c74-d2c0-4560-9d82-5cb9ae0af939] Completed 200 OK 界  · pid=1"
        );
        assert_eq!(
            &rendered.text[rendered.message_offset..],
            "[d74c2c74-d2c0-4560-9d82-5cb9ae0af939] Completed 200 OK 界  · pid=1"
        );
        assert!(
            rendered
                .spans
                .iter()
                .any(|s| s.kind == HighlightKind::Severity(Severity::Info))
        );
        assert!(
            rendered
                .spans
                .iter()
                .any(|s| s.kind == HighlightKind::Metadata)
        );
        assert_eq!(format_line(raw, &DisplayOptions::default()).text, raw);
        // Unknown text must never be interpreted as a structured prefix.
        assert_eq!(
            format_line("arbitrary 界 INFO text", &options).text,
            "arbitrary 界 INFO text"
        );
    }

    #[test]
    fn structured_json_keeps_unrepresented_fields_and_never_guesses_the_application_timezone() {
        let options = DisplayOptions {
            structured: true,
            timestamps: TimestampDisplay::Utc,
            ..Default::default()
        };
        let raw = r#"2026-11-12T08:00:00.999999999Z {"level":"warn","msg":"slow 界","duration":42,"extra":{"ok":false},"time":"not-a-date"}"#;
        let display = format_line(raw, &options);
        assert!(
            display
                .text
                .starts_with("11-12 08:00:00.999  WARN   slow 界")
        );
        assert!(display.text.contains("duration=42"));
        assert!(display.text.contains(r#"extra={"ok":false}"#));
        assert!(display.text.contains(r#"time="not-a-date""#));
        for span in &display.spans {
            assert!(display.text.get(span.range.clone()).is_some());
        }
        let no_zone = "I, [2026-11-12T16:00:00.1 #1] INFO -- : timezone unknown";
        assert_eq!(format_line(no_zone, &options).text, no_zone);
        let huge = format!(
            "2026-11-12T08:00:00Z I, [2026-11-12T08:00:00 #1] INFO -- : {}",
            "界".repeat(MAX_FORMAT_BYTES)
        );
        let display = format_line(&huge, &options);
        assert!(display.truncated);
        assert!(display.text.len() <= MAX_FORMAT_BYTES);
    }
    #[test]
    fn rails_logger_levels_use_the_complete_prefix_and_keep_raw_bytes() {
        for (letter, token, level) in [
            ("D", "DEBUG", Severity::Debug),
            ("I", "INFO", Severity::Info),
            ("W", "WARN", Severity::Warn),
            ("E", "ERROR", Severity::Error),
            ("F", "FATAL", Severity::Fatal),
        ] {
            let body = format!(
                "{letter}, [2026-11-12T16:28:53.755111 #1]  {token:>5} -- : [request-界] Completed 200 OK"
            );
            let raw = format!("2026-11-12T16:28:53.755287668+08:00 {body}");
            let parsed = parse_line(&raw);
            assert_eq!(parsed.severity, Some(level));
            assert_eq!(parsed.raw, raw);
            assert_eq!(parsed.timestamp.unwrap().nanos, 755287668);
            // Without transport time the Ruby wall clock is intentionally unknown.
            assert!(parse_line(&body).timestamp.is_none());
            let rendered = format_line(&raw, &DisplayOptions::default());
            assert_eq!(rendered.text, raw);
            let span = rendered
                .spans
                .iter()
                .find(|s| s.kind == HighlightKind::Severity(level))
                .unwrap();
            assert_eq!(&rendered.text[span.range.clone()], token);
        }
        for malformed in [
            "I, [2026-11-12T16:28:53.755111 #1] ERROR -- : mismatched marker",
            "I, [2026-02-30T16:28:53.755111 #1] INFO -- : invalid date",
            "I, [2026-11-12T16:28:53.755111 #pid] INFO -- : invalid pid",
            "prose I, [2026-11-12T16:28:53.755111 #1] INFO -- : not a prefix",
            "I, [2026-11-12T16:28:53.755111 #1] INFO - : wrong separator",
        ] {
            assert_eq!(parse_line(malformed).severity, None, "{malformed}");
        }
    }
    #[test]
    fn redis_and_logfmt_levels_filter_and_highlight_the_same_explicit_field() {
        for (message, level, token) in [
            (
                "1:M 06 Nov 2026 05:17:05.827 * Background rewrite",
                Severity::Info,
                "*",
            ),
            (
                "2642560:C 06 Nov 2026 05:17:29.883 # Disk busy 界",
                Severity::Warn,
                "#",
            ),
            (
                "1:S 06 Nov 2026 05:17:05.827 - Client connected",
                Severity::Debug,
                "-",
            ),
            (
                "1:X 06 Nov 2026 05:17:05.827 . Client count",
                Severity::Debug,
                ".",
            ),
            (
                "source=界 level=\"error\" msg=ok",
                Severity::Error,
                "\"error\"",
            ),
        ] {
            let raw = format!("2026-11-06T05:17:05.827Z {message}");
            assert_eq!(parse_line(&raw).severity, Some(level));
            let rendered = format_line(&raw, &DisplayOptions::default());
            let span = rendered
                .spans
                .iter()
                .find(|span| span.kind == HighlightKind::Severity(level))
                .unwrap();
            assert_eq!(&rendered.text[span.range.clone()], token);
            assert_eq!(
                rendered.text, raw,
                "highlighting never rewrites source text"
            );
        }
        for message in [
            "1:M something # warning",
            "message * ERROR",
            "msg=界 level=error",
            "1:M 06 Nope 2026 05:17:05.827 # Disk busy",
            "1:M 06 Nov 2026 05:17:05.827 *not-a-level",
        ] {
            assert_eq!(parse_line(message).severity, None, "{message}");
        }
    }
    #[test]
    fn literal_and_regex_search_are_safe_bounded_and_utf8_indexed() {
        let literal = SearchMatcher::new("[界]", SearchMode::Literal).unwrap();
        assert!(literal.is_match("a [界] b"));
        assert_eq!(
            literal.spans("a [界] b"),
            std::iter::once(2..7).collect::<Vec<_>>()
        );
        assert!(SearchMatcher::new("[", SearchMode::Regex).is_err());
        let regex = SearchMatcher::new(r"界|warn\d+", SearchMode::Regex).unwrap();
        assert!(regex.is_match("warn42 界"));
        assert_eq!(regex.spans("warn42 界"), [0..6, 7..10]);
        assert_eq!(
            SearchMatcher::literal("x").spans(&"x".repeat(20_000)).len(),
            MAX_HIGHLIGHTS
        );
        let zero = SearchMatcher::new("^|$", SearchMode::Regex).unwrap();
        assert!(zero.is_match("raw"));
        assert!(zero.spans("raw").is_empty());
        assert_eq!(
            SearchMatcher::literal(&"界".repeat(1000)).query().len(),
            1023
        );
        assert!(
            !SearchMatcher::literal("needle")
                .is_match(&format!("{}needle", "a".repeat(MAX_FORMAT_BYTES)))
        );
        assert!(SearchMatcher::new(&format!("{}a", "(".repeat(65)), SearchMode::Regex).is_err());
    }
    #[test]
    fn levels_require_explicit_fields_or_leading_tokens() {
        for (line, expected) in [
            ("[WARN] disk", Some(Severity::Warn)),
            ("ERROR: failure", Some(Severity::Error)),
            (
                "time=now level=info msg=\"ERROR inside message\"",
                Some(Severity::Info),
            ),
            (r#"{"level":"error","msg":"ok"}"#, Some(Severity::Error)),
            (r#"{"severity":"critical"}"#, Some(Severity::Fatal)),
            ("request includes ERROR field", None),
            ("errorish value", None),
            ("[INFO malformed bracket", None),
            ("msg=error level=error", None),
            (r#"{"msg":"error","nested":{"level":"fatal"}}"#, None),
            (r#"{"level":50}"#, None),
            ("{invalid JSON level=error}", None),
        ] {
            assert_eq!(parse_line(line).severity, expected, "{line}");
        }
        assert!(!SeverityFilter::AtLeast(Severity::Warn).accepts(None));
        assert!(SeverityFilter::Unknown.accepts(None));
        assert!(SeverityFilter::AtLeast(Severity::Warn).accepts(Some(Severity::Error)));
    }
    #[test]
    fn timestamps_validate_calendar_offsets_and_do_not_guess() {
        assert_eq!(
            Timestamp::parse("1970-01-01T00:00:00Z")
                .unwrap()
                .unix_seconds,
            0
        );
        assert_eq!(
            Timestamp::parse("1970-01-01T08:00:00+08:00")
                .unwrap()
                .unix_seconds,
            0
        );
        assert_eq!(
            Timestamp::parse("1969-12-31T23:59:59Z")
                .unwrap()
                .unix_seconds,
            -1
        );
        let stamp = Timestamp::parse("2024-02-29T23:59:59.123456789-08:00").unwrap();
        assert_eq!(stamp.nanos, 123456789);
        assert_eq!(stamp.time_only(), "23:59:59.123456789-08:00");
        for invalid in [
            "2023-02-29T00:00:00Z",
            "2024-04-31T00:00:00Z",
            "2024-00-01T00:00:00Z",
            "2024-01-01T24:00:00Z",
            "2024-01-01T00:00:00",
            "2024-01-01T00:00:00-00:00",
            "2024-01-01T00:00:00.1234567890Z",
            "2024-01-01T00:00:00+24:00",
            "2024-01-01T00:00:00Zjunk",
        ] {
            assert!(Timestamp::parse(invalid).is_none(), "{invalid}");
        }
        assert!(parse_line("yesterday ERROR: failed").timestamp.is_none());
        assert!(parse_line(r#"{"time":1710000000}"#).timestamp.is_none());
        assert!(
            parse_line(r#"{"time":"2024-01-01T00:00:00Z"}"#)
                .timestamp
                .is_some()
        );
    }
    #[test]
    fn rendering_keeps_unknown_raw_and_exposes_only_utf8_spans() {
        let raw = "2024-01-01T12:13:14.5+08:00 {\"level\":\"error\",\"msg\":\"界\\\"ok\",\"count\":3,\"ok\":true}";
        let options = DisplayOptions {
            timestamps: TimestampDisplay::Hidden,
            pretty_json: true,
            structured: false,
        };
        let rendered = format_line(raw, &options);
        assert!(rendered.text.starts_with("{\n"));
        assert!(!rendered.text.contains("12:13"));
        assert!(
            rendered
                .spans
                .iter()
                .any(|s| s.kind == HighlightKind::Severity(Severity::Error))
        );
        for span in &rendered.spans {
            assert!(rendered.text.get(span.range.clone()).is_some());
        }
        assert_eq!(parse_line(raw).raw, raw);
        let plain = "unknown λ message ERROR or 1234-56-78";
        assert_eq!(format_line(plain, &options).text, plain);
        assert_eq!(format_line("{broken", &options).text, "{broken");
        let short = format_line(
            raw,
            &DisplayOptions {
                timestamps: TimestampDisplay::TimeOnly,
                pretty_json: false,
                structured: false,
            },
        );
        assert!(short.text.starts_with("12:13:14.5+08:00 "));
        let huge = format!("{{\"msg\":\"{}\"}}", "界".repeat(MAX_FORMAT_BYTES));
        let bounded = format_line(&huge, &options);
        assert!(bounded.truncated);
        assert!(bounded.text.len() <= MAX_FORMAT_BYTES);
        assert!(bounded.spans.len() <= MAX_HIGHLIGHTS);
    }
    fn target(pod: &str, uid: &str) -> Target {
        Target {
            connection: "chosen-context".into(),
            epoch: 1,
            namespace: "test".into(),
            pod: pod.into(),
            uid: uid.into(),
            container: "main".into(),
            previous: false,
        }
    }
    #[test]
    fn aggregation_rejects_duplicate_cross_context_and_excess_sources() {
        let first = target("one", "uid-1");
        let second = target("two", "uid-2");
        assert!(validate_sources(&[first.clone(), second.clone()]).is_ok());
        assert!(validate_sources(&[first.clone(), first.clone()]).is_err());
        let mut wrong = second.clone();
        wrong.epoch += 1;
        assert!(validate_sources(&[first.clone(), wrong]).is_err());
        let mut wrong = second.clone();
        wrong.namespace = "other".into();
        assert!(validate_sources(&[first.clone(), wrong]).is_err());
        assert!(validate_sources(&[]).is_err());
        assert!(validate_sources(&vec![first; MAX_AGGREGATE_STREAMS + 1]).is_err());
        let mut label = target("bad\nname", "uid");
        label.previous = true;
        assert_eq!(source_label(&label), "bad�name/main · previous");
    }
}
