use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Default timeout for external shell transform commands so hung filters never freeze the TUI.
pub const DEFAULT_PIPELINE_TIMEOUT: Duration = Duration::from_secs(5);

/// Which pane(s) receive a transform pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransformTarget {
    #[default]
    ActivePane,
    BothPanes,
}

impl TransformTarget {
    pub const fn toggle(self) -> Self {
        match self {
            Self::ActivePane => Self::BothPanes,
            Self::BothPanes => Self::ActivePane,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::ActivePane => "Active Pane",
            Self::BothPanes => "Both Panes",
        }
    }
}

/// Fast zero-spawn built-in pane transforms (work offline on every platform without external tools).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinTransform {
    FormatJson,
    FormatJsonSorted,
    MinifyJson,
    StripAnsi,
    SortLines,
    SortUnique,
    ReverseLines,
    TrimTrailingWhitespace,
    RemoveBlankLines,
    Uppercase,
    Lowercase,
}

impl BuiltinTransform {
    pub const fn label(self) -> &'static str {
        match self {
            Self::FormatJson => "Format JSON (pretty)",
            Self::FormatJsonSorted => "Format JSON (sorted keys)",
            Self::MinifyJson => "Minify JSON",
            Self::StripAnsi => "Strip ANSI Escape Codes",
            Self::SortLines => "Sort Lines (A → Z)",
            Self::SortUnique => "Sort & Deduplicate (sort -u)",
            Self::ReverseLines => "Reverse Line Order",
            Self::TrimTrailingWhitespace => "Trim Trailing Whitespace",
            Self::RemoveBlankLines => "Remove Blank Lines",
            Self::Uppercase => "Convert to UPPERCASE",
            Self::Lowercase => "Convert to lowercase",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "json" | "pretty" | "prettyjson" | "fmtjson" => Some(Self::FormatJson),
            "jsonsort" | "json-sort" | "sortjson" | "jqs" => Some(Self::FormatJsonSorted),
            "minify" | "minifyjson" | "compactjson" => Some(Self::MinifyJson),
            "ansi" | "stripansi" | "strip-ansi" | "noansi" => Some(Self::StripAnsi),
            "sort" | "sortlines" => Some(Self::SortLines),
            "uniq" | "unique" | "sortu" | "sort-u" | "dedup" => Some(Self::SortUnique),
            "reverse" | "rev" | "tac" => Some(Self::ReverseLines),
            "trim" | "trimws" | "rtrim" => Some(Self::TrimTrailingWhitespace),
            "noblank" | "stripblank" | "rmblank" => Some(Self::RemoveBlankLines),
            "upper" | "uppercase" => Some(Self::Uppercase),
            "lower" | "lowercase" => Some(Self::Lowercase),
            _ => None,
        }
    }
}

/// Specification of a pane transformation: either an instant built-in or an external CLI command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransformSpec {
    Builtin(BuiltinTransform),
    Shell(String),
}

impl TransformSpec {
    pub fn display_name(&self) -> String {
        match self {
            Self::Builtin(b) => b.label().to_string(),
            Self::Shell(cmd) => format!("! {cmd}"),
        }
    }
}

/// Executes a `TransformSpec` against `input` and returns the transformed text.
pub fn run_transform(spec: &TransformSpec, input: &str) -> Result<String, String> {
    match spec {
        TransformSpec::Builtin(b) => apply_builtin(*b, input),
        TransformSpec::Shell(cmd) => run_shell_pipeline(cmd, input, DEFAULT_PIPELINE_TIMEOUT),
    }
}

