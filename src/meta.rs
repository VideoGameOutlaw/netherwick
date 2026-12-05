//! The meta engine: compiles every engine a pattern qualifies for and picks
//! a strategy per search. The choice and its reason are inspectable.

use crate::backtrack::Backtracker;
use crate::dfa::{LazyDfa, Mode};
use crate::hir::Hir;
use crate::literal;
use crate::nfa::Nfa;
use crate::onepass::OnePass;
use crate::parse::{self, Error};
use crate::pikevm::PikeVm;
use crate::prefilter::Prefilter;
use crate::reference::{Reference, Timeout};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

pub type Caps = Vec<Option<usize>>;

pub const DEFAULT_CACHE_BYTES: usize = 2 << 20;

/// Which matcher to run; `Meta` is the normal choice, the rest exist so the
/// engines can be compared against each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    Meta,
    PikeVm,
    /// Panics if the haystack is longer than the visited-set budget allows.
    Backtrack,
    /// The lazy DFA pair for match bounds, then the backtracker or Pike VM for
    /// groups. Panics if the DFA gives up (the meta engine falls back instead).
    LazyDfa,
    /// One-pass DFA tried at each start position (None if not one-pass).
    OnePass,
    /// Literal search alone (None unless the pattern is a literal set).
    Literals,
}

pub const ALL_ENGINES: [Engine; 6] = [
    Engine::Meta,
    Engine::PikeVm,
    Engine::Backtrack,
    Engine::LazyDfa,
    Engine::OnePass,
    Engine::Literals,
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Strategy {
    /// The pattern is a finite set of literals: Aho–Corasick or memmem finds matches.
    Literals,
    /// Lazy DFA forward and reverse for bounds, then a capture engine if needed.
    Core,
}

pub struct Options {
    pub cache_bytes: usize,
    /// Force a tiny DFA cache (number of states), for testing flushes.
    pub max_dfa_states: Option<usize>,
    /// The DFA gives up (and the Pike VM takes over) when, after three
    /// flushes, a flush comes after fewer than this many bytes per cached
    /// state. Zero means never give up.
    pub min_bytes_per_state: usize,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            cache_bytes: DEFAULT_CACHE_BYTES,
            max_dfa_states: None,
            min_bytes_per_state: 10,
        }
    }
}

/// One forward and one reverse lazy DFA cache. A search checks a pair out
/// of the regex's pool and returns it afterwards, so threads searching with
/// one `Regex` at once each get their own pair (cloned from a pristine one).
#[derive(Clone)]
struct Dfas {
    fwd: LazyDfa,
    rev: LazyDfa,
}

pub struct Regex {
    pattern: String,
    hir: Hir,
    groups: u32,
    names: Vec<Option<String>>,
    nfa: Nfa,
    onepass: Result<OnePass, String>,
    prefilter: Option<Prefilter>,
    literals: Option<Vec<String>>,
    strategy: Strategy,
    anchored_start: bool,
    fresh: Dfas,
    pool: Mutex<Vec<Dfas>>,
    gave_up: AtomicUsize,
}

impl Regex {
    pub fn new(pattern: &str) -> Result<Regex, Error> {
        Regex::with_options(pattern, Options::default())
    }

    pub fn with_options(pattern: &str, opts: Options) -> Result<Regex, Error> {
        let parsed = parse::parse(pattern)?;
        let too_big = || Error {
            message: format!("compiled program exceeds {} NFA states", crate::nfa::MAX_STATES),
            start: 0,
            end: pattern.len(),
            pattern: pattern.to_string(),
        };
        let hir = parsed.hir;
        let nfa = Nfa::compile(&hir, parsed.groups, true).map_err(|_| too_big())?;
        let fwd_nfa = Nfa::compile(&hir, parsed.groups, false).map_err(|_| too_big())?;
        let rev_nfa = Nfa::compile(&hir.reversed(), parsed.groups, false).map_err(|_| too_big())?;
        let onepass = OnePass::build(&nfa);
        let seq = literal::prefixes(&hir);
        let prefilter = seq.as_ref().and_then(Prefilter::new);
        let literals = match &seq {
            Some(s) if s.exact && s.usable_as_prefilter() && !hir.has_capture() && !hir.has_look() => {
                Some(s.lits.clone())
            }
            _ => None,
        };
        let strategy = if literals.is_some() {
            Strategy::Literals
        } else {
            Strategy::Core
        };
        let mut fwd = LazyDfa::new(fwd_nfa, Mode::LeftmostFirst, opts.cache_bytes);
        let mut rev = LazyDfa::new(rev_nfa, Mode::Longest, opts.cache_bytes);
        if let Some(n) = opts.max_dfa_states {
            fwd.set_max_states(n);
            rev.set_max_states(n);
        }
        fwd.min_bytes_per_state = opts.min_bytes_per_state;
        rev.min_bytes_per_state = opts.min_bytes_per_state;
        Ok(Regex {
            pattern: pattern.to_string(),
            anchored_start: hir.is_start_anchored(),
            hir,
            groups: parsed.groups,
            names: parsed.names,
            nfa,
            onepass,
            prefilter,
            literals,
            strategy,
            fresh: Dfas { fwd, rev },
            pool: Mutex::new(Vec::new()),
            gave_up: AtomicUsize::new(0),
        })
    }

    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    pub fn hir(&self) -> &Hir {
        &self.hir
    }

