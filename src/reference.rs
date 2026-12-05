//! The reference matcher: a direct recursive backtracker over the HIR with
//! continuations, written independently of the NFA engines. It is exponential
//! in the worst case and only meant to be obviously correct; a step budget
//! stops it.
//!
//! Semantics: alternatives are tried in order, greedy repetitions try one
//! more iteration before stopping, lazy ones stop first. The one subtle rule
//! is about loops that can match the empty string. An unbounded repetition
//! has a single decision point ("another iteration, or stop?"). If the
//! current path comes back to the same decision point at the same position
//! without consuming anything in between, that path is a dead end. Counted
//! copies (`x{3}`, `x{0,2}`) are distinct decision points per copy, and an
//! unbounded loop nested in a copy is a distinct loop per copy. This is
//! exactly the rule a Thompson NFA follows when its epsilon closure refuses to
//! revisit a state, stated in terms of the pattern instead of the automaton.

use crate::class::ClassSet;
use crate::hir::{Hir, Look};
use crate::unicode::is_word;
use std::cell::{Cell, RefCell};

pub type Caps = Vec<Option<usize>>;
type K<'a> = &'a mut dyn FnMut(usize, &mut Caps) -> bool;

#[derive(Debug, PartialEq, Eq)]
pub struct Timeout;

pub struct Reference<'h> {
    hir: &'h Hir,
    groups: usize,
    steps: Cell<u64>,
    budget: u64,
    /// Loop decision points on the current path: (repeat node, instance, position).
    active: RefCell<Vec<(usize, u64, usize)>>,
}

struct Rep<'a> {
    node: usize,
    sub: &'a Hir,
    min: u32,
    max: Option<u32>,
    greedy: bool,
    inst: u64,
}

