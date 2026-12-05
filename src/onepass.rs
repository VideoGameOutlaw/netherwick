//! The one-pass DFA: for regexes where, at every point of an anchored match,
//! the next character decides which NFA path to follow, captures can be
//! resolved by a single deterministic table walk. Each table entry carries the
//! capture slots to set and the assertions that must hold before moving.

use crate::hir::Look;
use crate::nfa::{CharClasses, Nfa, State, StateId, in_ranges, look_at};
use std::collections::HashMap;

const NONE: u32 = u32::MAX;
pub const MAX_STATES: usize = 2_000;
const MAX_CLASSES: usize = 2_000;

#[derive(Clone, Copy)]
struct Trans {
    next: u32,
    slots: u64,
    looks: u8,
}

pub struct OnePass {
    classes: CharClasses,
    stride: usize,
    table: Vec<Trans>,
    matches: Vec<Option<(u64, u8)>>,
    nslots: usize,
}

const LOOKS: [Look; 6] = [
    Look::StartText,
    Look::EndText,
    Look::StartLine,
    Look::EndLine,
    Look::WordBoundary,
    Look::NotWordBoundary,
];

fn looks_hold(bits: u8, hay: &str, at: usize) -> bool {
    bits == 0 || LOOKS.iter().all(|l| bits & l.bit() == 0 || look_at(*l, hay, at))
}

impl OnePass {
    /// Builds the table, or explains why the regex is not one-pass.
    pub fn build(nfa: &Nfa) -> Result<OnePass, String> {
        if nfa.slots > 64 {
            return Err("more than 31 capture groups".into());
        }
        let classes = CharClasses::new(nfa);
        if classes.len() > MAX_CLASSES {
            return Err(format!(
                "{} character classes is too many for a one-pass table",
                classes.len()
            ));
        }
        let stride = classes.len();
        let reps: Vec<Option<char>> = (0..stride).map(|c| classes.representative(c as u32)).collect();
        let mut ids: HashMap<StateId, u32> = HashMap::new();
        let mut queue: Vec<StateId> = vec![nfa.start_anchored];
        ids.insert(nfa.start_anchored, 0);
        let mut op = OnePass {
            classes,
            stride,
            table: Vec::new(),
            matches: Vec::new(),
            nslots: nfa.slots,
        };
        let mut qi = 0;
        while qi < queue.len() {
            let n = queue[qi];
            qi += 1;
            if queue.len() > MAX_STATES {
                return Err(format!("more than {MAX_STATES} one-pass states"));
            }
            op.table.extend(std::iter::repeat_n(
                Trans {
                    next: NONE,
                    slots: 0,
                    looks: 0,
                },
                stride,
            ));
            op.matches.push(None);
            let q = op.matches.len() - 1;
            let mut seen = std::collections::HashSet::new();
            let mut stack: Vec<(StateId, u64, u8)> = vec![(n, 0, 0)];
            let mut plain_match = false;
            let mut look_match = false;
            while let Some((sid, slots, looks)) = stack.pop() {
                if !seen.insert(sid) {
                    return Err(format!("NFA state {sid} is reachable twice without consuming input"));
                }
                match &nfa.states[sid as usize] {
                    State::Union { alts } => {
                        for &a in alts.iter().rev() {
                            stack.push((a, slots, looks));
                        }
                    }
                    State::Save { slot, next } => stack.push((*next, slots | 1u64 << slot, looks)),
                    State::Look { look, next } => stack.push((*next, slots, looks | look.bit())),
                    State::Fail => {}
                    State::Match => {
                        if op.matches[q].is_some() {
                            return Err("two paths reach Match at once".into());
                        }
                        op.matches[q] = Some((slots, looks));
                        if looks == 0 {
                            plain_match = true;
                        } else {
                            look_match = true;
                        }
                    }
                    State::Range { ranges, next } => {
                        if plain_match {
                            continue; // lower priority than a match that always wins
                        }
                        if look_match {
                            return Err("a conditional match competes with a transition".into());
                        }
                        let target = match ids.get(next) {
                            Some(&t) => t,
                            None => {
                                let t = ids.len() as u32;
                                ids.insert(*next, t);
                                queue.push(*next);
                                t
                            }
                        };
                        for (cls, rep) in reps.iter().enumerate() {
                            let Some(c) = rep else { continue };
                            if !in_ranges(ranges, *c) {
                                continue;
                            }
                            let cell = &mut op.table[q * stride + cls];
                            if cell.next != NONE {
                                return Err(format!(
                                    "two paths both accept '{}' at NFA state {n}",
                                    op.classes.describe(cls as u32)
                                ));
                            }
                            *cell = Trans {
                                next: target,
                                slots,
                                looks,
                            };
                        }
                    }
                }
            }
        }
        Ok(op)
    }

    pub fn states(&self) -> usize {
        self.matches.len()
    }

    /// Anchored leftmost-first search at `start`, filling capture slots.
    pub fn search(&self, hay: &str, start: usize, slots: &mut [Option<usize>]) -> bool {
        let mut cur: Vec<Option<usize>> = vec![None; self.nslots];
        let mut q = 0usize;
        let mut at = start;
        let mut found = false;
        loop {
            if let Some((mask, looks)) = self.matches[q]
                && looks_hold(looks, hay, at)
            {
                slots.copy_from_slice(&cur[..slots.len()]);
                apply(slots, mask, at);
                found = true;
            }
            let Some(c) = hay[at..].chars().next() else { break };
            let t = self.table[q * self.stride + self.classes.class(c) as usize];
            if t.next == NONE || !looks_hold(t.looks, hay, at) {
                break;
            }
            apply(&mut cur, t.slots, at);
            q = t.next as usize;
            at += c.len_utf8();
        }
        found
    }
}

fn apply(slots: &mut [Option<usize>], mut mask: u64, at: usize) {
    while mask != 0 {
        let i = mask.trailing_zeros() as usize;
        if i < slots.len() {
            slots[i] = Some(at);
        }
        mask &= mask - 1;
    }
}