    pub fn nfa(&self) -> &Nfa {
        &self.nfa
    }

    /// Number of groups including the implicit group 0.
    pub fn groups(&self) -> usize {
        self.groups as usize
    }

    pub fn group_names(&self) -> &[Option<String>] {
        &self.names
    }

    pub fn is_one_pass(&self) -> bool {
        self.onepass.is_ok()
    }

    pub fn strategy(&self) -> &Strategy {
        &self.strategy
    }

    /// DFA statistics: (forward states built, reverse states built, cache
    /// flushes, give-ups), summed over the caches not in use right now.
    pub fn dfa_stats(&self) -> (usize, usize, usize, usize) {
        let pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
        let sum = |f: fn(&Dfas) -> usize| pool.iter().map(f).sum::<usize>();
        (
            sum(|d| d.fwd.built),
            sum(|d| d.rev.built),
            sum(|d| d.fwd.flushes + d.rev.flushes),
            self.gave_up.load(Ordering::Relaxed),
        )
    }

    /// Runs `f` with a DFA cache pair of its own.
    fn with_dfas<R>(&self, f: impl FnOnce(&mut Dfas) -> R) -> R {
        let taken = self.pool.lock().unwrap_or_else(|e| e.into_inner()).pop();
        let mut d = taken.unwrap_or_else(|| self.fresh.clone());
        let r = f(&mut d);
        self.pool.lock().unwrap_or_else(|e| e.into_inner()).push(d);
        r
    }

    /// A human-readable account of which engines run and why.
    pub fn reason(&self) -> String {
        let pf = self.prefilter.as_ref().map_or("none".to_string(), Prefilter::describe);
        match self.strategy {
            Strategy::Literals => format!(
                "literals: the pattern is exactly {} literal string(s), so {} finds every match without running a regex engine",
                self.literals.as_ref().unwrap().len(),
                pf
            ),
            Strategy::Core => {
                let d = &self.fresh;
                let caps = match &self.onepass {
                    Ok(op) => format!("one-pass DFA ({} states)", op.states()),
                    Err(why) => format!(
                        "bounded backtracker for spans up to {} bytes, else Pike VM (not one-pass: {why})",
                        Backtracker::new(&self.nfa).max_span()
                    ),
                };
                format!(
                    "core: lazy DFA forward (leftmost-first, {} char classes, cache {} states) finds the end, \
                     reverse lazy DFA (longest) finds the start; captures by {caps}; prefilter: {pf}{}; \
                     falls back to the Pike VM if the DFA cache thrashes",
                    d.fwd.classes.len(),
                    d.fwd.max_states(),
                    if self.anchored_start { "; anchored at start" } else { "" }
                )
            }
        }
    }

    pub fn is_match(&self, hay: &str) -> bool {
        self.find_at(hay, 0).is_some()
    }

    pub fn find(&self, hay: &str) -> Option<(usize, usize)> {
        self.find_at(hay, 0)
    }

    /// The first match starting at or after byte offset `start`; text before
    /// it is still context for `^`, `\b` and the like. Panics if `start` is
    /// not on a character boundary.
    pub fn find_at(&self, hay: &str, start: usize) -> Option<(usize, usize)> {
        self.search(Engine::Meta, hay, start, false)
            .map(|c| (c[0].unwrap(), c[1].unwrap()))
    }

    pub fn captures(&self, hay: &str) -> Option<Caps> {
        self.search(Engine::Meta, hay, 0, true)
    }

    pub fn find_iter(&self, hay: &str) -> Vec<(usize, usize)> {
        self.iter_with(Engine::Meta, hay, false)
            .into_iter()
            .map(|c| (c[0].unwrap(), c[1].unwrap()))
            .collect()
    }

    pub fn captures_iter(&self, hay: &str) -> Vec<Caps> {
        self.iter_with(Engine::Meta, hay, true)
    }