fn mix(a: u64, b: u64) -> u64 {
    (a ^ b.wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .rotate_left(23)
        .wrapping_mul(0xBF58_476D_1CE4_E5B9)
}

impl<'h> Reference<'h> {
    pub fn new(hir: &'h Hir, groups: u32, budget: u64) -> Reference<'h> {
        Reference {
            hir,
            groups: groups as usize,
            steps: Cell::new(0),
            budget,
            active: RefCell::new(Vec::new()),
        }
    }

    pub fn steps(&self) -> u64 {
        self.steps.get()
    }

    /// Leftmost-first search from `start`; returns the capture slots.
    pub fn search(&self, hay: &str, start: usize) -> Result<Option<Caps>, Timeout> {
        let mut at = start;
        loop {
            let mut caps: Caps = vec![None; self.groups * 2];
            let mut found = None;
            let ok = self.m(self.hir, hay, at, 1, &mut caps, &mut |p, c| {
                found = Some((p, c.clone()));
                true
            });
            if self.steps.get() > self.budget {
                return Err(Timeout);
            }
            if ok {
                let (end, mut caps) = found.unwrap();
                caps[0] = Some(at);
                caps[1] = Some(end);
                return Ok(Some(caps));
            }
            match hay[at..].chars().next() {
                Some(c) => at += c.len_utf8(),
                None => return Ok(None),
            }
        }
    }

    fn m(&self, h: &Hir, hay: &str, pos: usize, inst: u64, caps: &mut Caps, k: K) -> bool {
        self.steps.set(self.steps.get() + 1);
        if self.steps.get() > self.budget {
            return false;
        }
        match h {
            Hir::Empty => k(pos, caps),
            Hir::Literal(chars) => {
                let mut p = pos;
                for &want in chars {
                    match hay[p..].chars().next() {
                        Some(c) if c == want => p += c.len_utf8(),
                        _ => return false,
                    }
                }
                k(p, caps)
            }
            Hir::Class(set) => match hay[pos..].chars().next() {
                Some(c) if class_has(set, c) => k(pos + c.len_utf8(), caps),
                _ => false,
            },
            Hir::Look(look) => {
                let before = hay[..pos].chars().next_back();
                let after = hay[pos..].chars().next();
                assertion(*look, before, after) && k(pos, caps)
            }
            Hir::Capture { index, sub, .. } => {
                let (s, e) = (*index as usize * 2, *index as usize * 2 + 1);
                let old_s = caps[s];
                caps[s] = Some(pos);
                let ok = self.m(sub, hay, pos, inst, caps, &mut |p, c: &mut Caps| {
                    let old_e = c[e];
                    c[e] = Some(p);
                    k(p, c) || {
                        c[e] = old_e;
                        false
                    }
                });
                if !ok {
                    caps[s] = old_s;
                }
                ok
            }
            Hir::Concat(items) => self.seq(items, hay, pos, inst, caps, k),
            Hir::Alt(items) => items.iter().any(|item| self.m(item, hay, pos, inst, caps, k)),
            Hir::Repeat { min, max, greedy, sub } => {
                let r = Rep {
                    node: h as *const Hir as usize,
                    sub,
                    min: *min,
                    max: *max,
                    greedy: *greedy,
                    inst,
                };
                self.rep(&r, 0, hay, pos, caps, k)
            }
        }
    }

    fn seq(&self, items: &[Hir], hay: &str, pos: usize, inst: u64, caps: &mut Caps, k: K) -> bool {
        match items.split_first() {
            None => k(pos, caps),
            Some((first, rest)) => self.m(first, hay, pos, inst, caps, &mut |p, c| {
                self.seq(rest, hay, p, inst, c, k)
            }),
        }
    }

    fn rep(&self, r: &Rep, count: u32, hay: &str, pos: usize, caps: &mut Caps, k: K) -> bool {
        let copy = mix(mix(r.inst, r.node as u64), u64::from(count) + 1);
        if count < r.min {
            return self.m(r.sub, hay, pos, copy, caps, &mut |p, c| {
                self.rep(r, count + 1, hay, p, c, k)
            });
        }
        if r.max == Some(count) {
            return k(pos, caps);
        }
        if r.max.is_some() {
            let more = |caps: &mut Caps, k: K| {
                self.m(r.sub, hay, pos, copy, caps, &mut |p, c| {
                    self.rep(r, count + 1, hay, p, c, k)
                })
            };
            return if r.greedy {
                more(caps, k) || k(pos, caps)
            } else {
                k(pos, caps) || more(caps, k)
            };
        }
        // The single decision point of the unbounded part.
        let star = mix(mix(r.inst, r.node as u64), 0);
        let key = (r.node, star, pos);
        if self.active.borrow().contains(&key) {
            return false;
        }
        self.active.borrow_mut().push(key);
        let more = |caps: &mut Caps, k: K| {
            self.m(r.sub, hay, pos, star, caps, &mut |p, c| {
                self.rep(r, count + 1, hay, p, c, k)
            })
        };
        let ok = if r.greedy {
            more(caps, k) || k(pos, caps)
        } else {
            k(pos, caps) || more(caps, k)
        };
        let mut active = self.active.borrow_mut();
        let i = active.iter().rposition(|x| *x == key).unwrap();
        active.remove(i);
        ok
    }
}

fn class_has(set: &ClassSet, c: char) -> bool {
    set.ranges().iter().any(|&(lo, hi)| lo <= c as u32 && c as u32 <= hi)
}

fn assertion(look: Look, before: Option<char>, after: Option<char>) -> bool {
    let wb = before.map(is_word).unwrap_or(false);
    let wa = after.map(is_word).unwrap_or(false);
    match look {
        Look::StartText => before.is_none(),
        Look::EndText => after.is_none(),
        Look::StartLine => matches!(before, None | Some('\n')),
        Look::EndLine => matches!(after, None | Some('\n')),
        Look::WordBoundary => wb ^ wa,
        Look::NotWordBoundary => !(wb ^ wa),
    }
}
