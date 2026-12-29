use std::path::Path;

use ratatui::style::{Color, Modifier};
use ropey::Rope;
use unicode_segmentation::UnicodeSegmentation;

use crate::config::theme::SyntaxPalette;

/// Supported programming, config, and markup languages for syntax highlighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SyntaxLang {
    #[default]
    Plain,
    Rust,
    Python,
    JavaScript,
    TypeScript,
    Json,
    Toml,
    Yaml,
    Go,
    C,
    Cpp,
    Shell,
    Sql,
    Html,
    Css,
    Markdown,
    Lua,
    Diff,
}

impl SyntaxLang {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Plain => "Plain",
            Self::Rust => "Rust",
            Self::Python => "Python",
            Self::JavaScript => "JS",
            Self::TypeScript => "TS",
            Self::Json => "JSON",
            Self::Toml => "TOML",
            Self::Yaml => "YAML",
            Self::Go => "Go",
            Self::C => "C",
            Self::Cpp => "C++",
            Self::Shell => "Shell",
            Self::Sql => "SQL",
            Self::Html => "HTML",
            Self::Css => "CSS",
            Self::Markdown => "Markdown",
            Self::Lua => "Lua",
            Self::Diff => "Diff",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "plain" | "text" | "txt" | "none" | "off" => Some(Self::Plain),
            "rs" | "rust" => Some(Self::Rust),
            "py" | "python" | "python3" => Some(Self::Python),
            "js" | "mjs" | "cjs" | "jsx" | "javascript" => Some(Self::JavaScript),
            "ts" | "mts" | "cts" | "tsx" | "typescript" => Some(Self::TypeScript),
            "json" | "jsonc" => Some(Self::Json),
            "toml" => Some(Self::Toml),
            "yml" | "yaml" => Some(Self::Yaml),
            "go" | "golang" => Some(Self::Go),
            "c" | "h" => Some(Self::C),
            "cpp" | "cc" | "cxx" | "hpp" | "hxx" | "c++" => Some(Self::Cpp),
            "sh" | "bash" | "zsh" | "fish" | "shell" => Some(Self::Shell),
            "sql" | "sqlite" | "postgres" => Some(Self::Sql),
            "html" | "htm" | "xml" | "svg" => Some(Self::Html),
            "css" | "scss" | "less" => Some(Self::Css),
            "md" | "markdown" => Some(Self::Markdown),
            "lua" => Some(Self::Lua),
            "diff" | "patch" => Some(Self::Diff),
            _ => None,
        }
    }

    /// Detects language from a file path (extension or well-known filename).
    pub fn detect_from_path(path: &Path) -> Option<Self> {
        if let Some(ext) = path.extension().and_then(|e| e.to_str())
            && let Some(lang) = Self::from_name(ext)
            && lang != Self::Plain
        {
            return Some(lang);
        }
        let name = path.file_name().and_then(|n| n.to_str())?;
        let lower = name.to_ascii_lowercase();
        match lower.as_str() {
            "cargo.lock" | "cargo.toml" | "pyproject.toml" => Some(Self::Toml),
            "makefile" | "dockerfile" | ".bashrc" | ".zshrc" | ".profile" => Some(Self::Shell),
            "cmakelists.txt" => Some(Self::Shell),
            _ => None,
        }
    }

    /// Lightweight content-based auto-detection so pasted Scratch/Stdin buffers get
    /// syntax highlighting automatically (e.g., JSON API responses, Rust, TOML, Python, Diff).
    pub fn detect_from_content(rope: &Rope) -> Self {
        let max_lines = rope.len_lines().min(20);
        let mut first_non_empty: Option<String> = None;
        let mut sample_lines: Vec<String> = Vec::with_capacity(max_lines);

        for i in 0..max_lines {
            let line = rope.line(i).to_string();
            let trimmed = line.trim();
            if !trimmed.is_empty() && first_non_empty.is_none() {
                first_non_empty = Some(trimmed.to_string());
            }
            sample_lines.push(line);
        }

        let Some(first) = first_non_empty else {
            return Self::Plain;
        };

        // 1. Shebang detection
        if let Some(rest) = first.strip_prefix("#!") {
            if rest.contains("python") {
                return Self::Python;
            }
            if rest.contains("node") || rest.contains("deno") || rest.contains("bun") {
                return Self::JavaScript;
            }
            if rest.contains("lua") {
                return Self::Lua;
            }
            if rest.contains("sh") || rest.contains("bash") || rest.contains("zsh") {
                return Self::Shell;
            }
        }

        // 2. Unified Diff
        if first.starts_with("diff --git ")
            || first.starts_with("--- a/")
            || first.starts_with("@@ -")
        {
            return Self::Diff;
        }

        // 3. JSON
        if (first.starts_with('{') || first.starts_with('['))
            && sample_lines.iter().any(|l| l.contains("\":"))
        {
            return Self::Json;
        }

        // 4. HTML / XML
        if first.starts_with("<!DOCTYPE")
            || first.starts_with("<!doctype")
            || first.starts_with("<html")
            || first.starts_with("<?xml")
        {
            return Self::Html;
        }

        // 5. TOML (`[section]` + `key = value`)
        let has_toml_header = sample_lines.iter().any(|l| {
            let t = l.trim();
            t.starts_with('[') && t.ends_with(']') && !t.contains(':') && t.len() >= 3
        });
        let has_eq = sample_lines.iter().any(|l| {
            let t = l.trim();
            !t.starts_with('#') && t.contains(" = ")
        });
        if has_toml_header && has_eq {
            return Self::Toml;
        }

        // 6. Rust
        if sample_lines.iter().any(|l| {
            let t = l.trim();
            t.starts_with("fn ")
                || t.starts_with("pub fn ")
                || t.starts_with("use ")
                || t.starts_with("impl ")
                || t.starts_with("pub struct ")
                || t.starts_with("#[derive(")
        }) {
            return Self::Rust;
        }

        // 7. Python
        if sample_lines.iter().any(|l| {
            let t = l.trim();
            (t.starts_with("def ") && t.ends_with(':'))
                || (t.starts_with("class ") && t.ends_with(':'))
                || (t.starts_with("from ") && t.contains(" import "))
        }) {
            return Self::Python;
        }

        // 8. Lua
        if sample_lines.iter().any(|l| {
            let t = l.trim();
            t.starts_with("local ")
                || t.starts_with("reflex.")
                || (t.starts_with("function ") && t.contains('('))
        }) {
            return Self::Lua;
        }

        // 9. Go
        if sample_lines.iter().any(|l| {
            let t = l.trim();
            t.starts_with("package ") || t.starts_with("func ")
        }) {
            return Self::Go;
        }

        // 10. JS / TS
        if sample_lines.iter().any(|l| {
            let t = l.trim();
            t.starts_with("import ") && t.contains(" from ")
                || t.starts_with("export default ")
                || t.starts_with("interface ")
                || t.starts_with("const ") && t.contains(" => ")
        }) {
            return Self::TypeScript;
        }

        // 11. Markdown
        if first.starts_with("# ") || first.starts_with("## ") {
            return Self::Markdown;
        }

        Self::Plain
    }

    pub fn detect(path: Option<&Path>, rope: &Rope) -> Self {
        if let Some(p) = path
            && let Some(lang) = Self::detect_from_path(p)
        {
            return lang;
        }
        Self::detect_from_content(rope)
    }
}

