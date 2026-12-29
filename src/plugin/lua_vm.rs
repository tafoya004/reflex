use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

const DEFAULT_MAX_STEPS: usize = 200_000;

/// Runtime Lua value for Reflex's embedded sandboxed Lua 5.4-subset VM.
#[derive(Clone)]
pub enum LuaVal {
    Nil,
    Bool(bool),
    Number(f64),
    Str(String),
    Table(Rc<RefCell<LuaTable>>),
    Closure(Rc<LuaClosure>),
    Native(String),
}

impl fmt::Debug for LuaVal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Nil => write!(f, "nil"),
            Self::Bool(b) => write!(f, "{b}"),
            Self::Number(n) => write!(f, "{n}"),
            Self::Str(s) => write!(f, "{s:?}"),
            Self::Table(t) => write!(f, "table({} keys)", t.borrow().entries.len()),
            Self::Closure(_) => write!(f, "<function>"),
            Self::Native(name) => write!(f, "<native:{name}>"),
        }
    }
}

impl PartialEq for LuaVal {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Nil, Self::Nil) => true,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Number(a), Self::Number(b)) => a == b,
            (Self::Str(a), Self::Str(b)) => a == b,
            (Self::Table(a), Self::Table(b)) => Rc::ptr_eq(a, b),
            (Self::Closure(a), Self::Closure(b)) => Rc::ptr_eq(a, b),
            (Self::Native(a), Self::Native(b)) => a == b,
            _ => false,
        }
    }
}

impl LuaVal {
    pub fn is_truthy(&self) -> bool {
        !matches!(self, Self::Nil | Self::Bool(false))
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Nil => "nil",
            Self::Bool(_) => "boolean",
            Self::Number(_) => "number",
            Self::Str(_) => "string",
            Self::Table(_) => "table",
            Self::Closure(_) | Self::Native(_) => "function",
        }
    }

    pub fn to_lua_string(&self) -> String {
        match self {
            Self::Nil => "nil".to_string(),
            Self::Bool(b) => b.to_string(),
            Self::Number(n) => {
                if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 {
                    format!("{}", *n as i64)
                } else {
                    format!("{n}")
                }
            }
            Self::Str(s) => s.clone(),
            Self::Table(_) => "table".to_string(),
            Self::Closure(_) | Self::Native(_) => "function".to_string(),
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(n) => Some(*n),
            Self::Str(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        }
    }
}

/// Canonical Lua table key supporting strings, integers, floats, and booleans.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum TableKey {
    Int(i64),
    Str(String),
    Bool(bool),
}

impl TableKey {
    pub fn from_val(val: &LuaVal) -> Result<Self, String> {
        match val {
            LuaVal::Number(n) if n.fract() == 0.0 => Ok(Self::Int(*n as i64)),
            LuaVal::Number(n) => Ok(Self::Str(n.to_string())),
            LuaVal::Str(s) => Ok(Self::Str(s.clone())),
            LuaVal::Bool(b) => Ok(Self::Bool(*b)),
            LuaVal::Nil => Err("table index is nil".to_string()),
            other => Err(format!("unsupported table key type: {}", other.type_name())),
        }
    }

