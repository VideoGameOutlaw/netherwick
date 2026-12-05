//! Thompson NFA construction, the shared assertion semantics and the
//! character equivalence classes used by the DFA engines.

use crate::class::{ClassSet, show};
use crate::hir::{Hir, Look};
use crate::unicode;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

pub type StateId = u32;
pub const MAX_STATES: usize = 200_000;

#[derive(Clone, Debug)]
pub enum State {
    /// Consumes one character in one of the ranges. Copies of one class (as
    /// in `\p{L}{100}`) share a single table.
    Range {
        ranges: Arc<[(u32, u32)]>,
        next: StateId,
    },
    /// Epsilon transitions, in priority order.
    Union {
        alts: Box<[StateId]>,
    },
    Save {
        slot: u32,
        next: StateId,
    },
    Look {
        look: Look,
        next: StateId,
    },
    Match,
    Fail,
}

#[derive(Clone, Debug)]
pub struct Nfa {
    pub states: Vec<State>,
    pub start_anchored: StateId,
    /// Start state with a lazy `(?s:.)*?` prefix, for unanchored searches.
    pub start_unanchored: StateId,
    pub slots: usize,
    pub looks: u8,
}

pub struct TooBig;

impl Nfa {
    /// Compiles `hir`. With `captures` off no Save states are emitted.
    pub fn compile(hir: &Hir, groups: u32, captures: bool) -> Result<Nfa, TooBig> {
        let mut c = Compiler {
            states: Vec::new(),
            captures,
            shared: HashMap::new(),
        };
        let m = c.push(State::Match)?;
        let end = if captures {
            c.push(State::Save { slot: 1, next: m })?
        } else {
            m
        };
        let body = c.compile(hir, end)?;
        let start_anchored = if captures {
            c.push(State::Save { slot: 0, next: body })?
        } else {
            body
        };
        let u = c.push(State::Union { alts: Box::new([]) })?;
        let any = c.push(State::Range {
            ranges: ClassSet::any().ranges().into(),
            next: u,
        })?;
        c.states[u as usize] = State::Union {
            alts: Box::new([start_anchored, any]),
        };
        let looks = c.states.iter().fold(0u8, |acc, s| match s {
            State::Look { look, .. } => acc | look.bit(),
            _ => acc,
        });
        let slots = if captures { groups as usize * 2 } else { 0 };
        Ok(Nfa {
            states: c.states,
            start_anchored,
            start_unanchored: u,
            slots,
            looks,
        })
    }

    pub fn has_word_look(&self) -> bool {
        self.looks & (Look::WordBoundary.bit() | Look::NotWordBoundary.bit()) != 0
    }

    pub fn has_line_look(&self) -> bool {
        self.looks & (Look::StartLine.bit() | Look::EndLine.bit()) != 0
    }

    pub fn dump(&self) -> String {
        let mut s = String::new();
        for (i, st) in self.states.iter().enumerate() {
            let mark = if i as u32 == self.start_anchored {
                "A>"
            } else if i as u32 == self.start_unanchored {
                "U>"
            } else {
                "  "
            };
            let _ = writeln!(s, "{mark}{i:4}: {}", describe(st));
        }
        s
    }
}

pub fn describe(st: &State) -> String {
    match st {
        State::Range { ranges, next } => format!("{} -> {next}", ClassSet::from_ranges(ranges.to_vec())),
        State::Union { alts } => {
            format!(
                "union({})",
                alts.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(", ")
            )
        }
        State::Save { slot, next } => format!("save({slot}) -> {next}"),
        State::Look { look, next } => format!("{} -> {next}", look.name()),
        State::Match => "MATCH".to_string(),
        State::Fail => "FAIL".to_string(),
    }
}

struct Compiler {
    states: Vec<State>,
    captures: bool,
    /// Range tables by the address of their class in the HIR being compiled.
    shared: HashMap<*const ClassSet, Arc<[(u32, u32)]>>,
}

impl Compiler {
    fn push(&mut self, s: State) -> Result<StateId, TooBig> {
        if self.states.len() >= MAX_STATES {
            return Err(TooBig);
        }
        self.states.push(s);
        Ok(self.states.len() as StateId - 1)
    }

    fn union(&mut self, preferred: StateId, other: StateId) -> Result<StateId, TooBig> {
        self.push(State::Union {
            alts: Box::new([preferred, other]),
        })
    }