/// Semantic syntax token classification mapped to `Theme::syntax`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Keyword,
    String,
    Comment,
    Number,
    TypeName,
    Function,
    Operator,
    Constant,
    Attribute,
    Punctuation,
}

impl TokenKind {
    pub fn color_and_modifier(self, palette: &SyntaxPalette) -> (Color, Modifier) {
        match self {
            Self::Keyword => (palette.keyword.to_color(), Modifier::BOLD),
            Self::String => (palette.string.to_color(), Modifier::empty()),
            Self::Comment => (palette.comment.to_color(), Modifier::ITALIC),
            Self::Number => (palette.number.to_color(), Modifier::empty()),
            Self::TypeName => (palette.type_name.to_color(), Modifier::empty()),
            Self::Function => (palette.function.to_color(), Modifier::empty()),
            Self::Operator => (palette.operator.to_color(), Modifier::empty()),
            Self::Constant => (palette.constant.to_color(), Modifier::empty()),
            Self::Attribute => (palette.attribute.to_color(), Modifier::empty()),
            Self::Punctuation => (palette.punctuation.to_color(), Modifier::empty()),
        }
    }
}

/// Grapheme-indexed half-open token span `[start, end)` on a single line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyntaxSpan {
    pub start: usize,
    pub end: usize,
    pub kind: TokenKind,
}

/// Multi-line lexer state carried across consecutive lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum LexState {
    #[default]
    Normal,
    BlockComment { depth: usize },
    LuaBlockComment,
    HtmlComment,
    TripleQuote(char),
    BacktickString,
}

/// Per-pane syntax highlight cache keyed by buffer revision and language.
#[derive(Debug, Clone, Default)]
pub struct SyntaxCache {
    revision: u64,
    lang: SyntaxLang,
    lines: Vec<Vec<SyntaxSpan>>,
}

impl SyntaxCache {
    pub fn lang(&self) -> SyntaxLang {
        self.lang
    }

    pub fn ensure_up_to_date(
        &mut self,
        revision: u64,
        rope: &Rope,
        path: Option<&Path>,
        override_lang: Option<SyntaxLang>,
    ) {
        let lang = override_lang.unwrap_or_else(|| SyntaxLang::detect(path, rope));
        if self.revision == revision && self.lang == lang && !self.lines.is_empty() {
            return;
        }
        self.revision = revision;
        self.lang = lang;
        self.lines = highlight_rope(rope, lang);
    }

    pub fn line_spans(&self, line_idx: usize) -> &[SyntaxSpan] {
        self.lines.get(line_idx).map(Vec::as_slice).unwrap_or(&[])
    }
}

/// Highlights an entire `Rope` into grapheme-indexed token spans per line.
pub fn highlight_rope(rope: &Rope, lang: SyntaxLang) -> Vec<Vec<SyntaxSpan>> {
    let line_count = rope.len_lines().max(1);
    if lang == SyntaxLang::Plain {
        return vec![Vec::new(); line_count];
    }

    let mut result = Vec::with_capacity(line_count);
    let mut state = LexState::Normal;

    for idx in 0..line_count {
        let raw = rope.line(idx).to_string();
        let line = raw.trim_end_matches(&['\n', '\r'][..]);
        let spans = highlight_line_with_state(line, lang, &mut state);
        result.push(spans);
    }

    result
}

