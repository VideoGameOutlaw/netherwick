//! A recursive-descent parser from pattern text straight to HIR, with flags
//! and case folding applied as it goes. Errors carry a byte span.

use crate::class::ClassSet;
use crate::hir::{Hir, Look};
use crate::unicode;

pub const MAX_REPEAT: u32 = 1000;
const MAX_DEPTH: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub message: String,
    pub start: usize,
    pub end: usize,
    pub pattern: String,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "error: {} at {}..{}", self.message, self.start, self.end)?;
        writeln!(f, "    {}", self.pattern)?;
        let lead = self.pattern[..self.start].chars().count();
        let width = self.pattern[self.start..self.end].chars().count().max(1);
        write!(f, "    {}{}", " ".repeat(lead), "^".repeat(width))
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Copy, Default)]
struct Flags {
    i: bool,
    m: bool,
    s: bool,
}

pub struct Parsed {
    pub hir: Hir,
    pub groups: u32,
    pub names: Vec<Option<String>>,
}

struct Parser<'a> {
    pat: &'a str,
    pos: usize,
    flags: Flags,
    groups: u32,
    names: Vec<Option<String>>,
    depth: usize,
}

pub fn parse(pattern: &str) -> Result<Parsed, Error> {
    let mut p = Parser {
        pat: pattern,
        pos: 0,
        flags: Flags::default(),
        groups: 0,
        names: vec![None],
        depth: 0,
    };
    let hir = p.parse_alt()?;
    if p.pos < pattern.len() {
        return Err(p.err("unopened group: this ')' has no matching '('", p.pos, p.pos + 1));
    }
    Ok(Parsed {
        hir: hir.simplify(),
        groups: p.groups + 1,
        names: p.names,
    })
}

impl<'a> Parser<'a> {
    fn err(&self, msg: &str, start: usize, end: usize) -> Error {
        // Callers often point one byte past the position; widen to whole characters.
        let mut end = end.min(self.pat.len());
        while !self.pat.is_char_boundary(end) {
            end += 1;
        }
        let mut start = start.min(end);
        while !self.pat.is_char_boundary(start) {
            start -= 1;
        }
        Error {
            message: msg.to_string(),
            start,
            end,
            pattern: self.pat.to_string(),
        }
    }

    fn peek(&self) -> Option<char> {
        self.pat[self.pos..].chars().next()
    }

