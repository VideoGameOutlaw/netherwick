//! The Pike VM: a breadth-first simulation of the NFA that carries capture
//! slots per thread. Threads are kept in priority order, and once a thread
//! reaches Match every lower-priority thread is dropped, which gives
//! leftmost-first (Perl-like) semantics in O(states × haystack) time.

use crate::nfa::{Nfa, State, StateId, in_ranges, look_at};

#[derive(Clone)]
pub struct SparseSet {
    dense: Vec<StateId>,
    sparse: Vec<u32>,
}

impl SparseSet {
    pub fn new(n: usize) -> SparseSet {
        SparseSet {
            dense: Vec::with_capacity(n),
            sparse: vec![0; n],
        }
    }

    #[inline]
    pub fn contains(&self, id: StateId) -> bool {
        let i = self.sparse[id as usize] as usize;
        i < self.dense.len() && self.dense[i] == id
    }

    #[inline]
    pub fn insert(&mut self, id: StateId) -> bool {
        if self.contains(id) {
            return false;
        }
        self.sparse[id as usize] = self.dense.len() as u32;
        self.dense.push(id);
        true
    }

    pub fn clear(&mut self) {
        self.dense.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.dense.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = StateId> + '_ {
        self.dense.iter().copied()
    }
}

struct Threads {
    set: SparseSet,
    slots: Vec<Option<usize>>,
}

enum Frame {
    Explore(StateId),
    Restore(usize, Option<usize>),
}

/// One row of a recorded run, for the browser page.
#[derive(Clone, Debug)]
pub struct TraceStep {
    pub at: usize,
    /// Character- and Match-states alive at `at`, in priority order.
    pub threads: Vec<StateId>,
    /// The best match known after this step's threads ran.
    pub matched: Option<(usize, usize)>,
}

pub struct PikeVm<'n> {
    nfa: &'n Nfa,
    clist: Threads,
    nlist: Threads,
    stack: Vec<Frame>,
    scratch: Vec<Option<usize>>,
}

impl<'n> PikeVm<'n> {
    pub fn new(nfa: &'n Nfa) -> PikeVm<'n> {
        let n = nfa.states.len();
        let ns = nfa.slots.max(2);
        let threads = || Threads {
            set: SparseSet::new(n),
            slots: vec![None; n * ns],
        };
        PikeVm {
            nfa,
            clist: threads(),
            nlist: threads(),
            stack: Vec::new(),
            scratch: vec![None; ns],
        }
    }

    /// Searches `hay[start..]` (earlier text is context for assertions).
    /// Fills `slots` and returns true on a match.
    pub fn search(&mut self, hay: &str, start: usize, anchored: bool, slots: &mut [Option<usize>]) -> bool {
        self.run(hay, start, anchored, slots, None)
    }

    pub fn trace(&mut self, hay: &str, limit: usize) -> Vec<TraceStep> {
        let mut out = Vec::new();
        let mut slots = vec![None; self.nfa.slots.max(2)];
        self.run(hay, 0, false, &mut slots, Some((&mut out, limit)));
        out
    }

    fn run(
        &mut self,
        hay: &str,
        start: usize,
        anchored: bool,
        slots: &mut [Option<usize>],
        mut trace: Option<(&mut Vec<TraceStep>, usize)>,
    ) -> bool {
        let ns = self.nfa.slots.max(2);
        self.clist.set.clear();
        let mut matched = false;
        let mut at = start;
        let mut best: Option<(usize, usize)> = None;
        loop {
            if !matched && (!anchored || at == start) {
                self.scratch.iter_mut().for_each(|s| *s = None);
                let sid = self.nfa.start_anchored;
                Self::add(
                    self.nfa,
                    &mut self.clist,
                    &mut self.stack,
                    &mut self.scratch,
                    ns,
                    sid,
                    hay,
                    at,
                );
            }
            if self.clist.set.is_empty() {
                break;
            }
            let ch = hay[at..].chars().next();
            if let Some((rows, limit)) = trace.as_mut()
                && rows.len() < *limit
            {
                let threads = self
                    .clist
                    .set
                    .iter()
                    .filter(|&s| matches!(self.nfa.states[s as usize], State::Range { .. } | State::Match))
                    .collect();
                rows.push(TraceStep {
                    at,
                    threads,
                    matched: best,
                });
            }
            self.nlist.set.clear();
            let next_at = at + ch.map_or(0, char::len_utf8);
            for i in 0..self.clist.set.dense.len() {
                let sid = self.clist.set.dense[i];
                let base = sid as usize * ns;
                match &self.nfa.states[sid as usize] {
                    State::Match => {
                        slots.copy_from_slice(&self.clist.slots[base..base + slots.len()]);
                        best = slots[0].zip(slots[1]);
                        matched = true;
                        // Leftmost-first: everything after this thread has lower priority.
                        break;
                    }
                    State::Range { ranges, next } => {
                        if let Some(c) = ch
                            && in_ranges(ranges, c)
                        {
                            self.scratch.copy_from_slice(&self.clist.slots[base..base + ns]);
                            let next = *next;
                            Self::add(
                                self.nfa,
                                &mut self.nlist,
                                &mut self.stack,
                                &mut self.scratch,
                                ns,
                                next,
                                hay,
                                next_at,
                            );
                        }
                    }
                    _ => {}
                }
            }
            if let Some((rows, _)) = trace.as_mut()
                && let Some(row) = rows.last_mut()
                && row.at == at
            {
                row.matched = best;
            }
            if ch.is_none() {
                break;
            }
            std::mem::swap(&mut self.clist, &mut self.nlist);
            at = next_at;
        }
        if let Some((rows, limit)) = trace.as_mut()
            && rows.len() < *limit
        {
            rows.push(TraceStep {
                at,
                threads: Vec::new(),
                matched: best,
            });
        }
        matched
    }

    /// Adds `sid` and its epsilon closure at `at` to `list`, in priority order.
    #[allow(clippy::too_many_arguments)]
    fn add(
        nfa: &Nfa,
        list: &mut Threads,
        stack: &mut Vec<Frame>,
        scratch: &mut [Option<usize>],
        ns: usize,
        sid: StateId,
        hay: &str,
        at: usize,
    ) {
        stack.push(Frame::Explore(sid));
        while let Some(frame) = stack.pop() {
            let sid = match frame {
                Frame::Restore(slot, old) => {
                    scratch[slot] = old;
                    continue;
                }
                Frame::Explore(sid) => sid,
            };
            if !list.set.insert(sid) {
                continue;
            }
            match &nfa.states[sid as usize] {
                State::Union { alts } => {
                    for &a in alts.iter().rev() {
                        stack.push(Frame::Explore(a));
                    }
                }
                State::Save { slot, next } => {
                    let slot = *slot as usize;
                    if slot < scratch.len() {
                        stack.push(Frame::Restore(slot, scratch[slot]));
                        scratch[slot] = Some(at);
                    }
                    stack.push(Frame::Explore(*next));
                }
                State::Look { look, next } => {
                    if look_at(*look, hay, at) {
                        stack.push(Frame::Explore(*next));
                    }
                }
                State::Range { .. } | State::Match => {
                    let base = sid as usize * ns;
                    list.slots[base..base + ns].copy_from_slice(scratch);
                }
                State::Fail => {}
            }
        }
    }
}