/// Highlights a single line cleanly (stateless convenience helper used by Unified View & tests).
pub fn highlight_single_line(line: &str, lang: SyntaxLang) -> Vec<SyntaxSpan> {
    if lang == SyntaxLang::Plain {
        return Vec::new();
    }
    let mut state = LexState::Normal;
    highlight_line_with_state(line, lang, &mut state)
}

fn highlight_line_with_state(line: &str, lang: SyntaxLang, state: &mut LexState) -> Vec<SyntaxSpan> {
    if line.is_empty() || line.len() > 8_192 {
        return Vec::new();
    }

    // Specialized line-oriented formats first.
    match lang {
        SyntaxLang::Diff => return highlight_diff_line(line),
        SyntaxLang::Markdown => return highlight_markdown_line(line),
        SyntaxLang::Toml => return highlight_toml_line(line),
        SyntaxLang::Yaml => return highlight_yaml_line(line),
        SyntaxLang::Json => return highlight_json_line(line),
        _ => {}
    }

    let mut byte_spans: Vec<(usize, usize, TokenKind)> = Vec::new();
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    let has_c_comments = matches!(
        lang,
        SyntaxLang::Rust
            | SyntaxLang::JavaScript
            | SyntaxLang::TypeScript
            | SyntaxLang::Go
            | SyntaxLang::C
            | SyntaxLang::Cpp
            | SyntaxLang::Css
    );
    let has_hash_comments = matches!(lang, SyntaxLang::Python | SyntaxLang::Shell);
    let has_dash_comments = matches!(lang, SyntaxLang::Lua | SyntaxLang::Sql);
    let is_html = lang == SyntaxLang::Html;

    while i < len {
        // 1. Continue multi-line constructs
        match *state {
            LexState::BlockComment { mut depth } => {
                let start = i;
                while i < len {
                    if lang == SyntaxLang::Rust && i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                        depth += 1;
                        i += 2;
                    } else if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        depth = depth.saturating_sub(1);
                        i += 2;
                        if depth == 0 {
                            *state = LexState::Normal;
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
                if *state != LexState::Normal {
                    *state = LexState::BlockComment { depth };
                }
                byte_spans.push((start, i, TokenKind::Comment));
                continue;
            }
            LexState::LuaBlockComment => {
                let start = i;
                if let Some(pos) = line[i..].find("]]") {
                    i += pos + 2;
                    *state = LexState::Normal;
                } else {
                    i = len;
                }
                byte_spans.push((start, i, TokenKind::Comment));
                continue;
            }
            LexState::HtmlComment => {
                let start = i;
                if let Some(pos) = line[i..].find("-->") {
                    i += pos + 3;
                    *state = LexState::Normal;
                } else {
                    i = len;
                }
                byte_spans.push((start, i, TokenKind::Comment));
                continue;
            }
            LexState::TripleQuote(q) => {
                let start = i;
                let needle = if q == '"' { "\"\"\"" } else { "'''" };
                if let Some(pos) = line[i..].find(needle) {
                    i += pos + 3;
                    *state = LexState::Normal;
                } else {
                    i = len;
                }
                byte_spans.push((start, i, TokenKind::String));
                continue;
            }
            LexState::BacktickString => {
                let start = i;
                while i < len {
                    if bytes[i] == b'\\' && i + 1 < len {
                        i += 2;
                    } else if bytes[i] == b'`' {
                        i += 1;
                        *state = LexState::Normal;
                        break;
                    } else {
                        i += 1;
                    }
                }
                byte_spans.push((start, i, TokenKind::String));
                continue;
            }
            LexState::Normal => {}
        }

        let b = bytes[i];

        // Skip whitespace quickly
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // 2. Comments
        if has_c_comments && i + 1 < len && b == b'/' && bytes[i + 1] == b'/' {
            byte_spans.push((i, len, TokenKind::Comment));
            break;
        }
        if has_c_comments && i + 1 < len && b == b'/' && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            *state = LexState::BlockComment { depth: 1 };
            // Continue loop to scan rest of line in BlockComment state
            let mut depth = 1usize;
            while i < len {
                if lang == SyntaxLang::Rust && i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        *state = LexState::Normal;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            if *state != LexState::Normal {
                *state = LexState::BlockComment { depth };
            }
            byte_spans.push((start, i, TokenKind::Comment));
            continue;
        }
        if has_hash_comments && b == b'#' {
            byte_spans.push((i, len, TokenKind::Comment));
            break;
        }
        if has_dash_comments && i + 1 < len && b == b'-' && bytes[i + 1] == b'-' {
            if lang == SyntaxLang::Lua && line[i..].starts_with("--[[") {
                let start = i;
                i += 4;
                if let Some(pos) = line[i..].find("]]") {
                    i += pos + 2;
                } else {
                    i = len;
                    *state = LexState::LuaBlockComment;
                }
                byte_spans.push((start, i, TokenKind::Comment));
                continue;
            }
            byte_spans.push((i, len, TokenKind::Comment));
            break;
        }
        if is_html && line[i..].starts_with("<!--") {
            let start = i;
            i += 4;
            if let Some(pos) = line[i..].find("-->") {
                i += pos + 3;
            } else {
                i = len;
                *state = LexState::HtmlComment;
            }
            byte_spans.push((start, i, TokenKind::Comment));
            continue;
        }

        // 3. Attributes / Preprocessor / Decorators
        if lang == SyntaxLang::Rust && b == b'#' && i + 1 < len && (bytes[i + 1] == b'[' || bytes[i + 1] == b'!') {
            let start = i;
            if let Some(close) = line[i..].find(']') {
                i += close + 1;
            } else {
                i = len;
            }
            byte_spans.push((start, i, TokenKind::Attribute));
            continue;
        }
        if matches!(lang, SyntaxLang::C | SyntaxLang::Cpp) && b == b'#' {
            let start = i;
            i += 1;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            byte_spans.push((start, i, TokenKind::Attribute));
            continue;
        }
        if matches!(lang, SyntaxLang::Python | SyntaxLang::TypeScript | SyntaxLang::JavaScript)
            && b == b'@'
        {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.') {
                i += 1;
            }
            byte_spans.push((start, i, TokenKind::Attribute));
            continue;
        }

        // 4. HTML tags
        if is_html && b == b'<' {
            let start = i;
            i += 1;
            if i < len && (bytes[i] == b'/' || bytes[i] == b'!' || bytes[i] == b'?') {
                i += 1;
            }
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b':') {
                i += 1;
            }
            byte_spans.push((start, i, TokenKind::Keyword));
            continue;
        }

        // 5. Strings
        if lang == SyntaxLang::Python
            && (line[i..].starts_with("\"\"\"") || line[i..].starts_with("'''"))
        {
            let q = b as char;
            let needle = if q == '"' { "\"\"\"" } else { "'''" };
            let start = i;
            i += 3;
            if let Some(pos) = line[i..].find(needle) {
                i += pos + 3;
            } else {
                i = len;
                *state = LexState::TripleQuote(q);
            }
            byte_spans.push((start, i, TokenKind::String));
            continue;
        }
        if lang == SyntaxLang::Lua && line[i..].starts_with("[[") {
            let start = i;
            i += 2;
            if let Some(pos) = line[i..].find("]]") {
                i += pos + 2;
            } else {
                i = len;
            }
            byte_spans.push((start, i, TokenKind::String));
            continue;
        }
        if b == b'`' && matches!(lang, SyntaxLang::JavaScript | SyntaxLang::TypeScript | SyntaxLang::Go | SyntaxLang::Shell) {
            let start = i;
            i += 1;
            let mut closed = false;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                } else if bytes[i] == b'`' {
                    i += 1;
                    closed = true;
                    break;
                } else {
                    i += 1;
                }
            }
            if !closed {
                *state = LexState::BacktickString;
            }
            byte_spans.push((start, i, TokenKind::String));
            continue;
        }
        if b == b'"' || (b == b'\'' && lang != SyntaxLang::Rust) {
            let quote = b;
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                } else if bytes[i] == quote {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            byte_spans.push((start, i, TokenKind::String));
            continue;
        }
        // Rust char literal vs lifetime (`'a` vs `'x'` vs `'\n'`)
        if b == b'\'' && lang == SyntaxLang::Rust {
            let start = i;
            if i + 2 < len && bytes[i + 1] != b'\\' && bytes[i + 2] == b'\'' {
                i += 3;
                byte_spans.push((start, i, TokenKind::String));
                continue;
            } else if i + 3 < len && bytes[i + 1] == b'\\' && bytes[i + 3] == b'\'' {
                i += 4;
                byte_spans.push((start, i, TokenKind::String));
                continue;
            } else if i + 1 < len && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_') {
                i += 2;
                while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                byte_spans.push((start, i, TokenKind::Attribute));
                continue;
            }
        }

        // 6. Shell variables (`$VAR`, `${VAR}`)
        if lang == SyntaxLang::Shell && b == b'$' {
            let start = i;
            i += 1;
            if i < len && bytes[i] == b'{' {
                if let Some(end) = line[i..].find('}') {
                    i += end + 1;
                } else {
                    i = len;
                }
            } else {
                while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
            }
            byte_spans.push((start, i, TokenKind::Constant));
            continue;
        }

        // 7. Numbers (hex, binary, float, underscores)
        if b.is_ascii_digit() {
            let start = i;
            if b == b'0' && i + 1 < len && matches!(bytes[i + 1], b'x' | b'X' | b'b' | b'B' | b'o' | b'O') {
                i += 2;
                while i < len && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
                    i += 1;
                }
            } else {
                while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                }
                if i + 1 < len && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                    i += 1;
                    while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                        i += 1;
                    }
                }
                if i < len && matches!(bytes[i], b'e' | b'E') {
                    i += 1;
                    if i < len && matches!(bytes[i], b'+' | b'-') {
                        i += 1;
                    }
                    while i < len && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            // Optional Rust/C numeric suffix (`u32`, `usize`, `f64`)
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            byte_spans.push((start, i, TokenKind::Number));
            continue;
        }

        // 8. Identifiers, keywords, types, constants, functions
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let ident = &line[start..i];
            let next_non_ws = bytes[i..].iter().copied().find(|c| !c.is_ascii_whitespace());

            // Rust macro invocation (`println!`, `vec!`)
            if lang == SyntaxLang::Rust && i < len && bytes[i] == b'!' {
                i += 1;
                byte_spans.push((start, i, TokenKind::Attribute));
                continue;
            }

            if let Some(kind) = classify_identifier(ident, lang, next_non_ws) {
                byte_spans.push((start, i, kind));
            }
            continue;
        }

        // 9. Operators & punctuation
        if matches!(
            b,
            b'+' | b'-' | b'*' | b'/' | b'%' | b'=' | b'!' | b'<' | b'>' | b'&' | b'|' | b'^' | b'~' | b'?'
        ) {
            let start = i;
            i += 1;
            if i < len && matches!(bytes[i], b'=' | b'>' | b'&' | b'|' | b':' | b'<') {
                i += 1;
            }
            byte_spans.push((start, i, TokenKind::Operator));
            continue;
        }

        if matches!(b, b'(' | b')' | b'{' | b'}' | b'[' | b']' | b';' | b',' | b':') {
            byte_spans.push((i, i + 1, TokenKind::Punctuation));
            i += 1;
            continue;
        }

        // Advance safely over multi-byte UTF-8 characters.
        let ch_len = line[i..].chars().next().map(char::len_utf8).unwrap_or(1);
        i += ch_len;
    }

    byte_spans_to_grapheme_spans(line, &byte_spans)
}