    pub fn to_val(&self) -> LuaVal {
        match self {
            Self::Int(i) => LuaVal::Number(*i as f64),
            Self::Str(s) => LuaVal::Str(s.clone()),
            Self::Bool(b) => LuaVal::Bool(*b),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct LuaTable {
    pub entries: BTreeMap<TableKey, LuaVal>,
}

impl LuaTable {
    pub fn new_rc() -> Rc<RefCell<Self>> {
        Rc::new(RefCell::new(Self::default()))
    }

    pub fn get(&self, key: &LuaVal) -> LuaVal {
        let Ok(k) = TableKey::from_val(key) else {
            return LuaVal::Nil;
        };
        self.entries.get(&k).cloned().unwrap_or(LuaVal::Nil)
    }

    pub fn get_str(&self, key: &str) -> LuaVal {
        self.entries
            .get(&TableKey::Str(key.to_string()))
            .cloned()
            .unwrap_or(LuaVal::Nil)
    }

    pub fn set(&mut self, key: LuaVal, val: LuaVal) -> Result<(), String> {
        let k = TableKey::from_val(&key)?;
        if matches!(val, LuaVal::Nil) {
            self.entries.remove(&k);
        } else {
            self.entries.insert(k, val);
        }
        Ok(())
    }

    pub fn set_str(&mut self, key: impl Into<String>, val: LuaVal) {
        let k = TableKey::Str(key.into());
        if matches!(val, LuaVal::Nil) {
            self.entries.remove(&k);
        } else {
            self.entries.insert(k, val);
        }
    }

    /// Lua `#t` sequence length (contiguous 1..=n integer keys).
    pub fn seq_len(&self) -> usize {
        let mut n = 0i64;
        while self.entries.contains_key(&TableKey::Int(n + 1)) {
            n += 1;
        }
        n as usize
    }
}

#[derive(Clone)]
pub struct LuaClosure {
    pub params: Vec<String>,
    pub body: Vec<Stmt>,
    pub captured: Rc<RefCell<Scope>>,
}

#[derive(Debug, Clone)]
pub struct Scope {
    vars: BTreeMap<String, LuaVal>,
    parent: Option<Rc<RefCell<Scope>>>,
}

impl Scope {
    fn root() -> Rc<RefCell<Self>> {
        Rc::new(RefCell::new(Self {
            vars: BTreeMap::new(),
            parent: None,
        }))
    }

    fn child(parent: Rc<RefCell<Scope>>) -> Rc<RefCell<Self>> {
        Rc::new(RefCell::new(Self {
            vars: BTreeMap::new(),
            parent: Some(parent),
        }))
    }

    fn define_local(&mut self, name: String, val: LuaVal) {
        self.vars.insert(name, val);
    }

    fn get(&self, name: &str) -> Option<LuaVal> {
        if let Some(v) = self.vars.get(name) {
            return Some(v.clone());
        }
        self.parent.as_ref().and_then(|p| p.borrow().get(name))
    }

    fn set_existing(&mut self, name: &str, val: LuaVal) -> bool {
        if self.vars.contains_key(name) {
            self.vars.insert(name.to_string(), val);
            return true;
        }
        if let Some(parent) = &self.parent {
            return parent.borrow_mut().set_existing(name, val);
        }
        false
    }
}

/// Callback trait allowing `PluginHost` to service `reflex.*` native Lua calls.
pub trait NativeDispatch {
    fn call_native(&mut self, name: &str, args: Vec<LuaVal>) -> Result<LuaVal, String>;
}

// =============================================================================
// Lexer
// =============================================================================

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Number(f64),
    Str(String),
    // Keywords
    And,
    Break,
    Do,
    Else,
    ElseIf,
    End,
    False,
    For,
    Function,
    If,
    In,
    Local,
    Nil,
    Not,
    Or,
    Repeat,
    Return,
    Then,
    True,
    Until,
    While,
    // Punctuation & operators
    Plus,
    Minus,
    Star,
    Slash,
    SlashSlash,
    Percent,
    Caret,
    Hash,
    EqEq,
    TildeEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    Eq,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Semi,
    Colon,
    Comma,
    Dot,
    DotDot,
    Eof,
}

fn tokenize(src: &str) -> Result<Vec<Tok>, String> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut out = Vec::new();

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Comments: `--[[ ... ]]` or `-- ...`
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            i += 2;
            if src[i..].starts_with("[[") {
                i += 2;
                if let Some(end) = src[i..].find("]]") {
                    i += end + 2;
                } else {
                    return Err("unterminated long comment `--[[`".to_string());
                }
            } else {
                while i < len && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            continue;
        }
        // Long string `[[ ... ]]`
        if b == b'[' && i + 1 < len && bytes[i + 1] == b'[' {
            i += 2;
            if i < len && bytes[i] == b'\n' {
                i += 1;
            }
            if let Some(end) = src[i..].find("]]") {
                out.push(Tok::Str(src[i..i + end].to_string()));
                i += end + 2;
                continue;
            } else {
                return Err("unterminated long string `[[`".to_string());
            }
        }
        // Quoted strings
        if b == b'"' || b == b'\'' {
            let quote = b;
            i += 1;
            let mut s = String::new();
            let mut closed = false;
            while i < len {
                let c = bytes[i];
                if c == b'\\' && i + 1 < len {
                    i += 1;
                    match bytes[i] {
                        b'n' => s.push('\n'),
                        b'r' => s.push('\r'),
                        b't' => s.push('\t'),
                        b'\\' => s.push('\\'),
                        b'"' => s.push('"'),
                        b'\'' => s.push('\''),
                        other => s.push(other as char),
                    }
                    i += 1;
                } else if c == quote {
                    i += 1;
                    closed = true;
                    break;
                } else {
                    let ch = src[i..].chars().next().unwrap();
                    s.push(ch);
                    i += ch.len_utf8();
                }
            }
            if !closed {
                return Err("unterminated string literal".to_string());
            }
            out.push(Tok::Str(s));
            continue;
        }
        // Numbers
        if b.is_ascii_digit() || (b == b'.' && i + 1 < len && bytes[i + 1].is_ascii_digit()) {
            let start = i;
            if b == b'0' && i + 1 < len && matches!(bytes[i + 1], b'x' | b'X') {
                i += 2;
                while i < len && bytes[i].is_ascii_hexdigit() {
                    i += 1;
                }
                let val = i64::from_str_radix(&src[start + 2..i], 16)
                    .map_err(|_| format!("invalid hex number: {}", &src[start..i]))?;
                out.push(Tok::Number(val as f64));
                continue;
            }
            while i < len && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i < len && bytes[i] == b'.' && (i + 1 >= len || bytes[i + 1] != b'.') {
                i += 1;
                while i < len && bytes[i].is_ascii_digit() {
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
            let num: f64 = src[start..i]
                .parse()
                .map_err(|_| format!("invalid number: {}", &src[start..i]))?;
            out.push(Tok::Number(num));
            continue;
        }
        // Identifiers & keywords
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let ident = &src[start..i];
            let tok = match ident {
                "and" => Tok::And,
                "break" => Tok::Break,
                "do" => Tok::Do,
                "else" => Tok::Else,
                "elseif" => Tok::ElseIf,
                "end" => Tok::End,
                "false" => Tok::False,
                "for" => Tok::For,
                "function" => Tok::Function,
                "if" => Tok::If,
                "in" => Tok::In,
                "local" => Tok::Local,
                "nil" => Tok::Nil,
                "not" => Tok::Not,
                "or" => Tok::Or,
                "repeat" => Tok::Repeat,
                "return" => Tok::Return,
                "then" => Tok::Then,
                "true" => Tok::True,
                "until" => Tok::Until,
                "while" => Tok::While,
                _ => Tok::Ident(ident.to_string()),
            };
            out.push(tok);
            continue;
        }

        // Two-char & one-char operators
        let next = bytes.get(i + 1).copied();
        match (b, next) {
            (b'=', Some(b'=')) => {
                out.push(Tok::EqEq);
                i += 2;
            }
            (b'~', Some(b'=')) => {
                out.push(Tok::TildeEq);
                i += 2;
            }
            (b'<', Some(b'=')) => {
                out.push(Tok::LtEq);
                i += 2;
            }
            (b'>', Some(b'=')) => {
                out.push(Tok::GtEq);
                i += 2;
            }
            (b'/', Some(b'/')) => {
                out.push(Tok::SlashSlash);
                i += 2;
            }
            (b'.', Some(b'.')) => {
                out.push(Tok::DotDot);
                i += 2;
            }
            (b'+', _) => {
                out.push(Tok::Plus);
                i += 1;
            }
            (b'-', _) => {
                out.push(Tok::Minus);
                i += 1;
            }
            (b'*', _) => {
                out.push(Tok::Star);
                i += 1;
            }
            (b'/', _) => {
                out.push(Tok::Slash);
                i += 1;
            }
            (b'%', _) => {
                out.push(Tok::Percent);
                i += 1;
            }
            (b'^', _) => {
                out.push(Tok::Caret);
                i += 1;
            }
            (b'#', _) => {
                out.push(Tok::Hash);
                i += 1;
            }
            (b'<', _) => {
                out.push(Tok::Lt);
                i += 1;
            }
            (b'>', _) => {
                out.push(Tok::Gt);
                i += 1;
            }
            (b'=', _) => {
                out.push(Tok::Eq);
                i += 1;
            }
            (b'(', _) => {
                out.push(Tok::LParen);
                i += 1;
            }
            (b')', _) => {
                out.push(Tok::RParen);
                i += 1;
            }
            (b'{', _) => {
                out.push(Tok::LBrace);
                i += 1;
            }
            (b'}', _) => {
                out.push(Tok::RBrace);
                i += 1;
            }
            (b'[', _) => {
                out.push(Tok::LBracket);
                i += 1;
            }
            (b']', _) => {
                out.push(Tok::RBracket);
                i += 1;
            }
            (b';', _) => {
                out.push(Tok::Semi);
                i += 1;
            }
            (b':', _) => {
                out.push(Tok::Colon);
                i += 1;
            }
            (b',', _) => {
                out.push(Tok::Comma);
                i += 1;
            }
            (b'.', _) => {
                out.push(Tok::Dot);
                i += 1;
            }
            _ => {
                return Err(format!("unexpected character '{}'", b as char));
            }
        }
    }

    out.push(Tok::Eof);
    Ok(out)
}

// =============================================================================
// AST
// =============================================================================

#[derive(Debug, Clone)]
pub enum Stmt {
    Local {
        names: Vec<String>,
        values: Vec<Expr>,
    },
    Assign {
        targets: Vec<LValue>,
        values: Vec<Expr>,
    },
    Expr(Expr),
    If {
        branches: Vec<(Expr, Vec<Stmt>)>,
        else_body: Vec<Stmt>,
    },
    While {
        cond: Expr,
        body: Vec<Stmt>,
    },
    Repeat {
        body: Vec<Stmt>,
        cond: Expr,
    },
    ForNum {
        var: String,
        start: Expr,
        end: Expr,
        step: Option<Expr>,
        body: Vec<Stmt>,
    },
    ForIn {
        vars: Vec<String>,
        iter: Expr,
        body: Vec<Stmt>,
    },
    Return(Vec<Expr>),
    Break,
}

#[derive(Debug, Clone)]
pub enum LValue {
    Var(String),
    Index(Expr, Expr),
}

#[derive(Debug, Clone)]
pub enum Expr {
    Nil,
    Bool(bool),
    Number(f64),
    Str(String),
    Var(String),
    Table(Vec<TableField>),
    Func {
        params: Vec<String>,
        body: Vec<Stmt>,
    },
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Index(Box<Expr>, Box<Expr>),
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    MethodCall {
        receiver: Box<Expr>,
        method: String,
        args: Vec<Expr>,
    },
}

#[derive(Debug, Clone)]
pub enum TableField {
    Named(String, Expr),
    Indexed(Expr, Expr),
    Positional(Expr),
}

#[derive(Debug, Clone, Copy)]
pub enum UnOp {
    Neg,
    Not,
    Len,
}

#[derive(Debug, Clone, Copy)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    FloorDiv,
    Mod,
    Pow,
    Concat,
    Eq,
    Neq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    And,
    Or,
}

