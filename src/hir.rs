//! The high-level intermediate representation: what the parser produces after
//! flags and case folding are applied, and what every engine is compiled from.

use crate::class::{ClassSet, show};
use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Look {
    StartText,
    EndText,
    StartLine,
    EndLine,
    WordBoundary,
    NotWordBoundary,
}

impl Look {
    /// The assertion that means the same thing when the haystack is read backwards.
    pub fn reversed(self) -> Look {
        match self {
            Look::StartText => Look::EndText,
            Look::EndText => Look::StartText,
            Look::StartLine => Look::EndLine,
            Look::EndLine => Look::StartLine,
            other => other,
        }
    }

    pub fn bit(self) -> u8 {
        1 << (self as u8)
    }

    pub fn name(self) -> &'static str {
        match self {
            Look::StartText => "\\A",
            Look::EndText => "\\z",
            Look::StartLine => "(?m:^)",
            Look::EndLine => "(?m:$)",
            Look::WordBoundary => "\\b",
            Look::NotWordBoundary => "\\B",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hir {
    Empty,
    Literal(Vec<char>),
    Class(ClassSet),
    Look(Look),
    Repeat {
        min: u32,
        max: Option<u32>,
        greedy: bool,
        sub: Box<Hir>,
    },
    Capture {
        index: u32,
        name: Option<String>,
        sub: Box<Hir>,
    },
    Concat(Vec<Hir>),
    Alt(Vec<Hir>),
}

impl Hir {
    /// Applies the structural simplifications every engine benefits from:
    /// flattening, literal merging, one-character alternations as classes.
    pub fn simplify(self) -> Hir {
        match self {
            Hir::Class(c) => match c.as_single() {
                Some(ch) => Hir::Literal(vec![ch]),
                None => Hir::Class(c),
            },
            Hir::Repeat { min, max, greedy, sub } => {
                let sub = sub.simplify();
                if sub == Hir::Empty || max == Some(0) {
                    return Hir::Empty;
                }
                if min == 1 && max == Some(1) {
                    return sub;
                }
                Hir::Repeat {
                    min,
                    max,
                    greedy,
                    sub: Box::new(sub),
                }
            }
            Hir::Capture { index, name, sub } => Hir::Capture {
                index,
                name,
                sub: Box::new(sub.simplify()),
            },
            Hir::Concat(items) => {
                let mut out: Vec<Hir> = Vec::new();
                for item in items {
                    let item = item.simplify();
                    let parts = match item {
                        Hir::Concat(v) => v,
                        Hir::Empty => continue,
                        other => vec![other],
                    };
                    for p in parts {
                        match (out.last_mut(), p) {
                            (Some(Hir::Literal(a)), Hir::Literal(b)) => a.extend(b),
                            (_, p) => out.push(p),
                        }
                    }
                }
                match out.len() {
                    0 => Hir::Empty,
                    1 => out.pop().unwrap(),
                    _ => Hir::Concat(out),
                }
            }
            Hir::Alt(items) => {
                let mut out = Vec::new();
                for item in items {
                    match item.simplify() {
                        Hir::Alt(v) => out.extend(v),
                        other => out.push(other),
                    }
                }
                if out.len() > 1 && out.iter().all(|h| h.single_char_class().is_some()) {
                    let mut set = ClassSet::empty();
                    for h in &out {
                        set = set.union(&h.single_char_class().unwrap());
                    }
                    return Hir::Class(set).simplify();
                }
                if out.len() == 1 {
                    out.pop().unwrap()
                } else {
                    Hir::Alt(out)
                }
            }
            other => other,
        }
    }

    fn single_char_class(&self) -> Option<ClassSet> {
        match self {
            Hir::Literal(v) if v.len() == 1 => Some(ClassSet::single(v[0])),
            Hir::Class(c) => Some(c.clone()),
            _ => None,
        }
    }

    /// The same language read right to left, with assertions mirrored.
    pub fn reversed(&self) -> Hir {
        match self {
            Hir::Literal(v) => Hir::Literal(v.iter().rev().copied().collect()),
            Hir::Look(l) => Hir::Look(l.reversed()),
            Hir::Repeat { min, max, greedy, sub } => Hir::Repeat {
                min: *min,
                max: *max,
                greedy: *greedy,
                sub: Box::new(sub.reversed()),
            },
            Hir::Capture { index, name, sub } => Hir::Capture {
                index: *index,
                name: name.clone(),
                sub: Box::new(sub.reversed()),
            },
            Hir::Concat(v) => Hir::Concat(v.iter().rev().map(Hir::reversed).collect()),
            Hir::Alt(v) => Hir::Alt(v.iter().map(Hir::reversed).collect()),
            other => other.clone(),
        }
    }

    pub fn has_look(&self) -> bool {
        match self {
            Hir::Look(_) => true,
            Hir::Repeat { sub, .. } | Hir::Capture { sub, .. } => sub.has_look(),
            Hir::Concat(v) | Hir::Alt(v) => v.iter().any(Hir::has_look),
            _ => false,
        }
    }

    pub fn has_capture(&self) -> bool {
        match self {
            Hir::Capture { .. } => true,
            Hir::Repeat { sub, .. } => sub.has_capture(),
            Hir::Concat(v) | Hir::Alt(v) => v.iter().any(Hir::has_capture),
            _ => false,
        }
    }

    /// Whether every match is anchored at the start of the haystack.
    pub fn is_start_anchored(&self) -> bool {
        match self {
            Hir::Look(Look::StartText) => true,
            Hir::Capture { sub, .. } => sub.is_start_anchored(),
            Hir::Concat(v) => v.first().is_some_and(Hir::is_start_anchored),
            Hir::Alt(v) => v.iter().all(Hir::is_start_anchored),
            _ => false,
        }
    }

    pub fn dump(&self) -> String {
        let mut s = String::new();
        self.dump_into(&mut s, 0);
        s
    }

    fn dump_into(&self, s: &mut String, depth: usize) {
        let pad = "  ".repeat(depth);
        match self {
            Hir::Empty => {
                let _ = writeln!(s, "{pad}Empty");
            }
            Hir::Literal(v) => {
                let text: String = v.iter().map(|&c| show(c as u32)).collect();
                let _ = writeln!(s, "{pad}Literal \"{text}\"");
            }
            Hir::Class(c) => {
                let _ = writeln!(s, "{pad}Class {c}");
            }
            Hir::Look(l) => {
                let _ = writeln!(s, "{pad}Look {}", l.name());
            }
            Hir::Repeat { min, max, greedy, sub } => {
                let max = max.map_or("inf".to_string(), |m| m.to_string());
                let kind = if *greedy { "greedy" } else { "lazy" };
                let _ = writeln!(s, "{pad}Repeat {{{min},{max}}} {kind}");
                sub.dump_into(s, depth + 1);
            }
            Hir::Capture { index, name, sub } => {
                match name {
                    Some(n) => {
                        let _ = writeln!(s, "{pad}Capture {index} <{n}>");
                    }
                    None => {
                        let _ = writeln!(s, "{pad}Capture {index}");
                    }
                }
                sub.dump_into(s, depth + 1);
            }
            Hir::Concat(v) | Hir::Alt(v) => {
                let _ = writeln!(
                    s,
                    "{pad}{}",
                    if matches!(self, Hir::Concat(_)) {
                        "Concat"
                    } else {
                        "Alt"
                    }
                );
                for h in v {
                    h.dump_into(s, depth + 1);
                }
            }
        }
    }
}