/// Applies a pure-Rust built-in transform to `input`.
pub fn apply_builtin(kind: BuiltinTransform, input: &str) -> Result<String, String> {
    match kind {
        BuiltinTransform::FormatJson => format_json(input, false, false),
        BuiltinTransform::FormatJsonSorted => format_json(input, false, true),
        BuiltinTransform::MinifyJson => format_json(input, true, false),
        BuiltinTransform::StripAnsi => Ok(strip_ansi_escapes(input)),
        BuiltinTransform::SortLines => {
            let mut lines: Vec<&str> = input.split('\n').collect();
            lines.sort();
            Ok(lines.join("\n"))
        }
        BuiltinTransform::SortUnique => {
            let set: BTreeSet<&str> = input.split('\n').collect();
            Ok(set.into_iter().collect::<Vec<_>>().join("\n"))
        }
        BuiltinTransform::ReverseLines => {
            let mut lines: Vec<&str> = input.split('\n').collect();
            lines.reverse();
            Ok(lines.join("\n"))
        }
        BuiltinTransform::TrimTrailingWhitespace => {
            let lines: Vec<&str> = input
                .split('\n')
                .map(|l| l.trim_end_matches(&[' ', '\t', '\r'][..]))
                .collect();
            Ok(lines.join("\n"))
        }
        BuiltinTransform::RemoveBlankLines => {
            let lines: Vec<&str> = input
                .split('\n')
                .filter(|l| !l.trim().is_empty())
                .collect();
            Ok(lines.join("\n"))
        }
        BuiltinTransform::Uppercase => Ok(input.to_uppercase()),
        BuiltinTransform::Lowercase => Ok(input.to_lowercase()),
    }
}

/// Pipes `input` through an external CLI command (`sh -c <command>`) with a safety timeout.
///
/// Uses background reader/writer threads so large buffers never deadlock OS pipe buffers.
pub fn run_shell_pipeline(
    command: &str,
    input: &str,
    timeout: Duration,
) -> Result<String, String> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Err("Empty shell command".to_string());
    }

    let mut cmd = if cfg!(target_os = "windows") {
        let mut c = Command::new("cmd");
        c.args(["/C", trimmed]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", trimmed]);
        c
    };

    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to spawn `{trimmed}`: {e}"))?;

    // Feed stdin on a background thread to avoid pipe deadlock on large buffers.
    let mut stdin_bytes = input.as_bytes().to_vec();
    if !stdin_bytes.is_empty() && !stdin_bytes.ends_with(b"\n") {
        stdin_bytes.push(b'\n');
    }
    let stdin_handle = child.stdin.take().map(|mut stdin| {
        thread::spawn(move || {
            let _ = stdin.write_all(&stdin_bytes);
            let _ = stdin.flush();
        })
    });

    // Drain stdout and stderr concurrently so the child never blocks on full pipe buffers.
    let stdout_handle = child.stdout.take().map(|mut stdout| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stdout.read_to_end(&mut buf);
            buf
        })
    });
    let stderr_handle = child.stderr.take().map(|mut stderr| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf);
            buf
        })
    });

    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "Command `{trimmed}` timed out after {}s",
                        timeout.as_secs()
                    ));
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                let _ = child.kill();
                return Err(format!("Failed waiting for `{trimmed}`: {e}"));
            }
        }
    };

    if let Some(h) = stdin_handle {
        let _ = h.join();
    }
    let stdout_bytes = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr_bytes = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    if !status.success() {
        let stderr_text = String::from_utf8_lossy(&stderr_bytes);
        let first_line = stderr_text.lines().next().unwrap_or("").trim();
        let code = status
            .code()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "signal".to_string());
        return if first_line.is_empty() {
            Err(format!("`{trimmed}` exited with status {code}"))
        } else {
            Err(format!("`{trimmed}` failed ({code}): {first_line}"))
        };
    }

    let mut out = String::from_utf8_lossy(&stdout_bytes).into_owned();
    // Normalize CRLF -> LF and strip one trailing POSIX newline to match RopeEditor convention.
    if out.contains('\r') {
        out = out.replace("\r\n", "\n").replace('\r', "\n");
    }
    if out.ends_with('\n') && !input.ends_with('\n') {
        out.pop();
    }
    Ok(out)
}

