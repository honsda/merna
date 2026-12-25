//! A small SQL-flavoured expression language for vector filters and rules.
//!
//! Supported: numbers, strings, booleans and `null`; identifiers; `+ - * / % ^`;
//! comparisons (`= == != <> < <= > >=`); `AND OR NOT` (also `&& || !`); `IN
//! (...)`, `NOT IN`, `BETWEEN a AND b`, `IS [NOT] NULL`; function calls
//! (`abs`, `min`, `max`, `clamp`, `sqrt`, `pow`, `log`, `exp`, `floor`, `ceil`,
//! `round`, `if`). Missing fields evaluate to `null`, so an old dataset without
//! a column does not fail a filter that guards it with `IS NOT NULL`.

use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
}

impl Value {
    pub fn truthy(&self) -> bool {
        match self {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Num(n) => *n != 0.0 && !n.is_nan(),
            Value::Str(s) => !s.is_empty(),
        }
    }

    pub fn num(&self) -> Option<f64> {
        match self {
            Value::Num(n) => Some(*n),
            Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
            Value::Str(s) => s.trim().parse().ok(),
            Value::Null => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    #[allow(dead_code)]
    fn type_name(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Num(_) => "number",
            Value::Str(_) => "string",
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Null => write!(f, "null"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Num(n) => {
                if n.fract() == 0.0 && n.abs() < 1e15 {
                    write!(f, "{}", *n as i64)
                } else {
                    write!(f, "{n}")
                }
            }
            Value::Str(s) => write!(f, "{s}"),
        }
    }
}

pub trait Env {
    fn get(&self, name: &str) -> Value;
}

/// A fixed set of variables (used by tests and by coarse per-feature filters).
#[derive(Debug, Default, Clone)]
pub struct MapEnv(pub std::collections::HashMap<String, Value>);

impl MapEnv {
    pub fn new() -> MapEnv {
        MapEnv::default()
    }
    pub fn set(&mut self, k: impl Into<String>, v: Value) {
        self.0.insert(k.into(), v);
    }
}

impl Env for MapEnv {
    fn get(&self, name: &str) -> Value {
        self.0.get(name).cloned().unwrap_or(Value::Null)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tok<'a> {
    Num(f64),
    Str(&'a str),
    Ident(&'a str),
    // punctuation / operators
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    LParen,
    RParen,
    Comma,
    And,
    Or,
    Not,
    In,
    Between,
    Is,
    Null,
    Eof,
}

struct Lexer<'a> {
    src: &'a str,
    pos: usize,
    toks: Vec<(Tok<'a>, usize)>,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Result<Lexer<'a>, String> {
        let mut l = Lexer {
            src,
            pos: 0,
            toks: Vec::new(),
        };
        l.run()?;
        Ok(l)
    }

    fn peek_char(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek_char()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn run(&mut self) -> Result<(), String> {
        while let Some(c) = self.peek_char() {
            let start = self.pos;
            if c.is_whitespace() {
                self.bump();
                continue;
            }
            let tok = match c {
                '(' => {
                    self.bump();
                    Tok::LParen
                }
                ')' => {
                    self.bump();
                    Tok::RParen
                }
                ',' => {
                    self.bump();
                    Tok::Comma
                }
                '+' => {
                    self.bump();
                    Tok::Plus
                }
                '-' => {
                    self.bump();
                    Tok::Minus
                }
                '*' => {
                    self.bump();
                    Tok::Star
                }
                '/' => {
                    self.bump();
                    Tok::Slash
                }
                '%' => {
                    self.bump();
                    Tok::Percent
                }
                '^' => {
                    self.bump();
                    Tok::Caret
                }
                '=' => {
                    self.bump();
                    if self.peek_char() == Some('=') {
                        self.bump();
                    }
                    Tok::Eq
                }
                '!' => {
                    self.bump();
                    if self.peek_char() == Some('=') {
                        self.bump();
                        Tok::Ne
                    } else {
                        Tok::Not
                    }
                }
                '<' => {
                    self.bump();
                    match self.peek_char() {
                        Some('=') => {
                            self.bump();
                            Tok::Le
                        }
                        Some('>') => {
                            self.bump();
                            Tok::Ne
                        }
                        _ => Tok::Lt,
                    }
                }
                '>' => {
                    self.bump();
                    if self.peek_char() == Some('=') {
                        self.bump();
                        Tok::Ge
                    } else {
                        Tok::Gt
                    }
                }
                '&' => {
                    self.bump();
                    if self.peek_char() == Some('&') {
                        self.bump();
                        Tok::And
                    } else {
                        return Err(format!("expr: unexpected '&' at {start}"));
                    }
                }
                '|' => {
                    self.bump();
                    if self.peek_char() == Some('|') {
                        self.bump();
                        Tok::Or
                    } else {
                        return Err(format!("expr: unexpected '|' at {start}"));
                    }
                }
                '\'' | '"' => {
                    let quote = c;
                    self.bump();
                    let s0 = self.pos;
                    while let Some(ch) = self.bump() {
                        if ch == quote {
                            break;
                        }
                    }
                    if self.src[..self.pos].chars().last() != Some(quote) {
                        return Err(format!("expr: unterminated string at {start}"));
                    }
                    Tok::Str(&self.src[s0..self.pos - 1])
                }
                c if c.is_ascii_digit()
                    || (c == '.'
                        && self.src[self.pos..].len() > 1
                        && self
                            .src
                            .as_bytes()
                            .get(self.pos + 1)
                            .is_some_and(|b| b.is_ascii_digit())) =>
                {
                    let s0 = self.pos;
                    self.bump();
                    while let Some(ch) = self.peek_char() {
                        if ch.is_ascii_digit() || ch == '.' {
                            self.bump();
                        } else if ch == 'e' || ch == 'E' {
                            self.bump();
                            if matches!(self.peek_char(), Some('+') | Some('-')) {
                                self.bump();
                            }
                        } else {
                            break;
                        }
                    }
                    let text = &self.src[s0..self.pos];
                    let v: f64 = text
                        .parse()
                        .map_err(|_| format!("expr: bad number {text:?} at {s0}"))?;
                    Tok::Num(v)
                }
                c if is_ident_start(c) => {
                    let s0 = self.pos;
                    self.bump();
                    while let Some(ch) = self.peek_char() {
                        if is_ident_continue(ch) {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    let word = &self.src[s0..self.pos];
                    match word.to_ascii_lowercase().as_str() {
                        "and" => Tok::And,
                        "or" => Tok::Or,
                        "not" => Tok::Not,
                        "in" => Tok::In,
                        "between" => Tok::Between,
                        "is" => Tok::Is,
                        "null" => Tok::Null,
                        "true" => Tok::Num(1.0),
                        "false" => Tok::Num(0.0),
                        _ => Tok::Ident(word),
                    }
                }
                other => return Err(format!("expr: unexpected character {other:?} at {start}")),
            };
            self.toks.push((tok, start));
        }
        self.toks.push((Tok::Eof, self.src.len()));
        Ok(())
    }
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_ident_continue(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '.' || c == ':'
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone)]
pub enum Expr {
    Lit(Value),
    Var(String),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    In(Box<Expr>, Vec<Expr>, bool),
    Between(Box<Expr>, Box<Expr>, Box<Expr>, bool),
    IsNull(Box<Expr>, bool),
    Call(String, Vec<Expr>),
}

impl Expr {
    pub fn parse(src: &str) -> Result<Expr, String> {
        let lex = Lexer::new(src)?;
        let mut p = Parser {
            toks: lex.toks,
            i: 0,
            src,
        };
        let e = p.parse_or()?;
        if p.peek() != Tok::Eof {
            return Err(format!("expr: trailing input at {}", p.span()));
        }
        Ok(e)
    }

    pub fn eval<E: Env + ?Sized>(&self, env: &E) -> Value {
        match self {
            Expr::Lit(v) => v.clone(),
            Expr::Var(name) => env.get(name),
            Expr::Unary(op, a) => match op {
                UnOp::Neg => match a.eval(env).num() {
                    Some(n) => Value::Num(-n),
                    None => Value::Null,
                },
                UnOp::Not => Value::Bool(!a.eval(env).truthy()),
            },
            Expr::Binary(op, a, b) => {
                // Short-circuit the boolean operators.
                match op {
                    BinOp::And => {
                        return Value::Bool(a.eval(env).truthy() && b.eval(env).truthy());
                    }
                    BinOp::Or => {
                        return Value::Bool(a.eval(env).truthy() || b.eval(env).truthy());
                    }
                    _ => {}
                }
                let av = a.eval(env);
                let bv = b.eval(env);
                eval_bin(*op, &av, &bv)
            }
            Expr::In(v, list, negated) => {
                let x = v.eval(env);
                let mut hit = false;
                for item in list {
                    if values_equal(&x, &item.eval(env)) {
                        hit = true;
                        break;
                    }
                }
                Value::Bool(if *negated { !hit } else { hit })
            }
            Expr::Between(v, lo, hi, negated) => {
                let x = v.eval(env);
                let l = lo.eval(env);
                let h = hi.eval(env);
                let within = match (x.num(), l.num(), h.num()) {
                    (Some(x), Some(l), Some(h)) => x >= l && x <= h,
                    _ => false,
                };
                Value::Bool(if *negated { !within } else { within })
            }
            Expr::IsNull(v, negated) => {
                let is_null = matches!(v.eval(env), Value::Null);
                Value::Bool(if *negated { !is_null } else { is_null })
            }
            Expr::Call(name, args) => eval_call(name, args, env),
        }
    }

    pub fn truthy<E: Env + ?Sized>(&self, env: &E) -> bool {
        self.eval(env).truthy()
    }

    /// Collect the identifiers referenced by the expression (for validating
    /// rules and for only loading the columns a filter needs).
    pub fn vars(&self, out: &mut Vec<String>) {
        match self {
            Expr::Var(v) => {
                if !out.iter().any(|x| x == v) {
                    out.push(v.clone());
                }
            }
            Expr::Unary(_, a) | Expr::IsNull(a, _) => a.vars(out),
            Expr::Binary(_, a, b) => {
                a.vars(out);
                b.vars(out);
            }
            Expr::In(a, list, _) => {
                a.vars(out);
                for e in list {
                    e.vars(out);
                }
            }
            Expr::Between(a, b, c, _) => {
                a.vars(out);
                b.vars(out);
                c.vars(out);
            }
            Expr::Call(_, args) => {
                for e in args {
                    e.vars(out);
                }
            }
            Expr::Lit(_) => {}
        }
    }
}

impl fmt::Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Expr::Lit(v) => write!(f, "{v:?}"),
            Expr::Var(v) => write!(f, "{v}"),
            Expr::Unary(UnOp::Neg, a) => write!(f, "-({a})"),
            Expr::Unary(UnOp::Not, a) => write!(f, "NOT ({a})"),
            Expr::Binary(op, a, b) => write!(f, "({a} {op:?} {b})"),
            Expr::In(a, list, neg) => {
                write!(f, "{a} {}IN (", if *neg { "NOT " } else { "" })?;
                for (i, e) in list.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{e}")?;
                }
                write!(f, ")")
            }
            Expr::Between(a, b, c, neg) => {
                write!(
                    f,
                    "{a} {}BETWEEN {b} AND {c}",
                    if *neg { "NOT " } else { "" }
                )
            }
            Expr::IsNull(a, neg) => write!(f, "{a} IS {}NULL", if *neg { "NOT " } else { "" }),
            Expr::Call(name, args) => {
                write!(f, "{name}(")?;
                for (i, e) in args.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{e}")?;
                }
                write!(f, ")")
            }
        }
    }
}

fn values_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Null, _) | (_, Value::Null) => false,
        (Value::Str(x), Value::Str(y)) => x == y,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        _ => match (a.num(), b.num()) {
            (Some(x), Some(y)) => x == y,
            _ => false,
        },
    }
}