    fn peek_at(&self, n: usize) -> Option<char> {
        self.pat[self.pos..].chars().nth(n)
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += c.len_utf8();
            true
        } else {
            false
        }
    }

    fn parse_alt(&mut self) -> Result<Hir, Error> {
        let mut alts = vec![self.parse_concat()?];
        while self.eat('|') {
            alts.push(self.parse_concat()?);
        }
        Ok(if alts.len() == 1 {
            alts.pop().unwrap()
        } else {
            Hir::Alt(alts)
        })
    }

    fn parse_concat(&mut self) -> Result<Hir, Error> {
        let mut items: Vec<Hir> = Vec::new();
        let mut last_atom_start: Option<usize> = None;
        let mut last_was_repeat = false;
        while let Some(c) = self.peek() {
            let start = self.pos;
            match c {
                '|' | ')' => break,
                '*' | '+' | '?' | '{' => {
                    if last_atom_start.is_none() {
                        return Err(self.err("repetition operator has nothing to repeat", start, start + 1));
                    }
                    if last_was_repeat {
                        return Err(self.err(
                            "a repetition cannot directly follow another (possessive and nested forms are not supported)",
                            start,
                            start + 1,
                        ));
                    }
                    let (min, max) = self.parse_repeat_op()?;
                    let greedy = !self.eat('?');
                    let sub = items.pop().unwrap();
                    items.push(Hir::Repeat {
                        min,
                        max,
                        greedy,
                        sub: Box::new(sub),
                    });
                    last_was_repeat = true;
                    continue;
                }
                _ => {}
            }
            match self.parse_atom()? {
                Some(h) => {
                    items.push(h);
                    last_atom_start = Some(start);
                    last_was_repeat = false;
                }
                None => {
                    last_atom_start = None;
                    last_was_repeat = false;
                }
            }
        }
        Ok(Hir::Concat(items))
    }

    fn parse_repeat_op(&mut self) -> Result<(u32, Option<u32>), Error> {
        let start = self.pos;
        match self.bump().unwrap() {
            '*' => Ok((0, None)),
            '+' => Ok((1, None)),
            '?' => Ok((0, Some(1))),
            _ => {
                let min = self.parse_number().unwrap_or(0);
                let max = if self.eat(',') {
                    if self.peek() == Some('}') {
                        None
                    } else {
                        Some(self.parse_number_req(start)?)
                    }
                } else {
                    Some(min)
                };
                if !self.eat('}') {
                    return Err(self.err("unclosed counted repetition: expected '}'", start, self.pos));
                }
                if self.pat[start..self.pos] == *"{}" || self.pat[start..self.pos] == *"{,}" {
                    return Err(self.err("counted repetition needs at least one number", start, self.pos));
                }
                if min > MAX_REPEAT || max.is_some_and(|m| m > MAX_REPEAT) {
                    return Err(self.err(
                        &format!("repetition count exceeds the limit of {MAX_REPEAT}"),
                        start,
                        self.pos,
                    ));
                }
                if let Some(m) = max
                    && m < min
                {
                    return Err(self.err(
                        &format!("invalid repetition range: {min} is greater than {m}"),
                        start,
                        self.pos,
                    ));
                }
                Ok((min, max))
            }
        }
    }

    fn parse_number(&mut self) -> Option<u32> {
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        if start == self.pos {
            return None;
        }
        Some(self.pat[start..self.pos].parse::<u32>().unwrap_or(u32::MAX))
    }

    fn parse_number_req(&mut self, op_start: usize) -> Result<u32, Error> {
        self.parse_number()
            .ok_or_else(|| self.err("expected a number in counted repetition", op_start, self.pos + 1))
    }

    /// Parses one atom. Returns None for a flag group like `(?i)` that only changes state.
    fn parse_atom(&mut self) -> Result<Option<Hir>, Error> {
        let start = self.pos;
        let c = self.bump().unwrap();
        let hir = match c {
            '(' => return self.parse_group(start),
            '[' => {
                let set = self.parse_class(start)?;
                Hir::Class(set)
            }
            '.' => {
                if self.flags.s {
                    Hir::Class(ClassSet::any())
                } else {
                    Hir::Class(ClassSet::single('\n').negate())
                }
            }
            '^' => Hir::Look(if self.flags.m { Look::StartLine } else { Look::StartText }),
            '$' => Hir::Look(if self.flags.m { Look::EndLine } else { Look::EndText }),
            '\\' => self.parse_escape(start, false)?,
            _ => self.literal(c),
        };
        Ok(Some(hir))
    }

    fn literal(&self, c: char) -> Hir {
        if self.flags.i {
            let set = ClassSet::single(c).case_fold();
            if set.as_single().is_none() {
                return Hir::Class(set);
            }
        }
        Hir::Literal(vec![c])
    }

    fn parse_group(&mut self, start: usize) -> Result<Option<Hir>, Error> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.err("groups are nested too deeply", start, self.pos));
        }
        let saved = self.flags;
        let mut capture: Option<Option<String>> = Some(None);
        if self.eat('?') {
            if self.eat('P') || self.peek() == Some('<') && self.peek_at(1) != Some('=') && self.peek_at(1) != Some('!')
            {
                if !self.eat('<') {
                    return Err(self.err("expected '<' after (?P", start, self.pos + 1));
                }
                let name_start = self.pos;
                while self.peek().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    self.bump();
                }
                let name = self.pat[name_start..self.pos].to_string();
                if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) {
                    return Err(self.err("invalid group name", name_start, self.pos + 1));
                }
                if !self.eat('>') {
                    return Err(self.err("unclosed group name: expected '>'", name_start, self.pos + 1));
                }
                if self.names.iter().any(|n| n.as_deref() == Some(name.as_str())) {
                    return Err(self.err("duplicate group name", name_start, self.pos - 1));
                }
                capture = Some(Some(name));
            } else {
                let flags_start = self.pos;
                let mut negate = false;
                loop {
                    match self.bump() {
                        Some('i') => self.flags.i = !negate,
                        Some('m') => self.flags.m = !negate,
                        Some('s') => self.flags.s = !negate,
                        Some('-') if !negate => negate = true,
                        Some(':') => {
                            capture = None;
                            break;
                        }
                        Some(')') => {
                            if self.pos - flags_start == 1 {
                                return Err(self.err("empty flag group", start, self.pos));
                            }
                            // A bare flag group changes flags until the end of the enclosing group.
                            self.depth -= 1;
                            return Ok(None);
                        }
                        Some('=' | '!' | '<') => {
                            return Err(self.err("look-around assertions are not supported", start, self.pos));
                        }
                        Some(_) => {
                            return Err(self.err("unknown group flag", self.pos - 1, self.pos));
                        }
                        None => return Err(self.err("unclosed group", start, self.pos)),
                    }
                }
            }
        }
        let index = if let Some(name) = &capture {
            self.groups += 1;
            self.names.push(name.clone());
            Some(self.groups)
        } else {
            None
        };
        let sub = self.parse_alt()?;
        if !self.eat(')') {
            return Err(self.err("unclosed group: expected ')'", start, start + 1));
        }
        self.flags = saved;
        self.depth -= 1;
        Ok(Some(match index {
            Some(index) => Hir::Capture {
                index,
                name: capture.flatten(),
                sub: Box::new(sub),
            },
            None => sub,
        }))
    }

    fn parse_hex(&mut self, start: usize, digits: usize) -> Result<char, Error> {
        let braced = digits == 0;
        if braced && !self.eat('{') {
            return Err(self.err("expected '{' after \\x", start, self.pos + 1));
        }
        let h_start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_hexdigit()) && (braced || self.pos - h_start < digits) {
            self.pos += 1;
        }
        let text = &self.pat[h_start..self.pos];
        if text.is_empty() || (!braced && text.len() != digits) || text.len() > 8 {
            return Err(self.err("invalid hexadecimal escape", start, self.pos + 1));
        }
        if braced && !self.eat('}') {
            return Err(self.err("unclosed hexadecimal escape: expected '}'", start, self.pos + 1));
        }
        let v = u32::from_str_radix(text, 16).unwrap();
        char::from_u32(v).ok_or_else(|| self.err("escape is not a Unicode scalar value", start, self.pos))
    }

    fn parse_escape(&mut self, start: usize, in_class: bool) -> Result<Hir, Error> {
        let Some(c) = self.bump() else {
            return Err(self.err("pattern ends with a lone backslash", start, start + 1));
        };
        let ch = match c {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            'f' => '\x0C',
            'v' => '\x0B',
            'a' => '\x07',
            '0' => '\0',
            'x' => {
                if self.peek() == Some('{') {
                    self.parse_hex(start, 0)?
                } else {
                    self.parse_hex(start, 2)?
                }
            }
            'u' => self.parse_hex(start, 4)?,
            'd' | 'D' | 'w' | 'W' | 's' | 'S' => {
                let set = match c.to_ascii_lowercase() {
                    'd' => unicode::digit_class(),
                    'w' => unicode::word_class(),
                    _ => unicode::space_class(),
                };
                return Ok(Hir::Class(if c.is_ascii_uppercase() { set.negate() } else { set }));
            }
            'p' | 'P' => {
                let name = if self.eat('{') {
                    let n_start = self.pos;
                    while self.peek().is_some_and(|c| c != '}') {
                        self.bump();
                    }
                    let name = self.pat[n_start..self.pos].to_string();
                    if !self.eat('}') {
                        return Err(self.err("unclosed property name: expected '}'", start, self.pos));
                    }
                    name
                } else {
                    match self.bump() {
                        Some(ch) => ch.to_string(),
                        None => return Err(self.err("expected a property name after \\p", start, self.pos)),
                    }
                };
                let Some(set) = unicode::property(&name) else {
                    return Err(self.err(&format!("unknown Unicode property '{name}'"), start, self.pos));
                };
                let set = if self.flags.i { set.case_fold() } else { set };
                return Ok(Hir::Class(if c == 'P' { set.negate() } else { set }));
            }
            'A' | 'z' | 'Z' | 'b' | 'B' if !in_class => {
                return Ok(Hir::Look(match c {
                    'A' => Look::StartText,
                    'z' | 'Z' => Look::EndText,
                    'b' => Look::WordBoundary,
                    _ => Look::NotWordBoundary,
                }));
            }
            '1'..='9' => {
                return Err(self.err("backreferences are not supported", start, self.pos));
            }
            c if c.is_ascii() && !c.is_ascii_alphanumeric() => c,
            _ => {
                let what = if in_class {
                    "escape sequence not allowed in a class"
                } else {
                    "unrecognized escape sequence"
                };
                return Err(self.err(what, start, self.pos));
            }
        };
        Ok(self.literal(ch))
    }

    /// Parses a bracketed class after its '['. Supports ranges, negation,
    /// nested classes, `&&` intersection and `--` difference.
    fn parse_class(&mut self, start: usize) -> Result<ClassSet, Error> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.err("classes are nested too deeply", start, self.pos));
        }
        let negated = self.eat('^');
        // Items are collected as raw ranges and canonicalized once per operand,
        // so a class with thousands of items is not quadratic.
        let mut items: Vec<(u32, u32)> = Vec::new();
        let mut pending_op: Option<(char, ClassSet)> = None;
        let mut first = true;
        loop {
            let item_start = self.pos;
            let Some(c) = self.peek() else {
                return Err(self.err("unclosed character class: expected ']'", start, start + 1));
            };
            if c == ']' && !first {
                self.bump();
                break;
            }
            if (c == '&' && self.peek_at(1) == Some('&')) || (c == '-' && self.peek_at(1) == Some('-')) {
                self.pos += 2;
                let lhs = ClassSet::from_ranges(std::mem::take(&mut items));
                let lhs = match pending_op.take() {
                    Some((op, l)) => apply(op, &l, &lhs),
                    None => lhs,
                };
                pending_op = Some((c, lhs));
                first = false;
                continue;
            }
            first = false;
            let item = if c == '[' {
                self.bump();
                self.parse_class(item_start)?
            } else {
                let lo = self.class_atom()?;
                match lo {
                    ClassAtom::Set(s) => s,
                    ClassAtom::Char(lo) => {
                        if self.peek() == Some('-') && self.peek_at(1).is_some_and(|n| n != ']' && n != '-') {
                            self.bump();
                            let hi_start = self.pos;
                            match self.class_atom()? {
                                ClassAtom::Char(hi) => {
                                    if hi < lo {
                                        return Err(self.err(
                                            "invalid class range: start is greater than end",
                                            item_start,
                                            self.pos,
                                        ));
                                    }
                                    ClassSet::from_ranges(vec![(lo as u32, hi as u32)])
                                }
                                ClassAtom::Set(_) => {
                                    return Err(self.err("a class range cannot end with a set", hi_start, self.pos));
                                }
                            }
                        } else {
                            ClassSet::single(lo)
                        }
                    }
                }
            };
            items.extend_from_slice(item.ranges());
        }
        let mut acc = ClassSet::from_ranges(items);
        if let Some((op, lhs)) = pending_op {
            acc = apply(op, &lhs, &acc);
        }
        if self.flags.i {
            acc = acc.case_fold();
        }
        self.depth -= 1;
        Ok(if negated { acc.negate() } else { acc })
    }

    fn class_atom(&mut self) -> Result<ClassAtom, Error> {
        let start = self.pos;
        let c = self.bump().unwrap();
        if c != '\\' {
            return Ok(ClassAtom::Char(c));
        }
        let saved_i = self.flags.i;
        self.flags.i = false;
        let h = self.parse_escape(start, true);
        self.flags.i = saved_i;
        Ok(match h? {
            Hir::Literal(v) => ClassAtom::Char(v[0]),
            Hir::Class(s) => ClassAtom::Set(s),
            _ => unreachable!("escapes in classes produce characters or sets"),
        })
    }
}

enum ClassAtom {
    Char(char),
    Set(ClassSet),
}

fn apply(op: char, lhs: &ClassSet, rhs: &ClassSet) -> ClassSet {
    if op == '&' {
        lhs.intersect(rhs)
    } else {
        lhs.difference(rhs)
    }
}
