//! A lazy DFA: deterministic states are built on demand from ordered sets of
//! NFA states and cached, with a bounded cache that is flushed when full and a
//! give-up rule when flushing happens too often to pay off.
//!
//! A DFA state is (context, ordered NFA states) where the NFA states are the
//! ones reached right after consuming a character, before their epsilon
//! closure. The closure needs the next character to decide assertions such as
//! `\b` and `$`, so the transition on character class `c` computes the closure
//! with `c` as look-ahead, records whether Match was reached there (a match
//! ending before `c`) and then steps over `c`. The context remembers what kind
//! of character was consumed last (edge, newline, word, other) for look-behind.
//! In leftmost-first mode the closure stops at Match, dropping lower-priority
//! threads exactly like the Pike VM does.

use crate::nfa::{CharClasses, Nfa, State, StateId, in_ranges, look_holds};
use crate::pikevm::SparseSet;
use crate::prefilter::Prefilter;
use crate::unicode::is_word;
use std::collections::HashMap;
use std::sync::Arc;

const UNKNOWN: u32 = u32::MAX;
const MATCH_BIT: u32 = 1 << 30;
const ID_MASK: u32 = MATCH_BIT - 1;
const DEAD: u32 = ID_MASK;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    LeftmostFirst,
    Longest,
}

#[derive(Debug, PartialEq, Eq)]
pub struct GaveUp {
    pub at: usize,
}

type Key = (u8, Box<[StateId]>);

#[derive(Clone)]
pub struct LazyDfa {
    /// Shared between the clones a multi-threaded `Regex` makes.
    nfa: Arc<Nfa>,
    pub classes: CharClasses,
    mode: Mode,
    stride: usize,
    max_states: usize,
    /// Give up when a flush happens after fewer than this many bytes per cached state.
    pub min_bytes_per_state: usize,
    map: HashMap<Key, u32>,
    keys: Vec<Key>,
    trans: Vec<u32>,
    starts: [u32; 8],
    pub flushes: usize,
    pub built: usize,
    set: SparseSet,
    stack: Vec<StateId>,
}

impl LazyDfa {
    pub fn new(nfa: Nfa, mode: Mode, cache_bytes: usize) -> LazyDfa {
        let classes = CharClasses::new(&nfa);
        let stride = classes.len() + 1;
        let max_states = (cache_bytes / (stride * 4 + 64)).max(3);
        let n = nfa.states.len();
        LazyDfa {
            nfa: Arc::new(nfa),
            classes,
            mode,
            stride,
            max_states,
            min_bytes_per_state: 10,
            map: HashMap::new(),
            keys: Vec::new(),
            trans: Vec::new(),
            starts: [UNKNOWN; 8],
            flushes: 0,
            built: 0,
            set: SparseSet::new(n),
            stack: Vec::new(),
        }
    }

    pub fn nfa(&self) -> &Nfa {
        &self.nfa
    }

    pub fn cached_states(&self) -> usize {
        self.keys.len()
    }

    fn is_unanchored_start(&self, id: u32) -> bool {
        let k = &self.keys[id as usize].1;
        k.len() == 1 && k[0] == self.nfa.start_unanchored
    }

    pub fn max_states(&self) -> usize {
        self.max_states
    }

    /// Forces a tiny cache (for tests): `n` states at most.
    pub fn set_max_states(&mut self, n: usize) {
        self.max_states = n.max(2);
    }

    fn ctx_of(&self, c: Option<char>) -> u8 {
        match c {
            None => 0,
            Some('\n') if self.nfa.has_line_look() => 1,
            Some(c) if self.nfa.has_word_look() && is_word(c) => 2,
            Some(_) => 3,
        }
    }

    fn ctx_char(ctx: u8) -> Option<char> {
        match ctx {
            0 => None,
            1 => Some('\n'),
            2 => Some('a'),
            _ => Some('-'),
        }
    }

    fn flush(&mut self) {
        self.map.clear();
        self.keys.clear();
        self.trans.clear();
        self.starts = [UNKNOWN; 8];
        self.flushes += 1;
    }

    fn intern(&mut self, key: Key) -> u32 {
        if let Some(&id) = self.map.get(&key) {
            return id;
        }
        let id = self.keys.len() as u32;
        self.keys.push(key.clone());
        self.map.insert(key, id);
        self.trans.resize(self.trans.len() + self.stride, UNKNOWN);
        self.built += 1;
        id
    }

    fn start(&mut self, ctx: u8, anchored: bool) -> u32 {
        let slot = ctx as usize * 2 + anchored as usize;
        if self.starts[slot] == UNKNOWN {
            if self.keys.len() >= self.max_states {
                self.flush();
            }
            let s = if anchored {
                self.nfa.start_anchored
            } else {
                self.nfa.start_unanchored
            };
            self.starts[slot] = self.intern((ctx, Box::new([s])));
        }
        self.starts[slot]
    }