fn classify_identifier(ident: &str, lang: SyntaxLang, next_non_ws: Option<u8>) -> Option<TokenKind> {
    let lower_buf;
    let check = if lang == SyntaxLang::Sql {
        lower_buf = ident.to_ascii_lowercase();
        lower_buf.as_str()
    } else {
        ident
    };

    if is_constant(check, lang) {
        return Some(TokenKind::Constant);
    }
    if is_keyword(check, lang) {
        return Some(TokenKind::Keyword);
    }
    if is_builtin_type(check, lang) {
        return Some(TokenKind::TypeName);
    }
    if next_non_ws == Some(b'(') {
        return Some(TokenKind::Function);
    }
    // PascalCase identifiers are typically types (except ALL_CAPS constants)
    let mut chars = ident.chars();
    if let Some(first) = chars.next()
        && first.is_ascii_uppercase()
        && ident.len() > 1
    {
        if ident.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') {
            return Some(TokenKind::Constant);
        }
        return Some(TokenKind::TypeName);
    }
    None
}

fn is_constant(ident: &str, lang: SyntaxLang) -> bool {
    match lang {
        SyntaxLang::Python => matches!(ident, "True" | "False" | "None"),
        SyntaxLang::Lua => matches!(ident, "true" | "false" | "nil"),
        SyntaxLang::Sql => matches!(ident, "true" | "false" | "null"),
        _ => matches!(ident, "true" | "false" | "null" | "nil" | "None" | "Some" | "Ok" | "Err" | "NULL" | "nullptr" | "undefined" | "NaN" | "Infinity"),
    }
}