/// Strips ANSI CSI (`\x1b[...m`) and OSC (`\x1b]...(\x07|\x1b\\)`) terminal escape sequences.
pub fn strip_ansi_escapes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'[' => {
                    // CSI sequence: ESC [ <params> <final byte 0x40..=0x7E>
                    i += 2;
                    while i < bytes.len() && !(0x40..=0x7E).contains(&bytes[i]) {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                    continue;
                }
                b']' => {
                    // OSC sequence: ESC ] ... BEL or ST (ESC \)
                    i += 2;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                    continue;
                }
                _ => {
                    i += 2;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

// --- Zero-dependency Pure-Rust JSON Parser & Formatter (pretty / sorted-keys / minify) ---

#[derive(Debug, Clone)]
enum JsonValue {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

struct JsonParser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<JsonValue, String> {
        if depth > 128 {
            return Err("JSON nesting too deep".to_string());
        }
        self.skip_ws();
        let &b = self
            .bytes
            .get(self.pos)
            .ok_or_else(|| "Unexpected end of JSON input".to_string())?;
        match b {
            b'{' => self.parse_object(depth + 1),
            b'[' => self.parse_array(depth + 1),
            b'"' => self.parse_string().map(JsonValue::String),
            b't' => self.expect_lit("true", JsonValue::Bool(true)),
            b'f' => self.expect_lit("false", JsonValue::Bool(false)),
            b'n' => self.expect_lit("null", JsonValue::Null),
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => Err(format!(
                "Unexpected character '{}' at byte {}",
                b as char, self.pos
            )),
        }
    }

    fn expect_lit(&mut self, lit: &str, val: JsonValue) -> Result<JsonValue, String> {
        if self.src[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            Err(format!("Invalid JSON literal at byte {}", self.pos))
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        let start = self.pos;
        if self.bytes.get(self.pos) != Some(&b'"') {
            return Err(format!("Expected '\"' at byte {}", self.pos));
        }
        self.pos += 1;
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b'\\' => {
                    self.pos += 2;
                }
                b'"' => {
                    self.pos += 1;
                    // Preserve exact raw JSON string slice including escapes!
                    return Ok(self.src[start..self.pos].to_string());
                }
                _ => {
                    self.pos += 1;
                }
            }
        }
        Err("Unterminated JSON string".to_string())
    }

    fn parse_number(&mut self) -> Result<JsonValue, String> {
        let start = self.pos;
        if self.bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        let digits_start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        if self.pos == digits_start {
            return Err(format!("Invalid JSON number at byte {start}"));
        }
        if self.bytes.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            let frac_start = self.pos;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
            if self.pos == frac_start {
                return Err(format!("Invalid JSON fraction at byte {start}"));
            }
        }
        if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let exp_start = self.pos;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
            if self.pos == exp_start {
                return Err(format!("Invalid JSON exponent at byte {start}"));
            }
        }
        Ok(JsonValue::Number(self.src[start..self.pos].to_string()))
    }

    fn parse_array(&mut self, depth: usize) -> Result<JsonValue, String> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b']') {
            self.pos += 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            items.push(self.parse_value(depth)?);
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonValue::Array(items));
                }
                _ => return Err(format!("Expected ',' or ']' at byte {}", self.pos)),
            }
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<JsonValue, String> {
        self.pos += 1; // '{'
        let mut entries = Vec::new();
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b'}') {
            self.pos += 1;
            return Ok(JsonValue::Object(entries));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.bytes.get(self.pos) != Some(&b':') {
                return Err(format!("Expected ':' after key at byte {}", self.pos));
            }
            self.pos += 1;
            let val = self.parse_value(depth)?;
            entries.push((key, val));
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonValue::Object(entries));
                }
                _ => return Err(format!("Expected ',' or '}}' at byte {}", self.pos)),
            }
        }
    }
}