    /// All non-overlapping matches. After an empty match the next search
    /// starts one character later.
    pub fn iter_with(&self, engine: Engine, hay: &str, groups: bool) -> Vec<Caps> {
        let mut out = Vec::new();
        let mut at = 0;
        while at <= hay.len() {
            let Some(c) = self.search(engine, hay, at, groups) else {
                break;
            };
            let (s, e) = (c[0].unwrap(), c[1].unwrap());
            out.push(c);
            at = if e > s {
                e
            } else {
                e + hay[e..].chars().next().map_or(1, char::len_utf8)
            };
        }
        out
    }

    /// Runs one engine. With `groups` off only slots 0 and 1 are meaningful.
    /// Panics if `start` is not on a character boundary of `hay`.
    pub fn search(&self, engine: Engine, hay: &str, start: usize, groups: bool) -> Option<Caps> {
        assert!(
            hay.is_char_boundary(start),
            "search start {start} is not on a character boundary"
        );
        let mut slots: Caps = vec![None; self.nfa.slots];
        let found = match engine {
            Engine::Meta => return self.meta(hay, start, groups),
            Engine::PikeVm => PikeVm::new(&self.nfa).search(hay, start, false, &mut slots),
            Engine::Backtrack => Backtracker::new(&self.nfa)
                .search(hay, start, hay.len(), false, &mut slots)
                .expect("haystack too long"),
            Engine::LazyDfa => {
                let (s, e) = self.dfa_bounds(hay, start).expect("DFA gave up")?;
                return self.groups_in(hay, s, e, groups, false);
            }
            Engine::OnePass => {
                let op = self.onepass.as_ref().ok()?;
                let mut at = start;
                loop {
                    if op.search(hay, at, &mut slots) {
                        break true;
                    }
                    match hay[at..].chars().next() {
                        Some(c) => at += c.len_utf8(),
                        None => break false,
                    }
                }
            }
            Engine::Literals => {
                let (s, e) = self.literal_find(hay, start)?;
                slots[0] = Some(s);
                slots[1] = Some(e);
                true
            }
        };
        found.then_some(slots)
    }

    /// The reference backtracker, with a step budget.
    pub fn reference(&self, hay: &str, start: usize, budget: u64) -> Result<Option<Caps>, Timeout> {
        Reference::new(&self.hir, self.groups, budget).search(hay, start)
    }

    fn literal_find(&self, hay: &str, start: usize) -> Option<(usize, usize)> {
        let lits = self.literals.as_ref()?;
        let s = self.prefilter.as_ref()?.find(hay, start)?;
        let rest = &hay.as_bytes()[s..];
        let lit = lits.iter().find(|l| rest.starts_with(l.as_bytes()))?;
        Some((s, s + lit.len()))
    }

    /// Match bounds from the forward and reverse lazy DFAs.
    fn dfa_bounds(&self, hay: &str, start: usize) -> Result<Option<(usize, usize)>, crate::dfa::GaveUp> {
        let anchored = self.anchored_start;
        if anchored && start > 0 {
            return Ok(None);
        }
        self.with_dfas(|d| {
            let Some(end) = d.fwd.find_fwd(hay, start, anchored, self.prefilter.as_ref())? else {
                return Ok(None);
            };
            let s = d
                .rev
                .find_rev(hay, end, start)?
                .expect("reverse DFA must find the start of a forward match");
            Ok(Some((s, end)))
        })
    }

    /// Resolves groups for a match known to span `s..e`.
    fn groups_in(&self, hay: &str, s: usize, e: usize, groups: bool, allow_onepass: bool) -> Option<Caps> {
        let mut slots: Caps = vec![None; self.nfa.slots];
        if !groups || self.groups == 1 {
            slots[0] = Some(s);
            slots[1] = Some(e);
            return Some(slots);
        }
        if allow_onepass && let Ok(op) = &self.onepass {
            assert!(op.search(hay, s, &mut slots));
            return Some(slots);
        }
        let mut bt = Backtracker::new(&self.nfa);
        if let Some(found) = bt.search(hay, s, e, true, &mut slots) {
            assert!(found);
            return Some(slots);
        }
        assert!(PikeVm::new(&self.nfa).search(hay, s, true, &mut slots));
        Some(slots)
    }

    fn meta(&self, hay: &str, start: usize, groups: bool) -> Option<Caps> {
        if self.strategy == Strategy::Literals {
            let (s, e) = self.literal_find(hay, start)?;
            return Some(vec![Some(s), Some(e)]);
        }
        match self.dfa_bounds(hay, start) {
            Ok(Some((s, e))) => self.groups_in(hay, s, e, groups, true),
            Ok(None) => None,
            Err(_) => {
                self.gave_up.fetch_add(1, Ordering::Relaxed);
                let mut slots: Caps = vec![None; self.nfa.slots];
                PikeVm::new(&self.nfa)
                    .search(hay, start, false, &mut slots)
                    .then_some(slots)
            }
        }
    }
}