fn eval_bin(op: BinOp, a: &Value, b: &Value) -> Value {
    use BinOp::*;
    match op {
        Add => match (a, b) {
            (Value::Str(x), Value::Str(y)) => Value::Str(format!("{x}{y}")),
            _ => num_or_null(a, b, |x, y| x + y),
        },
        Sub => num_or_null(a, b, |x, y| x - y),
        Mul => num_or_null(a, b, |x, y| x * y),
        Div => num_or_null(a, b, |x, y| x / y),
        Rem => num_or_null(a, b, |x, y| x % y),
        Pow => num_or_null(a, b, |x, y| x.powf(y)),
        Eq => Value::Bool(values_equal(a, b)),
        Ne => Value::Bool(!values_equal(a, b)),
        Lt | Le | Gt | Ge => {
            let ord = match (a, b) {
                (Value::Str(x), Value::Str(y)) => Some(x.cmp(y)),
                _ => match (a.num(), b.num()) {
                    (Some(x), Some(y)) => x.partial_cmp(&y),
                    _ => None,
                },
            };
            let r = match ord {
                Some(o) => match op {
                    Lt => o.is_lt(),
                    Le => o.is_le(),
                    Gt => o.is_gt(),
                    Ge => o.is_ge(),
                    _ => unreachable!(),
                },
                None => false,
            };
            Value::Bool(r)
        }
        And | Or => unreachable!("short-circuited"),
    }
}