// =============================================================================
// Recursive-Descent Parser
// =============================================================================

struct Parser {
    tokens: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn new(tokens: Vec<Tok>) -> Self {
        Self { tokens, pos: 0 }
    }

    fn peek(&self) -> &Tok {
        self.tokens.get(self.pos).unwrap_or(&Tok::Eof)
    }

    fn peek_at(&self, offset: usize) -> &Tok {
        self.tokens.get(self.pos + offset).unwrap_or(&Tok::Eof)
    }

    fn advance(&mut self) -> Tok {
        let tok = self.peek().clone();
        if self.pos < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn eat(&mut self, expected: &Tok) -> bool {
        if self.peek() == expected {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, expected: &Tok) -> Result<(), String> {
        if self.peek() == expected {
            self.advance();
            Ok(())
        } else {
            Err(format!("expected {expected:?}, got {:?}", self.peek()))
        }
    }

    fn expect_ident(&mut self) -> Result<String, String> {
        match self.advance() {
            Tok::Ident(s) => Ok(s),
            other => Err(format!("expected identifier, got {other:?}")),
        }
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, String> {
        let mut stmts = Vec::new();
        while !matches!(
            self.peek(),
            Tok::Eof | Tok::End | Tok::Else | Tok::ElseIf | Tok::Until
        ) {
            while self.eat(&Tok::Semi) {}
            if matches!(
                self.peek(),
                Tok::Eof | Tok::End | Tok::Else | Tok::ElseIf | Tok::Until
            ) {
                break;
            }
            stmts.push(self.parse_stmt()?);
            while self.eat(&Tok::Semi) {}
        }
        Ok(stmts)
    }

    fn parse_stmt(&mut self) -> Result<Stmt, String> {
        match self.peek().clone() {
            Tok::Local => {
                self.advance();
                if self.eat(&Tok::Function) {
                    let name = self.expect_ident()?;
                    let func = self.parse_func_body()?;
                    return Ok(Stmt::Local {
                        names: vec![name],
                        values: vec![func],
                    });
                }
                let mut names = vec![self.expect_ident()?];
                while self.eat(&Tok::Comma) {
                    names.push(self.expect_ident()?);
                }
                let values = if self.eat(&Tok::Eq) {
                    self.parse_expr_list()?
                } else {
                    Vec::new()
                };
                Ok(Stmt::Local { names, values })
            }
            Tok::Function => {
                self.advance();
                let mut target = LValue::Var(self.expect_ident()?);
                while self.eat(&Tok::Dot) {
                    let field = self.expect_ident()?;
                    let base = lvalue_to_expr(target);
                    target = LValue::Index(base, Expr::Str(field));
                }
                let mut is_method = false;
                if self.eat(&Tok::Colon) {
                    let method = self.expect_ident()?;
                    let base = lvalue_to_expr(target);
                    target = LValue::Index(base, Expr::Str(method));
                    is_method = true;
                }
                let mut func = self.parse_func_body()?;
                if is_method
                    && let Expr::Func { ref mut params, .. } = func
                {
                    params.insert(0, "self".to_string());
                }
                Ok(Stmt::Assign {
                    targets: vec![target],
                    values: vec![func],
                })
            }
            Tok::If => {
                self.advance();
                let cond = self.parse_expr()?;
                self.expect(&Tok::Then)?;
                let body = self.parse_block()?;
                let mut branches = vec![(cond, body)];
                while self.eat(&Tok::ElseIf) {
                    let c = self.parse_expr()?;
                    self.expect(&Tok::Then)?;
                    let b = self.parse_block()?;
                    branches.push((c, b));
                }
                let else_body = if self.eat(&Tok::Else) {
                    self.parse_block()?
                } else {
                    Vec::new()
                };
                self.expect(&Tok::End)?;
                Ok(Stmt::If {
                    branches,
                    else_body,
                })
            }
            Tok::While => {
                self.advance();
                let cond = self.parse_expr()?;
                self.expect(&Tok::Do)?;
                let body = self.parse_block()?;
                self.expect(&Tok::End)?;
                Ok(Stmt::While { cond, body })
            }
            Tok::Repeat => {
                self.advance();
                let body = self.parse_block()?;
                self.expect(&Tok::Until)?;
                let cond = self.parse_expr()?;
                Ok(Stmt::Repeat { body, cond })
            }
            Tok::For => {
                self.advance();
                let first = self.expect_ident()?;
                if self.eat(&Tok::Eq) {
                    let start = self.parse_expr()?;
                    self.expect(&Tok::Comma)?;
                    let end = self.parse_expr()?;
                    let step = if self.eat(&Tok::Comma) {
                        Some(self.parse_expr()?)
                    } else {
                        None
                    };
                    self.expect(&Tok::Do)?;
                    let body = self.parse_block()?;
                    self.expect(&Tok::End)?;
                    Ok(Stmt::ForNum {
                        var: first,
                        start,
                        end,
                        step,
                        body,
                    })
                } else {
                    let mut vars = vec![first];
                    while self.eat(&Tok::Comma) {
                        vars.push(self.expect_ident()?);
                    }
                    self.expect(&Tok::In)?;
                    let iter = self.parse_expr()?;
                    self.expect(&Tok::Do)?;
                    let body = self.parse_block()?;
                    self.expect(&Tok::End)?;
                    Ok(Stmt::ForIn { vars, iter, body })
                }
            }
            Tok::Return => {
                self.advance();
                if matches!(
                    self.peek(),
                    Tok::Eof | Tok::End | Tok::Else | Tok::ElseIf | Tok::Until | Tok::Semi
                ) {
                    Ok(Stmt::Return(Vec::new()))
                } else {
                    Ok(Stmt::Return(self.parse_expr_list()?))
                }
            }
            Tok::Break => {
                self.advance();
                Ok(Stmt::Break)
            }
            Tok::Do => {
                self.advance();
                let body = self.parse_block()?;
                self.expect(&Tok::End)?;
                Ok(Stmt::If {
                    branches: vec![(Expr::Bool(true), body)],
                    else_body: Vec::new(),
                })
            }
            _ => {
                let first_expr = self.parse_suffixed_expr()?;
                if matches!(self.peek(), Tok::Eq | Tok::Comma) {
                    let mut targets = vec![expr_to_lvalue(first_expr)?];
                    while self.eat(&Tok::Comma) {
                        let e = self.parse_suffixed_expr()?;
                        targets.push(expr_to_lvalue(e)?);
                    }
                    self.expect(&Tok::Eq)?;
                    let values = self.parse_expr_list()?;
                    Ok(Stmt::Assign { targets, values })
                } else {
                    Ok(Stmt::Expr(first_expr))
                }
            }
        }
    }

    fn parse_func_body(&mut self) -> Result<Expr, String> {
        self.expect(&Tok::LParen)?;
        let mut params = Vec::new();
        if !matches!(self.peek(), Tok::RParen) {
            loop {
                params.push(self.expect_ident()?);
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
        }
        self.expect(&Tok::RParen)?;
        let body = self.parse_block()?;
        self.expect(&Tok::End)?;
        Ok(Expr::Func { params, body })
    }

    fn parse_expr_list(&mut self) -> Result<Vec<Expr>, String> {
        let mut exprs = vec![self.parse_expr()?];
        while self.eat(&Tok::Comma) {
            exprs.push(self.parse_expr()?);
        }
        Ok(exprs)
    }

    fn parse_expr(&mut self) -> Result<Expr, String> {
        self.parse_or()
    }

    fn parse_or(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_and()?;
        while self.eat(&Tok::Or) {
            let right = self.parse_and()?;
            left = Expr::Binary(BinOp::Or, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_cmp()?;
        while self.eat(&Tok::And) {
            let right = self.parse_cmp()?;
            left = Expr::Binary(BinOp::And, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_cmp(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_concat()?;
        loop {
            let op = match self.peek() {
                Tok::EqEq => BinOp::Eq,
                Tok::TildeEq => BinOp::Neq,
                Tok::Lt => BinOp::Lt,
                Tok::LtEq => BinOp::LtEq,
                Tok::Gt => BinOp::Gt,
                Tok::GtEq => BinOp::GtEq,
                _ => break,
            };
            self.advance();
            let right = self.parse_concat()?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_concat(&mut self) -> Result<Expr, String> {
        let left = self.parse_add()?;
        if self.eat(&Tok::DotDot) {
            let right = self.parse_concat()?;
            Ok(Expr::Binary(BinOp::Concat, Box::new(left), Box::new(right)))
        } else {
            Ok(left)
        }
    }

    fn parse_add(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_mul()?;
        loop {
            let op = match self.peek() {
                Tok::Plus => BinOp::Add,
                Tok::Minus => BinOp::Sub,
                _ => break,
            };
            self.advance();
            let right = self.parse_mul()?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_mul(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_unary()?;
        loop {
            let op = match self.peek() {
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                Tok::SlashSlash => BinOp::FloorDiv,
                Tok::Percent => BinOp::Mod,
                _ => break,
            };
            self.advance();
            let right = self.parse_unary()?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        match self.peek() {
            Tok::Minus => {
                self.advance();
                Ok(Expr::Unary(UnOp::Neg, Box::new(self.parse_unary()?)))
            }
            Tok::Not => {
                self.advance();
                Ok(Expr::Unary(UnOp::Not, Box::new(self.parse_unary()?)))
            }
            Tok::Hash => {
                self.advance();
                Ok(Expr::Unary(UnOp::Len, Box::new(self.parse_unary()?)))
            }
            _ => self.parse_pow(),
        }
    }

    fn parse_pow(&mut self) -> Result<Expr, String> {
        let base = self.parse_suffixed_expr()?;
        if self.eat(&Tok::Caret) {
            let exp = self.parse_unary()?;
            Ok(Expr::Binary(BinOp::Pow, Box::new(base), Box::new(exp)))
        } else {
            Ok(base)
        }
    }

    fn parse_suffixed_expr(&mut self) -> Result<Expr, String> {
        let mut expr = self.parse_primary()?;
        loop {
            match self.peek().clone() {
                Tok::Dot => {
                    self.advance();
                    let field = self.expect_ident()?;
                    expr = Expr::Index(Box::new(expr), Box::new(Expr::Str(field)));
                }
                Tok::LBracket => {
                    self.advance();
                    let idx = self.parse_expr()?;
                    self.expect(&Tok::RBracket)?;
                    expr = Expr::Index(Box::new(expr), Box::new(idx));
                }
                Tok::Colon => {
                    self.advance();
                    let method = self.expect_ident()?;
                    let args = self.parse_call_args()?;
                    expr = Expr::MethodCall {
                        receiver: Box::new(expr),
                        method,
                        args,
                    };
                }
                Tok::LParen | Tok::LBrace | Tok::Str(_) => {
                    let args = self.parse_call_args()?;
                    expr = Expr::Call {
                        callee: Box::new(expr),
                        args,
                    };
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_call_args(&mut self) -> Result<Vec<Expr>, String> {
        match self.peek().clone() {
            Tok::LParen => {
                self.advance();
                let args = if matches!(self.peek(), Tok::RParen) {
                    Vec::new()
                } else {
                    self.parse_expr_list()?
                };
                self.expect(&Tok::RParen)?;
                Ok(args)
            }
            Tok::LBrace => Ok(vec![self.parse_table_ctor()?]),
            Tok::Str(s) => {
                self.advance();
                Ok(vec![Expr::Str(s)])
            }
            other => Err(format!("expected call arguments, got {other:?}")),
        }
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        match self.advance() {
            Tok::Nil => Ok(Expr::Nil),
            Tok::True => Ok(Expr::Bool(true)),
            Tok::False => Ok(Expr::Bool(false)),
            Tok::Number(n) => Ok(Expr::Number(n)),
            Tok::Str(s) => Ok(Expr::Str(s)),
            Tok::Ident(name) => Ok(Expr::Var(name)),
            Tok::LParen => {
                let e = self.parse_expr()?;
                self.expect(&Tok::RParen)?;
                Ok(e)
            }
            Tok::LBrace => {
                self.pos -= 1;
                self.parse_table_ctor()
            }
            Tok::Function => self.parse_func_body(),
            other => Err(format!("unexpected token in expression: {other:?}")),
        }
    }

    fn parse_table_ctor(&mut self) -> Result<Expr, String> {
        self.expect(&Tok::LBrace)?;
        let mut fields = Vec::new();
        while !matches!(self.peek(), Tok::RBrace | Tok::Eof) {
            if self.eat(&Tok::LBracket) {
                let key = self.parse_expr()?;
                self.expect(&Tok::RBracket)?;
                self.expect(&Tok::Eq)?;
                let val = self.parse_expr()?;
                fields.push(TableField::Indexed(key, val));
            } else if matches!(self.peek(), Tok::Ident(_)) && matches!(self.peek_at(1), Tok::Eq) {
                let name = self.expect_ident()?;
                self.expect(&Tok::Eq)?;
                let val = self.parse_expr()?;
                fields.push(TableField::Named(name, val));
            } else {
                fields.push(TableField::Positional(self.parse_expr()?));
            }
            if !self.eat(&Tok::Comma) && !self.eat(&Tok::Semi) {
                break;
            }
        }
        self.expect(&Tok::RBrace)?;
        Ok(Expr::Table(fields))
    }
}

fn lvalue_to_expr(lv: LValue) -> Expr {
    match lv {
        LValue::Var(s) => Expr::Var(s),
        LValue::Index(t, k) => Expr::Index(Box::new(t), Box::new(k)),
    }
}

fn expr_to_lvalue(expr: Expr) -> Result<LValue, String> {
    match expr {
        Expr::Var(s) => Ok(LValue::Var(s)),
        Expr::Index(t, k) => Ok(LValue::Index(*t, *k)),
        _ => Err("invalid assignment target".to_string()),
    }
}

// =============================================================================
// Virtual Machine / Evaluator
// =============================================================================

enum ControlFlow {
    None,
    Break,
    Return(LuaVal),
}

/// Embedded sandboxed Lua VM with step-budget protection.
pub struct LuaVm {
    globals: Rc<RefCell<Scope>>,
    max_steps: usize,
    steps: usize,
}

impl fmt::Debug for LuaVm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LuaVm")
            .field("max_steps", &self.max_steps)
            .finish()
    }
}

impl Default for LuaVm {
    fn default() -> Self {
        Self::new()
    }
}

impl LuaVm {
    pub fn new() -> Self {
        let globals = Scope::root();
        let vm = Self {
            globals,
            max_steps: DEFAULT_MAX_STEPS,
            steps: 0,
        };
        vm.install_stdlib();
        vm
    }

    pub fn set_global(&self, name: impl Into<String>, val: LuaVal) {
        self.globals.borrow_mut().define_local(name.into(), val);
    }

    fn install_stdlib(&self) {
        // Core globals
        for name in [
            "type", "tostring", "tonumber", "pairs", "ipairs", "pcall", "assert", "error", "print",
        ] {
            self.set_global(name, LuaVal::Native(format!("std.{name}")));
        }

        // `string` library
        let str_tbl = LuaTable::new_rc();
        {
            let mut t = str_tbl.borrow_mut();
            for m in [
                "len",
                "sub",
                "lower",
                "upper",
                "find",
                "gsub",
                "rep",
                "reverse",
                "trim",
                "startswith",
                "endswith",
                "split",
                "format",
            ] {
                t.set_str(m, LuaVal::Native(format!("string.{m}")));
            }
        }
        self.set_global("string", LuaVal::Table(str_tbl));

        // `table` library
        let tbl_lib = LuaTable::new_rc();
        {
            let mut t = tbl_lib.borrow_mut();
            for m in ["insert", "remove", "concat", "sort"] {
                t.set_str(m, LuaVal::Native(format!("table.{m}")));
            }
        }
        self.set_global("table", LuaVal::Table(tbl_lib));

        // `math` library
        let math_lib = LuaTable::new_rc();
        {
            let mut t = math_lib.borrow_mut();
            for m in ["abs", "floor", "ceil", "min", "max", "sqrt"] {
                t.set_str(m, LuaVal::Native(format!("math.{m}")));
            }
            t.set_str("pi", LuaVal::Number(std::f64::consts::PI));
            t.set_str("huge", LuaVal::Number(f64::INFINITY));
        }
        self.set_global("math", LuaVal::Table(math_lib));
    }

    /// Parses and executes a Lua chunk in the VM's global environment.
    pub fn exec(
        &mut self,
        source: &str,
        host: &mut dyn NativeDispatch,
    ) -> Result<LuaVal, String> {
        let tokens = tokenize(source)?;
        let mut parser = Parser::new(tokens);
        let stmts = parser.parse_block()?;
        if !matches!(parser.peek(), Tok::Eof) {
            return Err(format!("unexpected trailing token {:?}", parser.peek()));
        }
        self.steps = 0;
        let scope = Rc::clone(&self.globals);
        match self.eval_block(&stmts, &scope, host)? {
            ControlFlow::Return(v) => Ok(v),
            _ => Ok(LuaVal::Nil),
        }
    }

    /// Invokes a stored Lua closure or native function with arguments.
    pub fn call_value(
        &mut self,
        func: &LuaVal,
        args: Vec<LuaVal>,
        host: &mut dyn NativeDispatch,
    ) -> Result<LuaVal, String> {
        self.steps = 0;
        self.invoke(func, args, host)
    }

    fn tick(&mut self) -> Result<(), String> {
        self.steps += 1;
        if self.steps > self.max_steps {
            Err("Lua execution step limit exceeded (possible infinite loop)".to_string())
        } else {
            Ok(())
        }
    }

    fn eval_block(
        &mut self,
        stmts: &[Stmt],
        scope: &Rc<RefCell<Scope>>,
        host: &mut dyn NativeDispatch,
    ) -> Result<ControlFlow, String> {
        for stmt in stmts {
            self.tick()?;
            match self.eval_stmt(stmt, scope, host)? {
                ControlFlow::None => {}
                cf => return Ok(cf),
            }
        }
        Ok(ControlFlow::None)
    }

    fn eval_stmt(
        &mut self,
        stmt: &Stmt,
        scope: &Rc<RefCell<Scope>>,
        host: &mut dyn NativeDispatch,
    ) -> Result<ControlFlow, String> {
        match stmt {
            Stmt::Local { names, values } => {
                let mut evaled = Vec::with_capacity(values.len());
                for e in values {
                    evaled.push(self.eval_expr(e, scope, host)?);
                }
                for (idx, name) in names.iter().enumerate() {
                    let val = evaled.get(idx).cloned().unwrap_or(LuaVal::Nil);
                    scope.borrow_mut().define_local(name.clone(), val);
                }
                Ok(ControlFlow::None)
            }
            Stmt::Assign { targets, values } => {
                let mut evaled = Vec::with_capacity(values.len());
                for e in values {
                    evaled.push(self.eval_expr(e, scope, host)?);
                }
                for (idx, target) in targets.iter().enumerate() {
                    let val = evaled.get(idx).cloned().unwrap_or(LuaVal::Nil);
                    match target {
                        LValue::Var(name) => {
                            if !scope.borrow_mut().set_existing(name, val.clone()) {
                                self.globals.borrow_mut().define_local(name.clone(), val);
                            }
                        }
                        LValue::Index(tbl_expr, key_expr) => {
                            let tbl = self.eval_expr(tbl_expr, scope, host)?;
                            let key = self.eval_expr(key_expr, scope, host)?;
                            match tbl {
                                LuaVal::Table(t) => t.borrow_mut().set(key, val)?,
                                other => {
                                    return Err(format!(
                                        "attempt to index a {} value",
                                        other.type_name()
                                    ));
                                }
                            }
                        }
                    }
                }
                Ok(ControlFlow::None)
            }
            Stmt::Expr(expr) => {
                let _ = self.eval_expr(expr, scope, host)?;
                Ok(ControlFlow::None)
            }
            Stmt::If {
                branches,
                else_body,
            } => {
                for (cond, body) in branches {
                    if self.eval_expr(cond, scope, host)?.is_truthy() {
                        let inner = Scope::child(Rc::clone(scope));
                        return self.eval_block(body, &inner, host);
                    }
                }
                if !else_body.is_empty() {
                    let inner = Scope::child(Rc::clone(scope));
                    return self.eval_block(else_body, &inner, host);
                }
                Ok(ControlFlow::None)
            }
            Stmt::While { cond, body } => {
                while self.eval_expr(cond, scope, host)?.is_truthy() {
                    self.tick()?;
                    let inner = Scope::child(Rc::clone(scope));
                    match self.eval_block(body, &inner, host)? {
                        ControlFlow::None => {}
                        ControlFlow::Break => break,
                        ControlFlow::Return(v) => return Ok(ControlFlow::Return(v)),
                    }
                }
                Ok(ControlFlow::None)
            }
            Stmt::Repeat { body, cond } => {
                loop {
                    self.tick()?;
                    let inner = Scope::child(Rc::clone(scope));
                    match self.eval_block(body, &inner, host)? {
                        ControlFlow::None => {}
                        ControlFlow::Break => break,
                        ControlFlow::Return(v) => return Ok(ControlFlow::Return(v)),
                    }
                    if self.eval_expr(cond, &inner, host)?.is_truthy() {
                        break;
                    }
                }
                Ok(ControlFlow::None)
            }
            Stmt::ForNum {
                var,
                start,
                end,
                step,
                body,
            } => {
                let s = self
                    .eval_expr(start, scope, host)?
                    .as_number()
                    .ok_or("numeric for start must be a number")?;
                let e = self
                    .eval_expr(end, scope, host)?
                    .as_number()
                    .ok_or("numeric for limit must be a number")?;
                let st = match step {
                    Some(se) => self
                        .eval_expr(se, scope, host)?
                        .as_number()
                        .ok_or("numeric for step must be a number")?,
                    None => 1.0,
                };
                if st == 0.0 {
                    return Err("for step cannot be 0".to_string());
                }
                let mut cur = s;
                while (st > 0.0 && cur <= e) || (st < 0.0 && cur >= e) {
                    self.tick()?;
                    let inner = Scope::child(Rc::clone(scope));
                    inner
                        .borrow_mut()
                        .define_local(var.clone(), LuaVal::Number(cur));
                    match self.eval_block(body, &inner, host)? {
                        ControlFlow::None => {}
                        ControlFlow::Break => break,
                        ControlFlow::Return(v) => return Ok(ControlFlow::Return(v)),
                    }
                    cur += st;
                }
                Ok(ControlFlow::None)
            }
            Stmt::ForIn { vars, iter, body } => {
                // Supports `pairs(t)` and `ipairs(t)` directly!
                let items = self.eval_for_in_items(iter, scope, host)?;
                for (k, v) in items {
                    self.tick()?;
                    let inner = Scope::child(Rc::clone(scope));
                    if let Some(k_name) = vars.first() {
                        inner.borrow_mut().define_local(k_name.clone(), k);
                    }
                    if let Some(v_name) = vars.get(1) {
                        inner.borrow_mut().define_local(v_name.clone(), v);
                    }
                    match self.eval_block(body, &inner, host)? {
                        ControlFlow::None => {}
                        ControlFlow::Break => break,
                        ControlFlow::Return(ret) => return Ok(ControlFlow::Return(ret)),
                    }
                }
                Ok(ControlFlow::None)
            }
            Stmt::Return(exprs) => {
                let val = if let Some(first) = exprs.first() {
                    self.eval_expr(first, scope, host)?
                } else {
                    LuaVal::Nil
                };
                Ok(ControlFlow::Return(val))
            }
            Stmt::Break => Ok(ControlFlow::Break),
        }
    }

    fn eval_for_in_items(
        &mut self,
        iter: &Expr,
        scope: &Rc<RefCell<Scope>>,
        host: &mut dyn NativeDispatch,
    ) -> Result<Vec<(LuaVal, LuaVal)>, String> {
        if let Expr::Call { callee, args } = iter
            && let Expr::Var(fn_name) = callee.as_ref()
            && matches!(fn_name.as_str(), "pairs" | "ipairs")
            && let Some(arg) = args.first()
        {
            let tbl_val = self.eval_expr(arg, scope, host)?;
            let LuaVal::Table(tbl) = tbl_val else {
                return Err(format!("{fn_name}() expects a table"));
            };
            let borrowed = tbl.borrow();
            if fn_name == "ipairs" {
                let mut pairs = Vec::new();
                let mut idx = 1i64;
                while let Some(v) = borrowed.entries.get(&TableKey::Int(idx)) {
                    pairs.push((LuaVal::Number(idx as f64), v.clone()));
                    idx += 1;
                }
                return Ok(pairs);
            } else {
                return Ok(borrowed
                    .entries
                    .iter()
                    .map(|(k, v)| (k.to_val(), v.clone()))
                    .collect());
            }
        }
        Err("generic `for` supports `pairs(t)` and `ipairs(t)`".to_string())
    }

    fn eval_expr(
        &mut self,
        expr: &Expr,
        scope: &Rc<RefCell<Scope>>,
        host: &mut dyn NativeDispatch,
    ) -> Result<LuaVal, String> {
        self.tick()?;
        match expr {
            Expr::Nil => Ok(LuaVal::Nil),
            Expr::Bool(b) => Ok(LuaVal::Bool(*b)),
            Expr::Number(n) => Ok(LuaVal::Number(*n)),
            Expr::Str(s) => Ok(LuaVal::Str(s.clone())),
            Expr::Var(name) => Ok(scope.borrow().get(name).unwrap_or(LuaVal::Nil)),
            Expr::Table(fields) => {
                let tbl = LuaTable::new_rc();
                let mut next_idx = 1i64;
                for field in fields {
                    match field {
                        TableField::Named(k, v) => {
                            let val = self.eval_expr(v, scope, host)?;
                            tbl.borrow_mut().set_str(k.clone(), val);
                        }
                        TableField::Indexed(k, v) => {
                            let kv = self.eval_expr(k, scope, host)?;
                            let vv = self.eval_expr(v, scope, host)?;
                            tbl.borrow_mut().set(kv, vv)?;
                        }
                        TableField::Positional(v) => {
                            let val = self.eval_expr(v, scope, host)?;
                            tbl.borrow_mut().set(LuaVal::Number(next_idx as f64), val)?;
                            next_idx += 1;
                        }
                    }
                }
                Ok(LuaVal::Table(tbl))
            }
            Expr::Func { params, body } => Ok(LuaVal::Closure(Rc::new(LuaClosure {
                params: params.clone(),
                body: body.clone(),
                captured: Rc::clone(scope),
            }))),
            Expr::Unary(op, inner) => {
                let val = self.eval_expr(inner, scope, host)?;
                match op {
                    UnOp::Neg => {
                        let n = val.as_number().ok_or("attempt to negate non-number")?;
                        Ok(LuaVal::Number(-n))
                    }
                    UnOp::Not => Ok(LuaVal::Bool(!val.is_truthy())),
                    UnOp::Len => match val {
                        LuaVal::Str(s) => Ok(LuaVal::Number(s.len() as f64)),
                        LuaVal::Table(t) => Ok(LuaVal::Number(t.borrow().seq_len() as f64)),
                        other => Err(format!(
                            "attempt to get length of a {} value",
                            other.type_name()
                        )),
                    },
                }
            }
            Expr::Binary(BinOp::And, lhs, rhs) => {
                let lv = self.eval_expr(lhs, scope, host)?;
                if !lv.is_truthy() {
                    Ok(lv)
                } else {
                    self.eval_expr(rhs, scope, host)
                }
            }
            Expr::Binary(BinOp::Or, lhs, rhs) => {
                let lv = self.eval_expr(lhs, scope, host)?;
                if lv.is_truthy() {
                    Ok(lv)
                } else {
                    self.eval_expr(rhs, scope, host)
                }
            }
            Expr::Binary(op, lhs, rhs) => {
                let lv = self.eval_expr(lhs, scope, host)?;
                let rv = self.eval_expr(rhs, scope, host)?;
                eval_binary(*op, lv, rv)
            }
            Expr::Index(tbl_expr, key_expr) => {
                let tbl = self.eval_expr(tbl_expr, scope, host)?;
                let key = self.eval_expr(key_expr, scope, host)?;
                match tbl {
                    LuaVal::Table(t) => Ok(t.borrow().get(&key)),
                    LuaVal::Str(_) => {
                        if let Some(m) = key.as_str() {
                            Ok(LuaVal::Native(format!("string.{m}")))
                        } else {
                            Ok(LuaVal::Nil)
                        }
                    }
                    other => Err(format!("attempt to index a {} value", other.type_name())),
                }
            }
            Expr::Call { callee, args } => {
                let func = self.eval_expr(callee, scope, host)?;
                let mut evaled = Vec::with_capacity(args.len());
                for a in args {
                    evaled.push(self.eval_expr(a, scope, host)?);
                }
                self.invoke(&func, evaled, host)
            }
            Expr::MethodCall {
                receiver,
                method,
                args,
            } => {
                let recv = self.eval_expr(receiver, scope, host)?;
                let func = match &recv {
                    LuaVal::Table(t) => t.borrow().get_str(method),
                    LuaVal::Str(_) => LuaVal::Native(format!("string.{method}")),
                    other => {
                        return Err(format!(
                            "attempt to call method '{method}' on a {} value",
                            other.type_name()
                        ));
                    }
                };
                let mut evaled = Vec::with_capacity(args.len() + 1);
                evaled.push(recv);
                for a in args {
                    evaled.push(self.eval_expr(a, scope, host)?);
                }
                self.invoke(&func, evaled, host)
            }
        }
    }

    fn invoke(
        &mut self,
        func: &LuaVal,
        args: Vec<LuaVal>,
        host: &mut dyn NativeDispatch,
    ) -> Result<LuaVal, String> {
        self.tick()?;
        match func {
            LuaVal::Closure(closure) => {
                let call_scope = Scope::child(Rc::clone(&closure.captured));
                for (idx, param) in closure.params.iter().enumerate() {
                    let val = args.get(idx).cloned().unwrap_or(LuaVal::Nil);
                    call_scope.borrow_mut().define_local(param.clone(), val);
                }
                match self.eval_block(&closure.body, &call_scope, host)? {
                    ControlFlow::Return(v) => Ok(v),
                    _ => Ok(LuaVal::Nil),
                }
            }
            LuaVal::Native(name) => {
                if name == "std.pcall" {
                    let Some(target) = args.first() else {
                        return Err("pcall expects a function".to_string());
                    };
                    let res = self.invoke(target, args[1..].to_vec(), host);
                    return Ok(LuaVal::Bool(res.is_ok()));
                }
                if let Some(res) = call_stdlib_native(name, &args) {
                    res
                } else {
                    host.call_native(name, args)
                }
            }
            other => Err(format!("attempt to call a {} value", other.type_name())),
        }
    }
}

fn eval_binary(op: BinOp, lv: LuaVal, rv: LuaVal) -> Result<LuaVal, String> {
    match op {
        BinOp::Eq => Ok(LuaVal::Bool(lv == rv)),
        BinOp::Neq => Ok(LuaVal::Bool(lv != rv)),
        BinOp::Concat => Ok(LuaVal::Str(format!(
            "{}{}",
            lv.to_lua_string(),
            rv.to_lua_string()
        ))),
        BinOp::Lt | BinOp::LtEq | BinOp::Gt | BinOp::GtEq => match (&lv, &rv) {
            (LuaVal::Number(a), LuaVal::Number(b)) => Ok(LuaVal::Bool(match op {
                BinOp::Lt => a < b,
                BinOp::LtEq => a <= b,
                BinOp::Gt => a > b,
                BinOp::GtEq => a >= b,
                _ => unreachable!(),
            })),
            (LuaVal::Str(a), LuaVal::Str(b)) => Ok(LuaVal::Bool(match op {
                BinOp::Lt => a < b,
                BinOp::LtEq => a <= b,
                BinOp::Gt => a > b,
                BinOp::GtEq => a >= b,
                _ => unreachable!(),
            })),
            _ => Err(format!(
                "attempt to compare {} with {}",
                lv.type_name(),
                rv.type_name()
            )),
        },
        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::FloorDiv | BinOp::Mod | BinOp::Pow => {
            let a = lv
                .as_number()
                .ok_or_else(|| format!("arithmetic on non-number ({})", lv.type_name()))?;
            let b = rv
                .as_number()
                .ok_or_else(|| format!("arithmetic on non-number ({})", rv.type_name()))?;
            let res = match op {
                BinOp::Add => a + b,
                BinOp::Sub => a - b,
                BinOp::Mul => a * b,
                BinOp::Div => a / b,
                BinOp::FloorDiv => (a / b).floor(),
                BinOp::Mod => a.rem_euclid(b),
                BinOp::Pow => a.powf(b),
                _ => unreachable!(),
            };
            Ok(LuaVal::Number(res))
        }
        BinOp::And | BinOp::Or => unreachable!(),
    }
}

fn call_stdlib_native(name: &str, args: &[LuaVal]) -> Option<Result<LuaVal, String>> {
    match name {
        "std.type" => Some(Ok(LuaVal::Str(
            args.first().map(LuaVal::type_name).unwrap_or("nil").to_string(),
        ))),
        "std.tostring" => Some(Ok(LuaVal::Str(
            args.first()
                .map(LuaVal::to_lua_string)
                .unwrap_or_else(|| "nil".to_string()),
        ))),
        "std.tonumber" => Some(Ok(args
            .first()
            .and_then(LuaVal::as_number)
            .map(LuaVal::Number)
            .unwrap_or(LuaVal::Nil))),
        "std.assert" => {
            let ok = args.first().is_some_and(LuaVal::is_truthy);
            if ok {
                Some(Ok(args.first().cloned().unwrap_or(LuaVal::Bool(true))))
            } else {
                let msg = args
                    .get(1)
                    .map(LuaVal::to_lua_string)
                    .unwrap_or_else(|| "assertion failed!".to_string());
                Some(Err(msg))
            }
        }
        "std.error" => {
            let msg = args
                .first()
                .map(LuaVal::to_lua_string)
                .unwrap_or_else(|| "error".to_string());
            Some(Err(msg))
        }
        // `std.print` falls through to host so it surfaces as a toast notification!
        "string.len" => {
            let s = args.first().map(LuaVal::to_lua_string).unwrap_or_default();
            Some(Ok(LuaVal::Number(s.len() as f64)))
        }
        "string.lower" => {
            let s = args.first().map(LuaVal::to_lua_string).unwrap_or_default();
            Some(Ok(LuaVal::Str(s.to_lowercase())))
        }
        "string.upper" => {
            let s = args.first().map(LuaVal::to_lua_string).unwrap_or_default();
            Some(Ok(LuaVal::Str(s.to_uppercase())))
        }
        "string.reverse" => {
            let s = args.first().map(LuaVal::to_lua_string).unwrap_or_default();
            Some(Ok(LuaVal::Str(s.chars().rev().collect())))
        }
        "string.trim" => {
            let s = args.first().map(LuaVal::to_lua_string).unwrap_or_default();
            Some(Ok(LuaVal::Str(s.trim().to_string())))
        }
        "string.rep" => {
            let s = args.first().map(LuaVal::to_lua_string).unwrap_or_default();
            let n = args
                .get(1)
                .and_then(LuaVal::as_number)
                .unwrap_or(0.0)
                .clamp(0.0, 10_000.0) as usize;
            Some(Ok(LuaVal::Str(s.repeat(n))))
        }
        "string.sub" => {
            let s = args.first().map(LuaVal::to_lua_string).unwrap_or_default();
            let chars: Vec<char> = s.chars().collect();
            let len = chars.len() as i64;
            let raw_i = args.get(1).and_then(LuaVal::as_number).unwrap_or(1.0) as i64;
            let raw_j = args.get(2).and_then(LuaVal::as_number).map(|v| v as i64).unwrap_or(len);
            let i = if raw_i < 0 { len + 1 + raw_i } else { raw_i }.clamp(1, len + 1);
            let j = if raw_j < 0 { len + 1 + raw_j } else { raw_j }.clamp(0, len);
            if i > j {
                Some(Ok(LuaVal::Str(String::new())))
            } else {
                let slice: String = chars[(i - 1) as usize..j as usize].iter().collect();
                Some(Ok(LuaVal::Str(slice)))
            }
        }
        "string.find" => {
            let hay = args.first().map(LuaVal::to_lua_string).unwrap_or_default();
            let needle = args.get(1).map(LuaVal::to_lua_string).unwrap_or_default();
            Some(Ok(match hay.find(&needle) {
                Some(idx) => LuaVal::Number((idx + 1) as f64),
                None => LuaVal::Nil,
            }))
        }
        "string.gsub" => {
            let hay = args.first().map(LuaVal::to_lua_string).unwrap_or_default();
            let pat = args.get(1).map(LuaVal::to_lua_string).unwrap_or_default();
            let rep = args.get(2).map(LuaVal::to_lua_string).unwrap_or_default();
            Some(Ok(LuaVal::Str(hay.replace(&pat, &rep))))
        }
        "string.startswith" => {
            let hay = args.first().map(LuaVal::to_lua_string).unwrap_or_default();
            let pre = args.get(1).map(LuaVal::to_lua_string).unwrap_or_default();
            Some(Ok(LuaVal::Bool(hay.starts_with(&pre))))
        }
        "string.endswith" => {
            let hay = args.first().map(LuaVal::to_lua_string).unwrap_or_default();
            let suf = args.get(1).map(LuaVal::to_lua_string).unwrap_or_default();
            Some(Ok(LuaVal::Bool(hay.ends_with(&suf))))
        }
        "string.split" => {
            let hay = args.first().map(LuaVal::to_lua_string).unwrap_or_default();
            let sep = args
                .get(1)
                .map(LuaVal::to_lua_string)
                .unwrap_or_else(|| "\n".to_string());
            let tbl = LuaTable::new_rc();
            for (idx, part) in hay.split(&sep).enumerate() {
                let _ = tbl
                    .borrow_mut()
                    .set(LuaVal::Number((idx + 1) as f64), LuaVal::Str(part.to_string()));
            }
            Some(Ok(LuaVal::Table(tbl)))
        }
        "string.format" => {
            let fmt_str = args.first().map(LuaVal::to_lua_string).unwrap_or_default();
            Some(Ok(LuaVal::Str(simple_lua_format(&fmt_str, &args[1..]))))
        }
        "table.insert" => {
            let Some(LuaVal::Table(t)) = args.first() else {
                return Some(Err("table.insert expects a table".to_string()));
            };
            let val = args.get(1).cloned().unwrap_or(LuaVal::Nil);
            let next = t.borrow().seq_len() + 1;
            let _ = t.borrow_mut().set(LuaVal::Number(next as f64), val);
            Some(Ok(LuaVal::Nil))
        }
        "table.remove" => {
            let Some(LuaVal::Table(t)) = args.first() else {
                return Some(Err("table.remove expects a table".to_string()));
            };
            let len = t.borrow().seq_len();
            if len == 0 {
                return Some(Ok(LuaVal::Nil));
            }
            let removed = t
                .borrow_mut()
                .entries
                .remove(&TableKey::Int(len as i64))
                .unwrap_or(LuaVal::Nil);
            Some(Ok(removed))
        }
        "table.concat" => {
            let Some(LuaVal::Table(t)) = args.first() else {
                return Some(Err("table.concat expects a table".to_string()));
            };
            let sep = args.get(1).map(LuaVal::to_lua_string).unwrap_or_default();
            let b = t.borrow();
            let len = b.seq_len();
            let mut parts = Vec::with_capacity(len);
            for i in 1..=len {
                if let Some(v) = b.entries.get(&TableKey::Int(i as i64)) {
                    parts.push(v.to_lua_string());
                }
            }
            Some(Ok(LuaVal::Str(parts.join(&sep))))
        }
        "table.sort" => {
            let Some(LuaVal::Table(t)) = args.first() else {
                return Some(Err("table.sort expects a table".to_string()));
            };
            let len = t.borrow().seq_len();
            let mut vals: Vec<LuaVal> = (1..=len)
                .filter_map(|i| t.borrow().entries.get(&TableKey::Int(i as i64)).cloned())
                .collect();
            vals.sort_by_key(|a| a.to_lua_string());
            let mut bm = t.borrow_mut();
            for (idx, v) in vals.into_iter().enumerate() {
                let _ = bm.set(LuaVal::Number((idx + 1) as f64), v);
            }
            Some(Ok(LuaVal::Nil))
        }
        "math.abs" => Some(Ok(LuaVal::Number(
            args.first().and_then(LuaVal::as_number).unwrap_or(0.0).abs(),
        ))),
        "math.floor" => Some(Ok(LuaVal::Number(
            args.first().and_then(LuaVal::as_number).unwrap_or(0.0).floor(),
        ))),
        "math.ceil" => Some(Ok(LuaVal::Number(
            args.first().and_then(LuaVal::as_number).unwrap_or(0.0).ceil(),
        ))),
        "math.sqrt" => Some(Ok(LuaVal::Number(
            args.first().and_then(LuaVal::as_number).unwrap_or(0.0).sqrt(),
        ))),
        "math.min" => {
            let m = args
                .iter()
                .filter_map(LuaVal::as_number)
                .fold(f64::INFINITY, f64::min);
            Some(Ok(LuaVal::Number(m)))
        }
        "math.max" => {
            let m = args
                .iter()
                .filter_map(LuaVal::as_number)
                .fold(f64::NEG_INFINITY, f64::max);
            Some(Ok(LuaVal::Number(m)))
        }
        _ => None,
    }
}

fn simple_lua_format(fmt: &str, args: &[LuaVal]) -> String {
    let mut out = String::new();
    let mut chars = fmt.chars().peekable();
    let mut arg_idx = 0usize;
    while let Some(c) = chars.next() {
        if c == '%'
            && let Some(&next) = chars.peek()
        {
            chars.next();
            match next {
                '%' => out.push('%'),
                's' | 'q' => {
                    let s = args
                        .get(arg_idx)
                        .map(LuaVal::to_lua_string)
                        .unwrap_or_default();
                    arg_idx += 1;
                    if next == 'q' {
                        out.push('"');
                        out.push_str(&s);
                        out.push('"');
                    } else {
                        out.push_str(&s);
                    }
                }
                'd' | 'i' => {
                    let n = args
                        .get(arg_idx)
                        .and_then(LuaVal::as_number)
                        .unwrap_or(0.0) as i64;
                    arg_idx += 1;
                    out.push_str(&n.to_string());
                }
                'f' => {
                    let n = args
                        .get(arg_idx)
                        .and_then(LuaVal::as_number)
                        .unwrap_or(0.0);
                    arg_idx += 1;
                    out.push_str(&format!("{n:.2}"));
                }
                other => {
                    out.push('%');
                    out.push(other);
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoopHost;
    impl NativeDispatch for NoopHost {
        fn call_native(&mut self, name: &str, _args: Vec<LuaVal>) -> Result<LuaVal, String> {
            Err(format!("unknown native {name}"))
        }
    }

    #[test]
    fn executes_closures_tables_loops_and_stdlib() {
        let mut vm = LuaVm::new();
        let mut host = NoopHost;
        let val = vm
            .exec(
                r#"
                local function make_adder(base)
                    return function(x) return base + x end
                end
                local add10 = make_adder(10)
                local items = { 1, 2, 3 }
                local sum = 0
                for _, v in ipairs(items) do
                    sum = sum + add10(v)
                end
                return string.format("sum=%d", sum)
                "#,
                &mut host,
            )
            .expect("lua exec");
        assert_eq!(val, LuaVal::Str("sum=36".to_string()));
    }

    #[test]
    fn enforces_step_limit_on_infinite_loops() {
        let mut vm = LuaVm::new();
        let mut host = NoopHost;
        let err = vm
            .exec("while true do end", &mut host)
            .expect_err("should abort infinite loop");
        assert!(err.contains("step limit"));
    }
}
