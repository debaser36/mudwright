//! The condition language's syntax: tokens, the grammar, and the nesting limit (ENG-DATA,
//! Condition language). Offsets are bytes in the condition's text.
//!
//! ```text
//! effect     = call | name "=" expr
//! expr       = and { "or" and }
//! and        = not { "and" not }
//! not        = "not" not | compare
//! compare    = sum [ ( "==" | "!=" | "<" | "<=" | ">" | ">=" ) sum ]
//! sum        = unary { ( "+" | "-" ) unary }
//! unary      = "-" unary | atom
//! atom       = literal | name | call | quantifier | "(" expr ")"
//! ```

use std::fmt;

/// How deep an expression may nest, counting parentheses, `not`, and unary minus.
pub const MAX_DEPTH: usize = 32;
/// The most tokens one expression holds, which bounds the depth of its tree for every pass
/// that recurses over it.
pub const MAX_TOKENS: usize = 1024;

/// A syntax error at a byte offset in the condition's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxError {
    /// The byte offset in the text.
    pub at: usize,
    /// What is wrong.
    pub message: String,
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

/// A comparison operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum CompareOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// A quantifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Quantifier {
    Any,
    All,
    Count,
}

/// An expression node and where it starts.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    /// The expression.
    pub expr: Expr,
    /// Its byte offset in the text.
    pub at: usize,
}

/// An expression of the condition language.
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Bool(bool),
    Int(i64),
    Float(f64),
    /// A quoted logical path, where a parameter expects an asset.
    Asset(String),
    /// A name: dotted parts and an optional `#` sub-entry.
    Name {
        parts: Vec<String>,
        sub: Option<String>,
    },
    /// A call of a registered query function.
    Call {
        name: String,
        args: Vec<Node>,
    },
    Not(Box<Node>),
    Neg(Box<Node>),
    And(Box<Node>, Box<Node>),
    Or(Box<Node>, Box<Node>),
    Add(Box<Node>, Box<Node>),
    Sub(Box<Node>, Box<Node>),
    Compare(CompareOp, Box<Node>, Box<Node>),
    /// `any`, `all`, or `count` over the collection a call returns.
    Quant {
        quantifier: Quantifier,
        bound: String,
        collection: Box<Node>,
        body: Box<Node>,
    },
}

/// An effect: a call of an effect type, or an assignment to a variable.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// A call; its node is an [`Expr::Call`].
    Call(Node),
    /// `name = expr`.
    Assign {
        /// The variable's name parts.
        name: Vec<String>,
        /// Where the name starts.
        at: usize,
        /// The value.
        value: Node,
    },
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Int(i64),
    Float(f64),
    Str(String),
    Sym(&'static str),
    End,
}

fn lex_bounded(text: &str) -> Result<Vec<(Tok, usize)>, SyntaxError> {
    let toks = lex(text)?;
    // The last token is the end marker.
    if toks.len() > MAX_TOKENS + 1 {
        return Err(SyntaxError {
            at: toks[MAX_TOKENS].1,
            message: format!("the expression is longer than {MAX_TOKENS} tokens"),
        });
    }
    Ok(toks)
}

fn lex(text: &str) -> Result<Vec<(Tok, usize)>, SyntaxError> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        if c.is_ascii_alphabetic() || c == b'_' {
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            out.push((Tok::Ident(text[start..i].to_owned()), start));
        } else if c.is_ascii_digit() {
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                let v: f64 = text[start..i].parse().map_err(|_| SyntaxError {
                    at: start,
                    message: "invalid float".to_owned(),
                })?;
                out.push((Tok::Float(v), start));
            } else {
                let v: i64 = text[start..i].parse().map_err(|_| SyntaxError {
                    at: start,
                    message: format!(
                        "the integer `{}` is outside the 64-bit signed range",
                        &text[start..i]
                    ),
                })?;
                out.push((Tok::Int(v), start));
            }
        } else if c == b'"' {
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            if i >= bytes.len() {
                return Err(SyntaxError {
                    at: start,
                    message: "an asset path's quote isn't closed".to_owned(),
                });
            }
            out.push((Tok::Str(text[start + 1..i].to_owned()), start));
            i += 1;
        } else {
            let two = text.get(i..i + 2).unwrap_or("");
            let sym = match two {
                "==" | "!=" | "<=" | ">=" => Some(two),
                _ => None,
            };
            let sym: &'static str = match sym.unwrap_or(text.get(i..i + 1).unwrap_or("")) {
                "==" => "==",
                "!=" => "!=",
                "<=" => "<=",
                ">=" => ">=",
                "<" => "<",
                ">" => ">",
                "+" => "+",
                "-" => "-",
                "(" => "(",
                ")" => ")",
                "," => ",",
                "." => ".",
                "#" => "#",
                ":" => ":",
                "=" => "=",
                "*" | "/" | "%" => {
                    return Err(SyntaxError {
                        at: start,
                        message: format!(
                            "`{}`: the condition language has no multiplication, division, or modulo",
                            &text[i..i + 1]
                        ),
                    });
                }
                _ => {
                    let ch = text[i..].chars().next().unwrap_or('?');
                    return Err(SyntaxError {
                        at: start,
                        message: format!("unexpected `{ch}`"),
                    });
                }
            };
            i += sym.len();
            out.push((Tok::Sym(sym), start));
        }
    }
    out.push((Tok::End, text.len()));
    Ok(out)
}