    /// Computes (and caches) the transition of `cur` on `class`. Returns the
    /// entry and the possibly renumbered id of `cur` after a cache flush.
    fn compute(&mut self, cur: u32, class: usize, at: usize, since_flush: &mut usize) -> Result<(u32, u32), GaveUp> {
        let (ctx, states) = self.keys[cur as usize].clone();
        let la = if class == self.stride - 1 {
            None
        } else {
            self.classes.representative(class as u32)
        };
        if class != self.stride - 1 && la.is_none() {
            return Ok((DEAD, cur));
        }
        let prev = Self::ctx_char(ctx);
        // Epsilon closure in priority order.
        self.set.clear();
        let mut consuming: Vec<StateId> = Vec::new();
        let mut matched = false;
        'outer: for &s in states.iter() {
            self.stack.push(s);
            while let Some(sid) = self.stack.pop() {
                if !self.set.insert(sid) {
                    continue;
                }
                match &self.nfa.states[sid as usize] {
                    State::Union { alts } => self.stack.extend(alts.iter().rev()),
                    State::Save { next, .. } => self.stack.push(*next),
                    State::Look { look, next } => {
                        if look_holds(*look, prev, la) {
                            self.stack.push(*next);
                        }
                    }
                    State::Range { .. } => consuming.push(sid),
                    State::Match => {
                        matched = true;
                        if self.mode == Mode::LeftmostFirst {
                            self.stack.clear();
                            break 'outer;
                        }
                    }
                    State::Fail => {}
                }
            }
        }
        let flag = if matched { MATCH_BIT } else { 0 };
        let Some(c) = la else {
            return Ok((DEAD | flag, cur));
        };
        self.set.clear();
        let mut next: Vec<StateId> = Vec::new();
        for sid in consuming {
            if let State::Range { ranges, next: n } = &self.nfa.states[sid as usize]
                && in_ranges(ranges, c)
                && self.set.insert(*n)
            {
                next.push(*n);
            }
        }
        if next.is_empty() {
            self.trans[cur as usize * self.stride + class] = DEAD | flag;
            return Ok((DEAD | flag, cur));
        }
        let key: Key = (self.ctx_of(Some(c)), next.into_boxed_slice());
        let mut cur = cur;
        if !self.map.contains_key(&key) && self.keys.len() >= self.max_states {
            if self.min_bytes_per_state > 0
                && self.flushes >= 3
                && *since_flush < self.min_bytes_per_state * self.max_states
            {
                return Err(GaveUp { at });
            }
            let cur_key = self.keys[cur as usize].clone();
            self.flush();
            *since_flush = 0;
            cur = self.intern(cur_key);
        }
        let id = self.intern(key);
        self.trans[cur as usize * self.stride + class] = id | flag;
        Ok((id | flag, cur))
    }

    #[inline]
    fn step(&mut self, cur: &mut u32, class: usize, at: usize, since_flush: &mut usize) -> Result<u32, GaveUp> {
        let e = self.trans[*cur as usize * self.stride + class];
        if e != UNKNOWN {
            return Ok(e);
        }
        let (e, renumbered) = self.compute(*cur, class, at, since_flush)?;
        *cur = renumbered;
        Ok(e)
    }

    /// Leftmost-first forward search from `start`: the end of the match.
    pub fn find_fwd(
        &mut self,
        hay: &str,
        start: usize,
        anchored: bool,
        pf: Option<&Prefilter>,
    ) -> Result<Option<usize>, GaveUp> {
        let bytes = hay.as_bytes();
        let eoi = self.stride - 1;
        let mut at = start;
        let mut since_flush = 0usize;
        let ctx = self.ctx_of(hay[..start].chars().next_back());
        let mut cur = self.start(ctx, anchored);
        let mut last = None;
        let use_pf = pf.is_some() && !anchored;
        while at < bytes.len() {
            if use_pf && last.is_none() && self.is_unanchored_start(cur) {
                match pf.unwrap().find(hay, at) {
                    Some(p) if p > at => {
                        at = p;
                        let ctx = self.ctx_of(hay[..at].chars().next_back());
                        cur = self.start(ctx, false);
                    }
                    Some(_) => {}
                    None => return Ok(None),
                }
            }
            let b = bytes[at];
            let (class, len) = if b < 0x80 {
                (self.classes.class(b as char) as usize, 1)
            } else {
                let c = hay[at..].chars().next().unwrap();
                (self.classes.class(c) as usize, c.len_utf8())
            };
            let e = self.step(&mut cur, class, at, &mut since_flush)?;
            if e & MATCH_BIT != 0 {
                last = Some(at);
            }
            if e & ID_MASK == DEAD {
                return Ok(last);
            }
            cur = e & ID_MASK;
            at += len;
            since_flush += len;
        }
        let e = self.step(&mut cur, eoi, at, &mut since_flush)?;
        if e & MATCH_BIT != 0 {
            last = Some(at);
        }
        Ok(last)
    }

    /// Longest anchored search leftwards from `end`, not crossing `min_start`
    /// (text before it is still context). Used with a reversed NFA.
    pub fn find_rev(&mut self, hay: &str, end: usize, min_start: usize) -> Result<Option<usize>, GaveUp> {
        let eoi = self.stride - 1;
        let mut at = end;
        let mut since_flush = 0usize;
        let ctx = self.ctx_of(hay[end..].chars().next());
        let mut cur = self.start(ctx, true);
        let mut last = None;
        loop {
            let prev = hay[..at].chars().next_back();
            let class = prev.map_or(eoi, |c| self.classes.class(c) as usize);
            let e = self.step(&mut cur, class, at, &mut since_flush)?;
            if e & MATCH_BIT != 0 {
                last = Some(at);
            }
            if at == min_start || e & ID_MASK == DEAD {
                return Ok(last);
            }
            cur = e & ID_MASK;
            let len = prev.unwrap().len_utf8();
            at -= len;
            since_flush += len;
        }
    }
}
