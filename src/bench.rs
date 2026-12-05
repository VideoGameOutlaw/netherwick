//! Benchmarks on generated corpora. Numbers come only from running this code.

use crate::fuzz::Rng;
use crate::meta::{Engine, Regex};
use std::time::Instant;

const WORDS: &[&str] = &[
    "the", "of", "and", "lantern", "harbor", "meadow", "quietly", "running", "stone", "river", "café", "naïve",
    "north", "window", "keeper", "salt", "copper", "walking", "bridge", "evening", "a", "in", "to", "was",
];

pub fn prose(bytes: usize, seed: u64) -> String {
    let mut rng = Rng::new(seed);
    let mut s = String::with_capacity(bytes + 16);
    while s.len() < bytes {
        let w = rng.pick(WORDS);
        s.push_str(w);
        let p = rng.below(20);
        s.push_str(match p {
            0 => ". ",
            1 => ", ",
            2 => "\n",
            _ => " ",
        });
    }
    s
}

pub fn dna(bytes: usize, seed: u64) -> String {
    let mut rng = Rng::new(seed);
    (0..bytes)
        .map(|_| ['A', 'C', 'G', 'T'][rng.below(4) as usize])
        .collect()
}

pub fn log(bytes: usize, seed: u64) -> String {
    let mut rng = Rng::new(seed);
    let mut s = String::with_capacity(bytes + 128);
    let users = ["ana", "bo", "chen", "dara", "eli"];
    let levels = ["INFO", "INFO", "INFO", "WARN", "ERROR"];
    while s.len() < bytes {
        let day = 1 + rng.below(28);
        let hour = rng.below(24);
        let min = rng.below(60);
        let level = rng.pick(&levels);
        let user = rng.pick(&users);
        let id = rng.below(100_000);
        s.push_str(&format!(
            "2026-11-{day:02} {hour:02}:{min:02} {level} user={user} id={id} mail={user}@example.com\n"
        ));
    }
    s
}

pub struct Row {
    pub name: &'static str,
    pub pattern: &'static str,
    pub corpus: &'static str,
    pub matches: usize,
    pub meta_mbs: f64,
    pub pike_mbs: f64,
    pub reference_mbs: Option<f64>,
    pub reason: String,
}

fn time<F: FnMut() -> usize>(reps: usize, mut f: F) -> (usize, f64) {
    let mut best = f64::MAX;
    let mut n = 0;
    for _ in 0..reps {
        let t = Instant::now();
        n = f();
        best = best.min(t.elapsed().as_secs_f64());
    }
    (n, best)
}

/// Runs the standard suite on corpora of `size` bytes.
pub fn run(size: usize) -> Vec<Row> {
    let prose = prose(size, 7);
    let dna = dna(size, 8);
    let log = log(size, 9);
    let cases: [(&str, &str, &str, &str); 8] = [
        ("literal", "lantern", "prose", &prose),
        ("literal set", "lantern|harbor|meadow|bridge", "prose", &prose),
        ("case-insensitive", "(?i)harbor", "prose", &prose),
        ("word suffix", "\\b\\w+ing\\b", "prose", &prose),
        ("unicode class", "\\p{L}+ï\\p{L}+", "prose", &prose),
        ("dna motif", "AC[GT]{3}TT", "dna", &dna),
        (
            "date captures",
            "(\\d{4})-(\\d\\d)-(\\d\\d) (\\d\\d):(\\d\\d)",
            "log",
            &log,
        ),
        ("email", "[a-z]+@[a-z]+\\.com", "log", &log),
    ];
    let mut rows = Vec::new();
    for (name, pattern, corpus, hay) in cases {
        let re = Regex::new(pattern).unwrap();
        let caps = name.contains("captures");
        let mb = hay.len() as f64 / 1e6;
        let (matches, t_meta) = time(3, || re.iter_with(Engine::Meta, hay, caps).len());
        let (pm, t_pike) = time(1, || re.iter_with(Engine::PikeVm, hay, caps).len());
        assert_eq!(pm, matches, "Pike VM and meta disagree on {name}");
        // The reference gets a 64 KiB slice and a step budget; it may not finish.
        let cut = hay
            .char_indices()
            .map(|(i, _)| i)
            .take_while(|&i| i <= 65_536)
            .last()
            .unwrap_or(0);
        let slice = &hay[..cut];
        let t = Instant::now();
        let mut at = 0;
        let mut ok = true;
        while at <= slice.len() {
            match re.reference(slice, at, 50_000_000) {
                Ok(Some(c)) => {
                    let (s, e) = (c[0].unwrap(), c[1].unwrap());
                    at = if e > s {
                        e
                    } else {
                        e + slice[e..].chars().next().map_or(1, char::len_utf8)
                    };
                }
                Ok(None) => break,
                Err(_) => {
                    ok = false;
                    break;
                }
            }
        }
        let reference_mbs = ok.then(|| slice.len() as f64 / 1e6 / t.elapsed().as_secs_f64());
        rows.push(Row {
            name,
            pattern,
            corpus,
            matches,
            meta_mbs: mb / t_meta,
            pike_mbs: mb / t_pike,
            reference_mbs,
            reason: re.reason(),
        });
    }
    rows
}

pub struct RedosRow {
    pub n: usize,
    pub meta_us: f64,
    /// None: not run; Some(None): gave up after the step budget.
    pub reference_steps: Option<Option<u64>>,
}

/// `(a+)+$` against "a"×n + "b": linear for the automata, exponential for backtracking.
pub fn redos(ns: &[usize]) -> Vec<RedosRow> {
    let re = Regex::new("(a+)+$").unwrap();
    ns.iter()
        .map(|&n| {
            let hay = "a".repeat(n) + "b";
            let (_, t) = time(3, || re.captures(&hay).is_some() as usize);
            // The reference recurses once per character, so it only runs on short inputs.
            let steps = (n <= 64).then(|| {
                let r = crate::reference::Reference::new(re.hir(), re.groups() as u32, 20_000_000);
                r.search(&hay, 0).ok().map(|_| r.steps())
            });
            RedosRow {
                n,
                meta_us: t * 1e6,
                reference_steps: steps,
            }
        })
        .collect()
}