struct Parser {
    toks: Vec<(Tok, usize)>,
    pos: usize,
    depth: usize,
}

const KEYWORDS: [&str; 9] = [
    "and", "or", "not", "any", "all", "count", "in", "true", "false",
];

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos.min(self.toks.len() - 1)].0
    }
    fn at(&self) -> usize {
        self.toks[self.pos.min(self.toks.len() - 1)].1
    }
    fn next(&mut self) -> (Tok, usize) {
        let t = self.toks[self.pos.min(self.toks.len() - 1)].clone();
        self.pos += 1;
        t
    }
    fn is_kw(&self, kw: &str) -> bool {
        matches!(self.peek(), Tok::Ident(s) if s == kw)
    }
    fn is_sym(&self, sym: &str) -> bool {
        matches!(self.peek(), Tok::Sym(s) if *s == sym)
    }
    fn err<T>(&self, message: impl Into<String>) -> Result<T, SyntaxError> {
        Err(SyntaxError {
            at: self.at(),
            message: message.into(),
        })
    }
    fn expect(&mut self, sym: &str) -> Result<(), SyntaxError> {
        if self.is_sym(sym) {
            self.pos += 1;
            Ok(())
        } else {
            self.err(format!("expected `{sym}`"))
        }
    }
    fn deeper(&mut self, at: usize) -> Result<(), SyntaxError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(SyntaxError {
                at,
                message: format!("the expression nests deeper than {MAX_DEPTH} levels"),
            });
        }
        Ok(())
    }

    fn expr(&mut self) -> Result<Node, SyntaxError> {
        let mut left = self.and()?;
        while self.is_kw("or") {
            let at = self.at();
            self.pos += 1;
            let right = self.and()?;
            left = Node {
                expr: Expr::Or(Box::new(left), Box::new(right)),
                at,
            };
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<Node, SyntaxError> {
        let mut left = self.not()?;
        while self.is_kw("and") {
            let at = self.at();
            self.pos += 1;
            let right = self.not()?;
            left = Node {
                expr: Expr::And(Box::new(left), Box::new(right)),
                at,
            };
        }
        Ok(left)
    }

    fn not(&mut self) -> Result<Node, SyntaxError> {
        if self.is_kw("not") {
            let at = self.at();
            self.pos += 1;
            self.deeper(at)?;
            let inner = self.not()?;
            self.depth -= 1;
            return Ok(Node {
                expr: Expr::Not(Box::new(inner)),
                at,
            });
        }
        self.compare()
    }

    fn compare_op(&self) -> Option<CompareOp> {
        match self.peek() {
            Tok::Sym("==") => Some(CompareOp::Eq),
            Tok::Sym("!=") => Some(CompareOp::Ne),
            Tok::Sym("<") => Some(CompareOp::Lt),
            Tok::Sym("<=") => Some(CompareOp::Le),
            Tok::Sym(">") => Some(CompareOp::Gt),
            Tok::Sym(">=") => Some(CompareOp::Ge),
            _ => None,
        }
    }

    fn compare(&mut self) -> Result<Node, SyntaxError> {
        let left = self.sum()?;
        let Some(op) = self.compare_op() else {
            return Ok(left);
        };
        let at = self.at();
        self.pos += 1;
        let right = self.sum()?;
        if self.compare_op().is_some() {
            return self.err("comparisons don't chain: write `a < b and b < c`");
        }
        Ok(Node {
            expr: Expr::Compare(op, Box::new(left), Box::new(right)),
            at,
        })
    }

    fn sum(&mut self) -> Result<Node, SyntaxError> {
        let mut left = self.unary()?;
        loop {
            let add = self.is_sym("+");
            if !add && !self.is_sym("-") {
                return Ok(left);
            }
            let at = self.at();
            self.pos += 1;
            let right = self.unary()?;
            let expr = if add {
                Expr::Add(Box::new(left), Box::new(right))
            } else {
                Expr::Sub(Box::new(left), Box::new(right))
            };
            left = Node { expr, at };
        }
    }

    fn unary(&mut self) -> Result<Node, SyntaxError> {
        if self.is_sym("-") {
            let at = self.at();
            self.pos += 1;
            self.deeper(at)?;
            let inner = self.unary()?;
            self.depth -= 1;
            return Ok(Node {
                expr: Expr::Neg(Box::new(inner)),
                at,
            });
        }
        self.atom()
    }

    fn ident(&mut self) -> Result<(String, usize), SyntaxError> {
        match self.next() {
            (Tok::Ident(s), at) if !KEYWORDS.contains(&s.as_str()) => Ok((s, at)),
            (Tok::Ident(s), at) => Err(SyntaxError {
                at,
                message: format!("`{s}` is a keyword, not a name"),
            }),
            (_, at) => Err(SyntaxError {
                at,
                message: "expected a name".to_owned(),
            }),
        }
    }

    fn call_args(&mut self, open: usize) -> Result<Vec<Node>, SyntaxError> {
        self.deeper(open)?;
        let mut args = Vec::new();
        if !self.is_sym(")") {
            loop {
                args.push(self.expr()?);
                if self.is_sym(",") {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }
        self.expect(")")?;
        self.depth -= 1;
        Ok(args)
    }

    fn atom(&mut self) -> Result<Node, SyntaxError> {
        let at = self.at();
        match self.peek().clone() {
            Tok::Int(v) => {
                self.pos += 1;
                Ok(Node {
                    expr: Expr::Int(v),
                    at,
                })
            }
            Tok::Float(v) => {
                self.pos += 1;
                Ok(Node {
                    expr: Expr::Float(v),
                    at,
                })
            }
            Tok::Str(s) => {
                self.pos += 1;
                Ok(Node {
                    expr: Expr::Asset(s),
                    at,
                })
            }
            Tok::Sym("(") => {
                self.pos += 1;
                self.deeper(at)?;
                let inner = self.expr()?;
                self.expect(")")?;
                self.depth -= 1;
                Ok(inner)
            }
            Tok::Ident(word) => match word.as_str() {
                "true" | "false" => {
                    self.pos += 1;
                    Ok(Node {
                        expr: Expr::Bool(word == "true"),
                        at,
                    })
                }
                "any" | "all" | "count" => {
                    self.pos += 1;
                    let quantifier = match word.as_str() {
                        "any" => Quantifier::Any,
                        "all" => Quantifier::All,
                        _ => Quantifier::Count,
                    };
                    let open = self.at();
                    self.expect("(")?;
                    self.deeper(open)?;
                    let (bound, _) = self.ident()?;
                    if !self.is_kw("in") {
                        return self.err("expected `in`");
                    }
                    self.pos += 1;
                    let call_at = self.at();
                    let (name, _) = self.ident()?;
                    let call_open = self.at();
                    self.expect("(")?;
                    let args = self.call_args(call_open)?;
                    self.expect(":")?;
                    let body = self.expr()?;
                    self.expect(")")?;
                    self.depth -= 1;
                    Ok(Node {
                        expr: Expr::Quant {
                            quantifier,
                            bound,
                            collection: Box::new(Node {
                                expr: Expr::Call { name, args },
                                at: call_at,
                            }),
                            body: Box::new(body),
                        },
                        at,
                    })
                }
                _ => {
                    let (first, _) = self.ident()?;
                    if self.is_sym("(") {
                        let open = self.at();
                        self.pos += 1;
                        let args = self.call_args(open)?;
                        return Ok(Node {
                            expr: Expr::Call { name: first, args },
                            at,
                        });
                    }
                    let mut parts = vec![first];
                    while self.is_sym(".") {
                        self.pos += 1;
                        parts.push(self.ident()?.0);
                    }
                    let sub = if self.is_sym("#") {
                        self.pos += 1;
                        Some(self.ident()?.0)
                    } else {
                        None
                    };
                    Ok(Node {
                        expr: Expr::Name { parts, sub },
                        at,
                    })
                }
            },
            Tok::End => self.err("the condition ends too early"),
            _ => self.err("expected a value, a name, or `(`"),
        }
    }

    fn end(&self) -> Result<(), SyntaxError> {
        if matches!(self.peek(), Tok::End) {
            Ok(())
        } else {
            self.err("unexpected text after the expression")
        }
    }
}

/// Parses a condition.
pub fn parse_condition(text: &str) -> Result<Node, SyntaxError> {
    let mut p = Parser {
        toks: lex_bounded(text)?,
        pos: 0,
        depth: 0,
    };
    let node = p.expr()?;
    p.end()?;
    Ok(node)
}

/// Parses one effect: a call, or `name = expr`.
pub fn parse_effect(text: &str) -> Result<Effect, SyntaxError> {
    let mut p = Parser {
        toks: lex_bounded(text)?,
        pos: 0,
        depth: 0,
    };
    let at = p.at();
    let (first, _) = p.ident()?;
    if p.is_sym("(") {
        let open = p.at();
        p.pos += 1;
        let args = p.call_args(open)?;
        p.end()?;
        return Ok(Effect::Call(Node {
            expr: Expr::Call { name: first, args },
            at,
        }));
    }
    let mut name = vec![first];
    while p.is_sym(".") {
        p.pos += 1;
        name.push(p.ident()?.0);
    }
    p.expect("=")?;
    let value = p.expr()?;
    p.end()?;
    Ok(Effect::Assign { name, at, value })
}

#[cfg(test)]
mod tests;