fn format_json(input: &str, minify: bool, sort_keys: bool) -> Result<String, String> {
    let mut parser = JsonParser::new(input);
    let mut val = parser.parse_value(0)?;
    parser.skip_ws();
    if parser.pos < parser.bytes.len() {
        return Err(format!(
            "Trailing non-JSON content at byte {}",
            parser.pos
        ));
    }
    if sort_keys {
        sort_json_keys(&mut val);
    }
    let mut out = String::with_capacity(input.len() + 64);
    write_json(&val, &mut out, minify, 0);
    Ok(out)
}

fn sort_json_keys(val: &mut JsonValue) {
    match val {
        JsonValue::Array(items) => {
            for item in items {
                sort_json_keys(item);
            }
        }
        JsonValue::Object(entries) => {
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            for (_, v) in entries {
                sort_json_keys(v);
            }
        }
        _ => {}
    }
}

fn write_json(val: &JsonValue, out: &mut String, minify: bool, indent: usize) {
    match val {
        JsonValue::Null => out.push_str("null"),
        JsonValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        JsonValue::Number(n) => out.push_str(n),
        JsonValue::String(s) => out.push_str(s),
        JsonValue::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                if !minify {
                    out.push('\n');
                    out.push_str(&"  ".repeat(indent + 1));
                }
                write_json(item, out, minify, indent + 1);
            }
            if !minify {
                out.push('\n');
                out.push_str(&"  ".repeat(indent));
            }
            out.push(']');
        }
        JsonValue::Object(entries) => {
            if entries.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (idx, (k, v)) in entries.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                if !minify {
                    out.push('\n');
                    out.push_str(&"  ".repeat(indent + 1));
                }
                out.push_str(k);
                out.push(':');
                if !minify {
                    out.push(' ');
                }
                write_json(v, out, minify, indent + 1);
            }
            if !minify {
                out.push('\n');
                out.push_str(&"  ".repeat(indent));
            }
            out.push('}');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_json_pretty_sorted_and_minify_roundtrip() {
        let raw = r#"{"z":1,"a":[true,null,"hi"]}"#;
        let pretty = apply_builtin(BuiltinTransform::FormatJsonSorted, raw).expect("pretty");
        assert_eq!(
            pretty,
            "{\n  \"a\": [\n    true,\n    null,\n    \"hi\"\n  ],\n  \"z\": 1\n}"
        );
        let mini = apply_builtin(BuiltinTransform::MinifyJson, &pretty).expect("minify");
        assert_eq!(mini, r#"{"a":[true,null,"hi"],"z":1}"#);
        assert!(apply_builtin(BuiltinTransform::FormatJson, "{broken").is_err());
    }

    #[test]
    fn builtin_strip_ansi_sort_uniq_and_trim_work() {
        let colored = "\x1b[31mERROR\x1b[0m: \x1b[1;32mok\x1b[0m";
        assert_eq!(
            apply_builtin(BuiltinTransform::StripAnsi, colored).unwrap(),
            "ERROR: ok"
        );

        assert_eq!(
            apply_builtin(BuiltinTransform::SortUnique, "b\na\nb\nc").unwrap(),
            "a\nb\nc"
        );
        assert_eq!(
            apply_builtin(BuiltinTransform::TrimTrailingWhitespace, "foo   \nbar\t ").unwrap(),
            "foo\nbar"
        );
        assert_eq!(
            apply_builtin(BuiltinTransform::RemoveBlankLines, "a\n\n  \nb").unwrap(),
            "a\nb"
        );
    }

    #[test]
    fn external_shell_pipeline_transforms_and_reports_errors() {
        let out = run_shell_pipeline("tr 'a-z' 'A-Z'", "hello\nworld", DEFAULT_PIPELINE_TIMEOUT)
            .expect("tr pipeline");
        assert_eq!(out, "HELLO\nWORLD");

        let err = run_shell_pipeline("exit 7", "data", DEFAULT_PIPELINE_TIMEOUT).unwrap_err();
        assert!(err.contains("7"));
    }
}
