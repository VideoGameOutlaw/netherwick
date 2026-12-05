//! A bounded backtracker: depth-first search over the NFA in priority order,
//! with a bitset of visited (state, position) pairs. Each pair is explored at
//! most once, so the running time is O(states × haystack) like the Pike VM,
//! but the bitset limits the haystack length it accepts.

use crate::nfa::{Nfa, State, StateId, in_ranges, look_at};

/// Default visited-set budget in bits (512 KiB of memory).
pub const DEFAULT_BUDGET_BITS: usize = 4 << 20;

enum Frame {
    Step(StateId, usize),
    Restore(usize, Option<usize>),
}

pub struct Backtracker<'n> {
    nfa: &'n Nfa,
    budget_bits: usize,
    visited: Vec<u64>,
    stack: Vec<Frame>,
}

impl<'n> Backtracker<'n> {
    pub fn new(nfa: &'n Nfa) -> Backtracker<'n> {
        Backtracker {
            nfa,
            budget_bits: DEFAULT_BUDGET_BITS,
            visited: Vec::new(),
            stack: Vec::new(),
        }
    }

    pub fn with_budget(nfa: &'n Nfa, budget_bits: usize) -> Backtracker<'n> {
        Backtracker {
            budget_bits,
            ..Backtracker::new(nfa)
        }
    }

    /// The longest span (in bytes) this backtracker accepts.
    pub fn max_span(&self) -> usize {
        (self.budget_bits / self.nfa.states.len().max(1)).saturating_sub(1)
    }

    /// Searches `hay[start..end]` for a match beginning in that window. Returns
    /// None if the window is too long for the visited budget.
    pub fn search(
        &mut self,
        hay: &str,
        start: usize,
        end: usize,
        anchored: bool,
        slots: &mut [Option<usize>],
    ) -> Option<bool> {
        let span = end - start;
        if span > self.max_span() {
            return None;
        }
        let words = (self.nfa.states.len() * (span + 1)).div_ceil(64);
        self.visited.clear();
        self.visited.resize(words, 0);
        let mut at = start;
        loop {
            slots.iter_mut().for_each(|s| *s = None);
            if self.run(hay, start, end, at, slots) {
                return Some(true);
            }
            if anchored || at >= end {
                return Some(false);
            }
            at += hay[at..].chars().next().map_or(1, char::len_utf8);
        }
    }

    fn run(&mut self, hay: &str, start: usize, end: usize, at: usize, slots: &mut [Option<usize>]) -> bool {
        let span1 = end - start + 1;
        self.stack.clear();
        self.stack.push(Frame::Step(self.nfa.start_anchored, at));
        while let Some(frame) = self.stack.pop() {
            let (sid, pos) = match frame {
                Frame::Restore(slot, old) => {
                    slots[slot] = old;
                    continue;
                }
                Frame::Step(s, p) => (s, p),
            };
            let bit = sid as usize * span1 + (pos - start);
            let (w, b) = (bit / 64, 1u64 << (bit % 64));
            if self.visited[w] & b != 0 {
                continue;
            }
            self.visited[w] |= b;
            match &self.nfa.states[sid as usize] {
                State::Range { ranges, next } => {
                    if let Some(c) = hay[pos..end].chars().next()
                        && in_ranges(ranges, c)
                    {
                        self.stack.push(Frame::Step(*next, pos + c.len_utf8()));
                    }
                }
                State::Union { alts } => {
                    for &a in alts.iter().rev() {
                        self.stack.push(Frame::Step(a, pos));
                    }
                }
                State::Save { slot, next } => {
                    let slot = *slot as usize;
                    if slot < slots.len() {
                        self.stack.push(Frame::Restore(slot, slots[slot]));
                        slots[slot] = Some(pos);
                    }
                    self.stack.push(Frame::Step(*next, pos));
                }
                State::Look { look, next } => {
                    if look_at(*look, hay, pos) {
                        self.stack.push(Frame::Step(*next, pos));
                    }
                }
                State::Match => return true,
                State::Fail => {}
            }
        }
        false
    }
}