fn is_builtin_type(ident: &str, lang: SyntaxLang) -> bool {
    match lang {
        SyntaxLang::Rust => matches!(
            ident,
            "bool" | "char" | "str" | "u8" | "u16" | "u32" | "u64" | "u128" | "usize"
                | "i8" | "i16" | "i32" | "i64" | "i128" | "isize" | "f32" | "f64"
                | "String" | "Vec" | "Option" | "Result" | "Box" | "Arc" | "Rc" | "Self"
        ),
        SyntaxLang::Go => matches!(
            ident,
            "bool" | "byte" | "error" | "int" | "int8" | "int16" | "int32" | "int64"
                | "uint" | "uint8" | "uint16" | "uint32" | "uint64" | "uintptr"
                | "float32" | "float64" | "rune" | "string" | "any"
        ),
        SyntaxLang::TypeScript | SyntaxLang::JavaScript => matches!(
            ident,
            "string" | "number" | "boolean" | "void" | "any" | "unknown" | "never" | "object" | "bigint"
        ),
        SyntaxLang::C | SyntaxLang::Cpp => matches!(
            ident,
            "void" | "char" | "short" | "int" | "long" | "float" | "double" | "bool"
                | "signed" | "unsigned" | "size_t" | "uint8_t" | "uint16_t" | "uint32_t"
                | "uint64_t" | "int32_t" | "int64_t" | "auto"
        ),
        SyntaxLang::Python => matches!(
            ident,
            "int" | "float" | "str" | "bool" | "list" | "dict" | "set" | "tuple" | "bytes" | "object"
        ),
        _ => false,
    }
}

