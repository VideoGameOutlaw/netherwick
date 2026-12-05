//! One `Regex` shared by several threads: each search checks a DFA cache
//! pair out of a pool, so results match a single-threaded run.

use netherwick::{Options, Regex};
use std::sync::Barrier;

#[test]
fn regex_is_send_and_sync() {
    fn assert_sync<T: Send + Sync>() {}
    assert_sync::<Regex>();
}

#[test]
fn shared_regex_gives_the_same_results_on_every_thread() {
    let pats = [r"\b(\w+)ing\b", r"(?i)(ß|k)+[^a]", r"(a|ab)(c|bcd)(d*)"];
    let hays: Vec<String> = (0..8).map(|t| "sing ßKK abcd ringing Ka ".repeat(50 + t * 7)).collect();
    for p in pats {
        for tiny in [false, true] {
            let opts = Options {
                max_dfa_states: tiny.then_some(3),
                min_bytes_per_state: 0,
                ..Options::default()
            };
            let re = Regex::with_options(p, opts).unwrap();
            let single = Regex::new(p).unwrap();
            let want: Vec<_> = hays.iter().map(|h| single.captures_iter(h)).collect();
            let barrier = Barrier::new(hays.len());
            std::thread::scope(|s| {
                let handles: Vec<_> = hays
                    .iter()
                    .map(|h| {
                        let (re, barrier) = (&re, &barrier);
                        s.spawn(move || {
                            barrier.wait();
                            (0..5).map(|_| re.captures_iter(h)).collect::<Vec<_>>()
                        })
                    })
                    .collect();
                for (h, w) in handles.into_iter().zip(&want) {
                    for got in h.join().unwrap() {
                        assert_eq!(&got, w, "pattern {p}");
                    }
                }
            });
        }
    }
}