fn num_or_null(a: &Value, b: &Value, f: impl Fn(f64, f64) -> f64) -> Value {
    match (a.num(), b.num()) {
        (Some(x), Some(y)) => {
            let v = f(x, y);
            if v.is_finite() {
                Value::Num(v)
            } else {
                Value::Null
            }
        }
        _ => Value::Null,
    }
}

fn eval_call<E: Env + ?Sized>(name: &str, args: &[Expr], env: &E) -> Value {
    let n = name.to_ascii_lowercase();
    let num = |i: usize| args.get(i).and_then(|e| e.eval(env).num());
    match n.as_str() {
        "abs" => num(0).map(|x| Value::Num(x.abs())).unwrap_or(Value::Null),
        "sqrt" => num(0)
            .map(|x| Value::Num(x.max(0.0).sqrt()))
            .unwrap_or(Value::Null),
        "floor" => num(0).map(|x| Value::Num(x.floor())).unwrap_or(Value::Null),
        "ceil" => num(0).map(|x| Value::Num(x.ceil())).unwrap_or(Value::Null),
        "round" => num(0).map(|x| Value::Num(x.round())).unwrap_or(Value::Null),
        "log" => num(0)
            .map(|x| Value::Num(x.max(1e-30).ln()))
            .unwrap_or(Value::Null),
        "exp" => num(0).map(|x| Value::Num(x.exp())).unwrap_or(Value::Null),
        "pow" => match (num(0), num(1)) {
            (Some(x), Some(y)) => Value::Num(x.powf(y)),
            _ => Value::Null,
        },
        "min" => {
            let mut best: Option<f64> = None;
            for a in args {
                if let Some(v) = a.eval(env).num() {
                    best = Some(best.map_or(v, |b| b.min(v)));
                }
            }
            best.map(Value::Num).unwrap_or(Value::Null)
        }
        "max" => {
            let mut best: Option<f64> = None;
            for a in args {
                if let Some(v) = a.eval(env).num() {
                    best = Some(best.map_or(v, |b| b.max(v)));
                }
            }
            best.map(Value::Num).unwrap_or(Value::Null)
        }
        "clamp" => match (num(0), num(1), num(2)) {
            (Some(x), Some(lo), Some(hi)) => Value::Num(x.clamp(lo.min(hi), hi.max(lo))),
            _ => Value::Null,
        },
        "if" => match args.first().map(|e| e.eval(env).truthy()) {
            Some(true) => args.get(1).map(|e| e.eval(env)).unwrap_or(Value::Null),
            Some(false) => args.get(2).map(|e| e.eval(env)).unwrap_or(Value::Null),
            None => Value::Null,
        },
        // `isnull(x)` and `coalesce(a, b, ...)` are handy in filters.
        "isnull" => args
            .first()
            .map(|e| Value::Bool(matches!(e.eval(env), Value::Null)))
            .unwrap_or(Value::Bool(true)),
        "coalesce" => args
            .iter()
            .map(|e| e.eval(env))
            .find(|v| !matches!(v, Value::Null))
            .unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

struct Parser<'a> {
    toks: Vec<(Tok<'a>, usize)>,
    i: usize,
    src: &'a str,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Tok<'a> {
        self.toks[self.i].0
    }

    fn span(&self) -> usize {
        self.toks[self.i].1
    }

    fn next(&mut self) -> Tok<'a> {
        let t = self.toks[self.i].0;
        if t != Tok::Eof {
            self.i += 1;
        }
        t
    }

    fn eat(&mut self, t: Tok<'a>) -> bool {
        if self.peek() == t {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, t: Tok<'a>, what: &str) -> Result<(), String> {
        if self.eat(t) {
            Ok(())
        } else {
            Err(format!(
                "expr: expected {what} at {} in {:?}",
                self.span(),
                self.src
            ))
        }
    }

    fn parse_or(&mut self) -> Result<Expr, String> {
        let mut e = self.parse_and()?;
        while self.eat(Tok::Or) {
            let r = self.parse_and()?;
            e = Expr::Binary(BinOp::Or, Box::new(e), Box::new(r));
        }
        Ok(e)
    }

    fn parse_and(&mut self) -> Result<Expr, String> {
        let mut e = self.parse_not()?;
        while self.eat(Tok::And) {
            let r = self.parse_not()?;
            e = Expr::Binary(BinOp::And, Box::new(e), Box::new(r));
        }
        Ok(e)
    }

    fn parse_not(&mut self) -> Result<Expr, String> {
        if self.eat(Tok::Not) {
            let e = self.parse_not()?;
            return Ok(Expr::Unary(UnOp::Not, Box::new(e)));
        }
        self.parse_cmp()
    }

    fn parse_cmp(&mut self) -> Result<Expr, String> {
        let mut e = self.parse_add()?;
        loop {
            let op = match self.peek() {
                Tok::Eq => Some(BinOp::Eq),
                Tok::Ne => Some(BinOp::Ne),
                Tok::Lt => Some(BinOp::Lt),
                Tok::Le => Some(BinOp::Le),
                Tok::Gt => Some(BinOp::Gt),
                Tok::Ge => Some(BinOp::Ge),
                _ => None,
            };
            if let Some(op) = op {
                self.next();
                let r = self.parse_add()?;
                e = Expr::Binary(op, Box::new(e), Box::new(r));
                continue;
            }
            if self.eat(Tok::Is) {
                let neg = self.eat(Tok::Not);
                self.expect(Tok::Null, "NULL")?;
                e = Expr::IsNull(Box::new(e), neg);
                continue;
            }
            let negated = if self.peek() == Tok::Not {
                // `NOT IN` / `NOT BETWEEN`: only special if the next token is one of them.
                let save = self.i;
                self.next();
                if matches!(self.peek(), Tok::In | Tok::Between) {
                    true
                } else {
                    self.i = save;
                    false
                }
            } else {
                false
            };
            if self.eat(Tok::In) {
                self.expect(Tok::LParen, "'(' after IN")?;
                let mut list = Vec::new();
                if self.peek() != Tok::RParen {
                    loop {
                        list.push(self.parse_add()?);
                        if !self.eat(Tok::Comma) {
                            break;
                        }
                    }
                }
                self.expect(Tok::RParen, "')' after IN list")?;
                e = Expr::In(Box::new(e), list, negated);
                continue;
            }
            if self.eat(Tok::Between) {
                let lo = self.parse_add()?;
                self.expect(Tok::And, "AND in BETWEEN")?;
                let hi = self.parse_add()?;
                e = Expr::Between(Box::new(e), Box::new(lo), Box::new(hi), negated);
                continue;
            }
            if negated {
                return Err(format!("expr: unexpected NOT at {}", self.span()));
            }
            break;
        }
        Ok(e)
    }

    fn parse_add(&mut self) -> Result<Expr, String> {
        let mut e = self.parse_mul()?;
        loop {
            let op = match self.peek() {
                Tok::Plus => BinOp::Add,
                Tok::Minus => BinOp::Sub,
                _ => break,
            };
            self.next();
            let r = self.parse_mul()?;
            e = Expr::Binary(op, Box::new(e), Box::new(r));
        }
        Ok(e)
    }

    fn parse_mul(&mut self) -> Result<Expr, String> {
        let mut e = self.parse_unary()?;
        loop {
            let op = match self.peek() {
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                Tok::Percent => BinOp::Rem,
                Tok::Caret => BinOp::Pow,
                _ => break,
            };
            self.next();
            let r = self.parse_unary()?;
            e = Expr::Binary(op, Box::new(e), Box::new(r));
        }
        Ok(e)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        if self.eat(Tok::Minus) {
            let e = self.parse_unary()?;
            return Ok(Expr::Unary(UnOp::Neg, Box::new(e)));
        }
        if self.eat(Tok::Plus) {
            return self.parse_unary();
        }
        if self.eat(Tok::Not) {
            let e = self.parse_unary()?;
            return Ok(Expr::Unary(UnOp::Not, Box::new(e)));
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        match self.next() {
            Tok::Num(n) => Ok(Expr::Lit(Value::Num(n))),
            Tok::Str(s) => Ok(Expr::Lit(Value::Str(s.to_string()))),
            Tok::Null => Ok(Expr::Lit(Value::Null)),
            Tok::Ident(name) => {
                if self.eat(Tok::LParen) {
                    let mut args = Vec::new();
                    if self.peek() != Tok::RParen {
                        loop {
                            args.push(self.parse_or()?);
                            if !self.eat(Tok::Comma) {
                                break;
                            }
                        }
                    }
                    self.expect(Tok::RParen, "')' after arguments")?;
                    Ok(Expr::Call(name.to_ascii_lowercase(), args))
                } else {
                    Ok(Expr::Var(name.to_string()))
                }
            }
            Tok::LParen => {
                let e = self.parse_or()?;
                self.expect(Tok::RParen, "')'")?;
                Ok(e)
            }
            other => Err(format!(
                "expr: unexpected {other:?} at {} in {:?}",
                self.span(),
                self.src
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> MapEnv {
        let mut e = MapEnv::new();
        e.set("FType", Value::Num(460.0));
        e.set("FCode", Value::Num(46006.0));
        e.set("StreamOrde", Value::Num(5.0));
        e.set("name", Value::Str("Colorado River".into()));
        e.set("missing", Value::Null);
        e
    }

    #[test]
    fn parses_filters() {
        let e = env();
        assert!(
            Expr::parse("StreamOrde >= 4 AND FCode NOT IN (46003, 46007)")
                .unwrap()
                .truthy(&e)
        );
        // The dry-wash FCode is excluded, not selected.
        let mut dry = e.clone();
        dry.set("FCode", Value::Num(46003.0));
        assert!(!Expr::parse("FCode NOT IN (46003, 46007)")
            .unwrap()
            .truthy(&dry));
        assert!(!Expr::parse("StreamOrde BETWEEN 6 AND 9")
            .unwrap()
            .truthy(&e));
        assert!(Expr::parse("FType = 460 AND missing IS NULL")
            .unwrap()
            .truthy(&e));
        assert!(Expr::parse("name = 'Colorado River'").unwrap().truthy(&e));
        assert!(!Expr::parse("NOT (FType = 460)").unwrap().truthy(&e));
        assert!(
            Expr::parse("FCode <> 1 AND (StreamOrde > 4 OR FType = 999)")
                .unwrap()
                .truthy(&e)
        );
        assert!(Expr::parse("coalesce(missing, 7) = 7").unwrap().truthy(&e));
        assert_eq!(
            Expr::parse("clamp(12, 0, 10) * 2").unwrap().eval(&e).num(),
            Some(20.0)
        );
    }

    #[test]
    fn missing_fields_are_null_not_errors() {
        let e = env();
        assert!(!Expr::parse("nope > 3").unwrap().truthy(&e));
        assert!(Expr::parse("nope IS NULL").unwrap().truthy(&e));
    }
}