fn is_keyword(ident: &str, lang: SyntaxLang) -> bool {
    match lang {
        SyntaxLang::Rust => matches!(
            ident,
            "as" | "async" | "await" | "break" | "const" | "continue" | "crate" | "dyn"
                | "else" | "enum" | "extern" | "fn" | "for" | "if" | "impl" | "in" | "let"
                | "loop" | "match" | "mod" | "move" | "mut" | "pub" | "ref" | "return"
                | "self" | "static" | "struct" | "super" | "trait" | "type" | "unsafe"
                | "use" | "where" | "while"
        ),
        SyntaxLang::Python => matches!(
            ident,
            "and" | "as" | "assert" | "async" | "await" | "break" | "class" | "continue"
                | "def" | "del" | "elif" | "else" | "except" | "finally" | "for" | "from"
                | "global" | "if" | "import" | "in" | "is" | "lambda" | "nonlocal" | "not"
                | "or" | "pass" | "raise" | "return" | "try" | "while" | "with" | "yield"
                | "match" | "case"
        ),
        SyntaxLang::JavaScript | SyntaxLang::TypeScript => matches!(
            ident,
            "async" | "await" | "break" | "case" | "catch" | "class" | "const" | "continue"
                | "debugger" | "default" | "delete" | "do" | "else" | "enum" | "export"
                | "extends" | "finally" | "for" | "from" | "function" | "if" | "implements"
                | "import" | "in" | "instanceof" | "interface" | "let" | "new" | "of"
                | "private" | "protected" | "public" | "readonly" | "return" | "static"
                | "super" | "switch" | "this" | "throw" | "try" | "type" | "typeof" | "var"
                | "void" | "while" | "yield" | "as"
        ),
        SyntaxLang::Go => matches!(
            ident,
            "break" | "case" | "chan" | "const" | "continue" | "default" | "defer" | "else"
                | "fallthrough" | "for" | "func" | "go" | "goto" | "if" | "import" | "interface"
                | "map" | "package" | "range" | "return" | "select" | "struct" | "switch"
                | "type" | "var"
        ),
        SyntaxLang::C | SyntaxLang::Cpp => matches!(
            ident,
            "break" | "case" | "catch" | "class" | "const" | "constexpr" | "continue"
                | "default" | "delete" | "do" | "else" | "enum" | "explicit" | "extern"
                | "for" | "friend" | "goto" | "if" | "inline" | "namespace" | "new"
                | "noexcept" | "operator" | "override" | "private" | "protected" | "public"
                | "return" | "sizeof" | "static" | "struct" | "switch" | "template" | "this"
                | "throw" | "try" | "typedef" | "typename" | "union" | "using" | "virtual"
                | "volatile" | "while"
        ),
        SyntaxLang::Shell => matches!(
            ident,
            "if" | "then" | "else" | "elif" | "fi" | "for" | "in" | "do" | "done" | "while"
                | "until" | "case" | "esac" | "function" | "return" | "local" | "export"
                | "unset" | "readonly" | "shift" | "exit" | "echo" | "set"
        ),
        SyntaxLang::Sql => matches!(
            ident,
            "select" | "from" | "where" | "join" | "inner" | "left" | "right" | "outer"
                | "on" | "group" | "by" | "order" | "having" | "limit" | "offset" | "insert"
                | "into" | "values" | "update" | "set" | "delete" | "create" | "table"
                | "index" | "view" | "drop" | "alter" | "add" | "as" | "and" | "or" | "not"
                | "in" | "is" | "like" | "distinct" | "union" | "all" | "case" | "when"
                | "then" | "else" | "end" | "primary" | "key" | "foreign" | "references"
                | "with" | "returning"
        ),
        SyntaxLang::Lua => matches!(
            ident,
            "and" | "break" | "do" | "else" | "elseif" | "end" | "for" | "function" | "goto"
                | "if" | "in" | "local" | "not" | "or" | "repeat" | "return" | "then" | "until"
                | "while"
        ),
        SyntaxLang::Css => matches!(
            ident,
            "important" | "media" | "keyframes" | "import" | "from" | "to"
        ),
        _ => false,
    }
}

fn highlight_json_line(line: &str) -> Vec<SyntaxSpan> {
    let mut byte_spans = Vec::new();
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'"' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            let next_non_ws = bytes[i..].iter().copied().find(|c| !c.is_ascii_whitespace());
            let kind = if next_non_ws == Some(b':') {
                TokenKind::Function
            } else {
                TokenKind::String
            };
            byte_spans.push((start, i, kind));
            continue;
        }
        if b.is_ascii_digit() || (b == b'-' && i + 1 < len && bytes[i + 1].is_ascii_digit()) {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_digit() || matches!(bytes[i], b'.' | b'e' | b'E' | b'+' | b'-')) {
                i += 1;
            }
            byte_spans.push((start, i, TokenKind::Number));
            continue;
        }
        if b.is_ascii_alphabetic() {
            let start = i;
            while i < len && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            let word = &line[start..i];
            if matches!(word, "true" | "false" | "null") {
                byte_spans.push((start, i, TokenKind::Constant));
            }
            continue;
        }
        if matches!(b, b'{' | b'}' | b'[' | b']' | b':' | b',') {
            byte_spans.push((i, i + 1, TokenKind::Punctuation));
            i += 1;
            continue;
        }
        let ch_len = line[i..].chars().next().map(char::len_utf8).unwrap_or(1);
        i += ch_len;
    }

    byte_spans_to_grapheme_spans(line, &byte_spans)
}