    /// Compiles `hir` so that it continues at `next`; returns its entry state.
    fn compile(&mut self, hir: &Hir, next: StateId) -> Result<StateId, TooBig> {
        Ok(match hir {
            Hir::Empty => next,
            Hir::Literal(chars) => {
                let mut cur = next;
                for &ch in chars.iter().rev() {
                    let r = ch as u32;
                    cur = self.push(State::Range {
                        ranges: Arc::new([(r, r)]),
                        next: cur,
                    })?;
                }
                cur
            }
            Hir::Class(set) if set.is_empty() => self.push(State::Fail)?,
            Hir::Class(set) => {
                let ranges = self
                    .shared
                    .entry(std::ptr::from_ref(set))
                    .or_insert_with(|| set.ranges().into())
                    .clone();
                self.push(State::Range { ranges, next })?
            }
            Hir::Look(look) => self.push(State::Look { look: *look, next })?,
            Hir::Capture { index, sub, .. } => {
                if !self.captures {
                    return self.compile(sub, next);
                }
                let close = self.push(State::Save {
                    slot: index * 2 + 1,
                    next,
                })?;
                let body = self.compile(sub, close)?;
                self.push(State::Save {
                    slot: index * 2,
                    next: body,
                })?
            }
            Hir::Concat(items) => {
                let mut cur = next;
                for item in items.iter().rev() {
                    cur = self.compile(item, cur)?;
                }
                cur
            }
            Hir::Alt(items) => {
                let mut alts = Vec::with_capacity(items.len());
                for item in items {
                    alts.push(self.compile(item, next)?);
                }
                self.push(State::Union { alts: alts.into() })?
            }
            Hir::Repeat { min, max, greedy, sub } => {
                let mut cur = next;
                match max {
                    None => {
                        // x* : a loop whose body returns to the union.
                        let u = self.push(State::Union { alts: Box::new([]) })?;
                        let body = self.compile(sub, u)?;
                        let alts: Box<[StateId]> = if *greedy {
                            Box::new([body, next])
                        } else {
                            Box::new([next, body])
                        };
                        self.states[u as usize] = State::Union { alts };
                        cur = u;
                    }
                    Some(max) => {
                        // x{0,k} nests: (x(x(x)?)?)? so skipping one copy skips the rest.
                        for _ in 0..(max - min) {
                            let body = self.compile(sub, cur)?;
                            cur = if *greedy {
                                self.union(body, next)?
                            } else {
                                self.union(next, body)?
                            };
                        }
                    }
                }
                for _ in 0..*min {
                    cur = self.compile(sub, cur)?;
                }
                cur
            }
        })
    }
}

/// Does `look` hold between `prev` and `next` (None means a haystack edge)?
#[inline]
pub fn look_holds(look: Look, prev: Option<char>, next: Option<char>) -> bool {
    match look {
        Look::StartText => prev.is_none(),
        Look::EndText => next.is_none(),
        Look::StartLine => prev.is_none() || prev == Some('\n'),
        Look::EndLine => next.is_none() || next == Some('\n'),
        Look::WordBoundary => prev.is_some_and(unicode::is_word) != next.is_some_and(unicode::is_word),
        Look::NotWordBoundary => prev.is_some_and(unicode::is_word) == next.is_some_and(unicode::is_word),
    }
}

/// Does `look` hold at byte offset `at` of `hay`?
#[inline]
pub fn look_at(look: Look, hay: &str, at: usize) -> bool {
    look_holds(look, hay[..at].chars().next_back(), hay[at..].chars().next())
}

/// Equivalence classes of scalar values: two characters in one class are
/// treated identically by every Range state and every assertion.
#[derive(Clone, Debug)]
pub struct CharClasses {
    starts: Vec<u32>,
    ascii: [u32; 128],
}

impl CharClasses {
    pub fn new(nfa: &Nfa) -> CharClasses {
        let mut cuts = vec![0u32];
        let mut add = |lo: u32, hi: u32| {
            cuts.push(lo);
            if hi < 0x10FFFF {
                cuts.push(hi + 1);
            }
        };
        let mut seen = HashSet::new();
        for st in &nfa.states {
            if let State::Range { ranges, .. } = st
                && seen.insert(Arc::as_ptr(ranges).cast::<(u32, u32)>())
            {
                for &(lo, hi) in ranges.iter() {
                    add(lo, hi);
                }
            }
        }
        if nfa.has_word_look() {
            for &(lo, hi) in unicode::word_class().ranges() {
                add(lo, hi);
            }
        }
        if nfa.has_line_look() {
            add(10, 10);
        }
        cuts.sort_unstable();
        cuts.dedup();
        let mut cc = CharClasses {
            starts: cuts,
            ascii: [0; 128],
        };
        for b in 0..128u32 {
            cc.ascii[b as usize] = cc.slow_class(b);
        }
        cc
    }

    fn slow_class(&self, c: u32) -> u32 {
        (self.starts.partition_point(|&s| s <= c) - 1) as u32
    }

    #[inline]
    pub fn class(&self, c: char) -> u32 {
        let u = c as u32;
        if u < 128 {
            self.ascii[u as usize]
        } else {
            self.slow_class(u)
        }
    }

    /// Number of classes, not counting the end-of-input pseudo class.
    pub fn len(&self) -> usize {
        self.starts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.starts.is_empty()
    }

    /// A character of the class, or None if the class holds only surrogates.
    pub fn representative(&self, class: u32) -> Option<char> {
        char::from_u32(self.starts[class as usize])
    }

    pub fn describe(&self, class: u32) -> String {
        let lo = self.starts[class as usize];
        let hi = self.starts.get(class as usize + 1).map_or(0x10FFFF, |n| n - 1);
        if lo == hi {
            show(lo)
        } else {
            format!("{}-{}", show(lo), show(hi))
        }
    }
}

#[inline]
pub fn in_ranges(ranges: &[(u32, u32)], c: char) -> bool {
    let c = c as u32;
    if ranges.len() <= 4 {
        return ranges.iter().any(|&(lo, hi)| lo <= c && c <= hi);
    }
    let i = ranges.partition_point(|&(_, hi)| hi < c);
    i < ranges.len() && ranges[i].0 <= c
}
