//! Differential fuzzing: random patterns and haystacks, every engine compared
//! with every other one and with the reference backtracker.

use crate::meta::{Caps, Engine, Options, Regex, Strategy};

/// SplitMix64: small, fast and identical on every platform.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }

    pub fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        let i = self.below(items.len() as u64) as usize;
        items[i]
    }
}

const ATOMS: &[&str] = &[
    "a",
    "b",
    "c",
    "é",
    "A",
    " ",
    "[ab]",
    "[^a]",
    "[a-c]",
    "\\w",
    "\\W",
    "\\s",
    ".",
    "(?s:.)",
    "[[:a]&&[^b]]",
    "\\d",
    "(?i:a)",
    "(?i:é)",
    "(?i:s)",
    "(?i:k)",
    "(?i:ß)",
    "(?i:σ)",
    "(?i:ṡ)",
    "(?i:[^k])",
    "(?i:[\\w--[sk]])",
    "[^[^a]&&[^b]]",
    "(?i:[^\\W&&[^a]])",
];
const LOOKS: &[&str] = &["^", "$", "\\b", "\\B", "\\A", "\\z", "(?m:^)", "(?m:$)"];
const QUANTS: &[&str] = &["*", "+", "?", "{2}", "{0,2}", "{1,3}", "{2,}", "{0,1}"];

/// A random pattern of bounded size.
pub fn random_pattern(rng: &mut Rng, depth: u32) -> String {
    let roll = rng.below(100);
    if depth == 0 || roll < 30 {
        if rng.below(8) == 0 {
            return rng.pick(LOOKS).to_string();
        }
        return rng.pick(ATOMS).to_string();
    }
    match roll {
        30..=54 => {
            let n = 2 + rng.below(2);
            (0..n).map(|_| random_pattern(rng, depth - 1)).collect()
        }
        55..=69 => {
            let a = random_pattern(rng, depth - 1);
            let b = random_pattern(rng, depth - 1);
            format!("{a}|{b}")
        }
        70..=89 => {
            let inner = random_pattern(rng, depth - 1);
            let kind = rng.below(3);
            let q = rng.pick(QUANTS);
            let lazy = if rng.below(3) == 0 { "?" } else { "" };
            match kind {
                0 => format!("({inner}){q}{lazy}"),
                1 => format!("(?:{inner}){q}{lazy}"),
                _ => format!("({inner})"),
            }
        }
        _ => {
            let inner = random_pattern(rng, depth - 1);
            format!("(?:{inner})")
        }
    }
}

pub fn random_haystack(rng: &mut Rng) -> String {
    const CHARS: &[&str] = &[
        "a", "b", "c", "A", "é", " ", "\n", "a", "b", "s", "ſ", "k", "\u{212A}", "ß", "ẞ", "σ", "ς", "ẛ",
    ];
    let n = rng.below(12);
    (0..n).map(|_| rng.pick(CHARS)).collect()
}

#[derive(Default, Debug)]
pub struct Report {
    pub cases: usize,
    pub skipped: usize,
    pub one_pass: usize,
    pub literal: usize,
    pub failures: Vec<String>,
}

/// Reference iteration with the same empty-match rule as `Regex::iter_with`.
fn reference_iter(re: &Regex, hay: &str, budget: u64) -> Option<Vec<Caps>> {
    let mut out = Vec::new();
    let mut at = 0;
    while at <= hay.len() {
        let Some(c) = re.reference(hay, at, budget).ok()? else {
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
    Some(out)
}

/// Compares every engine on one pattern and haystack; returns a description of any mismatch.
pub fn check_case(pattern: &str, hay: &str) -> Result<bool, String> {
    let Ok(re) = Regex::new(pattern) else { return Ok(false) };
    let Some(want) = reference_iter(&re, hay, 200_000) else {
        return Ok(false);
    };
    let tiny = Regex::with_options(
        pattern,
        Options {
            max_dfa_states: Some(2),
            min_bytes_per_state: 0,
            ..Options::default()
        },
    )
    .unwrap();
    // A cache that flushes constantly and gives up after three flushes, so
    // the Pike VM fallback runs mid-iteration.
    let gives_up = Regex::with_options(
        pattern,
        Options {
            max_dfa_states: Some(2),
            min_bytes_per_state: 1 << 20,
            ..Options::default()
        },
    )
    .unwrap();
    let mut runs: Vec<(&str, Vec<Caps>)> = vec![
        ("pikevm", re.iter_with(Engine::PikeVm, hay, true)),
        ("backtrack", re.iter_with(Engine::Backtrack, hay, true)),
        ("lazydfa", re.iter_with(Engine::LazyDfa, hay, true)),
        ("meta", re.iter_with(Engine::Meta, hay, true)),
        ("meta-tiny-cache", tiny.iter_with(Engine::Meta, hay, true)),
        ("meta-gives-up", gives_up.iter_with(Engine::Meta, hay, true)),
    ];
    if re.is_one_pass() {
        runs.push(("onepass", re.iter_with(Engine::OnePass, hay, true)));
    }
    let spans = |v: &[Caps]| v.iter().map(|c| (c[0], c[1])).collect::<Vec<_>>();
    if *re.strategy() == Strategy::Literals {
        let lit = re.iter_with(Engine::Literals, hay, false);
        if spans(&lit) != spans(&want) {
            return Err(format!("literals: {:?} vs reference {:?}", spans(&lit), spans(&want)));
        }
    }
    for (name, got) in runs {
        if got != want {
            return Err(format!("{name}: {got:?}\n reference: {want:?}"));
        }
    }
    Ok(true)
}

pub fn run(seed: u64, iters: usize) -> Report {
    let mut rng = Rng::new(seed);
    let mut rep = Report::default();
    for _ in 0..iters {
        let depth = 1 + rng.below(4) as u32;
        let pattern = random_pattern(&mut rng, depth);
        let hay = random_haystack(&mut rng);
        rep.cases += 1;
        match check_case(&pattern, &hay) {
            Ok(true) => {
                let re = Regex::new(&pattern).unwrap();
                rep.one_pass += re.is_one_pass() as usize;
                rep.literal += (*re.strategy() == Strategy::Literals) as usize;
            }
            Ok(false) => rep.skipped += 1,
            Err(msg) => {
                if rep.failures.len() < 20 {
                    rep.failures
                        .push(format!("pattern {pattern:?} haystack {hay:?}\n {msg}"));
                }
            }
        }
    }
    rep
}