fn highlight_toml_line(line: &str) -> Vec<SyntaxSpan> {
    let mut byte_spans = Vec::new();
    let trimmed = line.trim_start();
    let lead = line.len() - trimmed.len();

    if trimmed.starts_with('#') {
        byte_spans.push((lead, line.len(), TokenKind::Comment));
        return byte_spans_to_grapheme_spans(line, &byte_spans);
    }

    if trimmed.starts_with('[') {
        let end_bracket = trimmed
            .find('#')
            .map(|h| lead + h)
            .unwrap_or(line.len());
        byte_spans.push((lead, end_bracket, TokenKind::Keyword));
        if end_bracket < line.len() {
            byte_spans.push((end_bracket, line.len(), TokenKind::Comment));
        }
        return byte_spans_to_grapheme_spans(line, &byte_spans);
    }

    // Key = value
    if let Some(eq_rel) = trimmed.find('=') {
        let key_end = lead + eq_rel;
        byte_spans.push((lead, key_end, TokenKind::Function));
        byte_spans.push((key_end, key_end + 1, TokenKind::Operator));
        highlight_toml_value(line, key_end + 1, &mut byte_spans);
        return byte_spans_to_grapheme_spans(line, &byte_spans);
    }

    byte_spans_to_grapheme_spans(line, &byte_spans)
}

fn highlight_toml_value(line: &str, mut i: usize, byte_spans: &mut Vec<(usize, usize, TokenKind)>) {
    let bytes = line.as_bytes();
    let len = bytes.len();
    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'#' {
            byte_spans.push((i, len, TokenKind::Comment));
            break;
        }
        if b == b'"' || b == b'\'' {
            let quote = b;
            let start = i;
            i += 1;
            while i < len {
                if quote == b'"' && bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                } else if bytes[i] == quote {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            byte_spans.push((start, i, TokenKind::String));
            continue;
        }
        if b.is_ascii_digit() || (b == b'-' && i + 1 < len && bytes[i + 1].is_ascii_digit()) {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'.' | b'_' | b'-' | b':')) {
                i += 1;
            }
            byte_spans.push((start, i, TokenKind::Number));
            continue;
        }
        if b.is_ascii_alphabetic() {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if matches!(&line[start..i], "true" | "false") {
                byte_spans.push((start, i, TokenKind::Constant));
            }
            continue;
        }
        if matches!(b, b'[' | b']' | b'{' | b'}' | b',' | b'=') {
            byte_spans.push((i, i + 1, TokenKind::Punctuation));
            i += 1;
            continue;
        }
        let ch_len = line[i..].chars().next().map(char::len_utf8).unwrap_or(1);
        i += ch_len;
    }
}

fn highlight_yaml_line(line: &str) -> Vec<SyntaxSpan> {
    let mut byte_spans = Vec::new();
    let trimmed = line.trim_start();
    let lead = line.len() - trimmed.len();
    if trimmed.starts_with('#') {
        byte_spans.push((lead, line.len(), TokenKind::Comment));
        return byte_spans_to_grapheme_spans(line, &byte_spans);
    }
    if trimmed == "---" || trimmed == "..." {
        byte_spans.push((lead, line.len(), TokenKind::Keyword));
        return byte_spans_to_grapheme_spans(line, &byte_spans);
    }

    let mut start = lead;
    if let Some(rest) = trimmed.strip_prefix("- ") {
        byte_spans.push((lead, lead + 1, TokenKind::Operator));
        start = line.len() - rest.len();
    }

    if let Some(colon_rel) = line[start..].find(':') {
        let colon_pos = start + colon_rel;
        let after = line.as_bytes().get(colon_pos + 1).copied();
        if after.is_none() || after.is_some_and(|c| c.is_ascii_whitespace()) {
            byte_spans.push((start, colon_pos, TokenKind::Function));
            byte_spans.push((colon_pos, colon_pos + 1, TokenKind::Punctuation));
            highlight_toml_value(line, colon_pos + 1, &mut byte_spans);
            return byte_spans_to_grapheme_spans(line, &byte_spans);
        }
    }

    highlight_toml_value(line, start, &mut byte_spans);
    byte_spans_to_grapheme_spans(line, &byte_spans)
}

fn highlight_markdown_line(line: &str) -> Vec<SyntaxSpan> {
    let mut byte_spans = Vec::new();
    let trimmed = line.trim_start();
    let lead = line.len() - trimmed.len();

    if trimmed.starts_with('#') {
        byte_spans.push((lead, line.len(), TokenKind::Keyword));
    } else if trimmed.starts_with("```") {
        byte_spans.push((lead, line.len(), TokenKind::Attribute));
    } else if trimmed.starts_with('>') {
        byte_spans.push((lead, line.len(), TokenKind::Comment));
    } else {
        if trimmed.starts_with("- ") || trimmed.starts_with("* ") || trimmed.starts_with("+ ") {
            byte_spans.push((lead, lead + 1, TokenKind::Operator));
        }
        // Inline `code` spans
        let mut i = lead;
        let bytes = line.as_bytes();
        while i < bytes.len() {
            if bytes[i] == b'`' {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'`' {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
                byte_spans.push((start, i, TokenKind::String));
            } else {
                i += 1;
            }
        }
    }
    byte_spans_to_grapheme_spans(line, &byte_spans)
}

fn highlight_diff_line(line: &str) -> Vec<SyntaxSpan> {
    let kind = if line.starts_with("@@") {
        Some(TokenKind::Keyword)
    } else if line.starts_with("+++") || line.starts_with("---") || line.starts_with("diff ") {
        Some(TokenKind::Attribute)
    } else if line.starts_with('+') {
        Some(TokenKind::String)
    } else if line.starts_with('-') {
        Some(TokenKind::Constant)
    } else {
        None
    };
    match kind {
        Some(k) => {
            let g_len = line.graphemes(true).count();
            if g_len > 0 {
                vec![SyntaxSpan {
                    start: 0,
                    end: g_len,
                    kind: k,
                }]
            } else {
                Vec::new()
            }
        }
        None => Vec::new(),
    }
}

/// Converts sorted byte-offset spans into Unicode grapheme-index spans so the renderer can
/// look them up in O(1) alongside `InlineSpan` and search matches.
fn byte_spans_to_grapheme_spans(
    line: &str,
    byte_spans: &[(usize, usize, TokenKind)],
) -> Vec<SyntaxSpan> {
    if byte_spans.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::with_capacity(byte_spans.len());
    let mut g_idx = 0usize;
    let mut span_idx = 0usize;
    let mut cur_start: Option<(usize, TokenKind)> = None;

    for (byte_pos, g) in line.grapheme_indices(true) {
        let byte_end = byte_pos + g.len();

        while span_idx < byte_spans.len() && byte_spans[span_idx].1 <= byte_pos {
            if let Some((s, k)) = cur_start.take()
                && s < g_idx
            {
                out.push(SyntaxSpan {
                    start: s,
                    end: g_idx,
                    kind: k,
                });
            }
            span_idx += 1;
        }

        if let Some(&(bs, be, kind)) = byte_spans.get(span_idx) {
            if byte_pos < be && byte_end > bs {
                if cur_start.is_none() {
                    cur_start = Some((g_idx, kind));
                }
            } else if let Some((s, k)) = cur_start.take()
                && s < g_idx
            {
                out.push(SyntaxSpan {
                    start: s,
                    end: g_idx,
                    kind: k,
                });
            }
        }

        g_idx += 1;
    }

    if let Some((s, k)) = cur_start.take()
        && s < g_idx
    {
        out.push(SyntaxSpan {
            start: s,
            end: g_idx,
            kind: k,
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_languages_from_path_and_scratch_content() {
        assert_eq!(
            SyntaxLang::detect_from_path(Path::new("src/main.rs")),
            Some(SyntaxLang::Rust)
        );
        assert_eq!(
            SyntaxLang::detect_from_path(Path::new("Cargo.toml")),
            Some(SyntaxLang::Toml)
        );
        assert_eq!(
            SyntaxLang::detect_from_path(Path::new("init.lua")),
            Some(SyntaxLang::Lua)
        );

        let json_rope = Rope::from_str("{\n  \"host\": \"127.0.0.1\",\n  \"port\": 8080\n}");
        assert_eq!(SyntaxLang::detect_from_content(&json_rope), SyntaxLang::Json);

        let rust_rope = Rope::from_str("pub fn greet() {\n    println!(\"hi\");\n}");
        assert_eq!(SyntaxLang::detect_from_content(&rust_rope), SyntaxLang::Rust);

        let py_rope = Rope::from_str("#!/usr/bin/env python3\ndef main():\n    pass");
        assert_eq!(SyntaxLang::detect_from_content(&py_rope), SyntaxLang::Python);
    }

    #[test]
    fn highlights_rust_multiline_comments_strings_keywords_and_macros() {
        let rope = Rope::from_str(
            "pub fn add(x: u32) -> u32 {\n    /* block\n       comment */\n    println!(\"val={}\", x + 42)\n}",
        );
        let lines = highlight_rope(&rope, SyntaxLang::Rust);
        assert_eq!(lines.len(), 5);
        // Line 0: `pub`, `fn` are keywords; `add` is function; `u32` is type.
        assert!(lines[0].iter().any(|s| s.kind == TokenKind::Keyword && s.start == 0 && s.end == 3));
        assert!(lines[0].iter().any(|s| s.kind == TokenKind::Function));
        assert!(lines[0].iter().any(|s| s.kind == TokenKind::TypeName));
        // Lines 1 & 2: multi-line block comment spans both lines.
        assert!(lines[1].iter().any(|s| s.kind == TokenKind::Comment));
        assert!(lines[2].iter().any(|s| s.kind == TokenKind::Comment));
        // Line 3: `println!` attribute, `"val={}"` string, `42` number.
        assert!(lines[3].iter().any(|s| s.kind == TokenKind::Attribute));
        assert!(lines[3].iter().any(|s| s.kind == TokenKind::String));
        assert!(lines[3].iter().any(|s| s.kind == TokenKind::Number));
    }

    #[test]
    fn highlights_json_keys_strings_numbers_and_constants() {
        let spans = highlight_single_line("  \"enabled\": true, \"port\": 8080", SyntaxLang::Json);
        assert!(spans.iter().any(|s| s.kind == TokenKind::Function));
        assert!(spans.iter().any(|s| s.kind == TokenKind::Constant));
        assert!(spans.iter().any(|s| s.kind == TokenKind::Number));
    }
}
