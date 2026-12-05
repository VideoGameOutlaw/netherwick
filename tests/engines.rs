//! Known-answer tests run against every engine.

use netherwick::{ALL_ENGINES, Engine, Options, Regex};

/// Every engine that applies must return `want` (group spans) for the first match.
fn check(pat: &str, hay: &str, want: Option<&[Option<(usize, usize)>]>) {
    let re = Regex::new(pat).unwrap_or_else(|e| panic!("{e}"));
    let tiny = Regex::with_options(
        pat,
        Options {
            max_dfa_states: Some(3),
            min_bytes_per_state: 0,
            ..Options::default()
        },
    )
    .unwrap();
    let want: Option<Vec<Option<(usize, usize)>>> = want.map(|w| w.to_vec());
    let groups =
        |c: Vec<Option<usize>>| -> Vec<Option<(usize, usize)>> { c.chunks(2).map(|p| p[0].zip(p[1])).collect() };
    for engine in ALL_ENGINES {
        if engine == Engine::OnePass && !re.is_one_pass() {
            continue;
        }
        if engine == Engine::Literals && *re.strategy() != netherwick::Strategy::Literals {
            continue;
        }
        let groups_wanted = engine != Engine::Literals;
        let got = re.search(engine, hay, 0, groups_wanted).map(groups);
        let w = if groups_wanted {
            want.clone()
        } else {
            want.clone().map(|v| v[..1].to_vec())
        };
        assert_eq!(got, w, "engine {engine:?}, pattern {pat:?}, haystack {hay:?}");
    }
    let got = tiny.search(Engine::Meta, hay, 0, true).map(groups);
    assert_eq!(got, want, "tiny-cache meta, pattern {pat:?}, haystack {hay:?}");
    let reference = re.reference(hay, 0, 1_000_000).unwrap().map(groups);
    assert_eq!(reference, want, "reference, pattern {pat:?}");
}

fn s(a: usize, b: usize) -> Option<(usize, usize)> {
    Some((a, b))
}

#[test]
fn literals_and_classes() {
    check("abc", "xxabcxx", Some(&[s(2, 5)]));
    check("a.c", "a\nc abc", Some(&[s(4, 7)]));
    check("(?s)a.c", "a\nc", Some(&[s(0, 3)]));
    check("[^a-c]+", "abcdefa", Some(&[s(3, 6)]));
    check("[a-z&&[^aeiou]]+", "aebcdi", Some(&[s(2, 5)]));
    check("[\\w--\\d]+", "12ab3", Some(&[s(2, 4)]));
    check("\\p{Lu}\\p{Ll}+", "hello Wörld", Some(&[s(6, 12)]));
    check("\\d+", "x٣٤5", Some(&[s(1, 6)]));
    check("x", "yyy", None);
    check("[^\\x00-\\x{10FFFF}]", "abc", None);
}

#[test]
fn quantifiers() {
    check("a+?", "aaa", Some(&[s(0, 1)]));
    check("a+", "aaa", Some(&[s(0, 3)]));
    check("a{2,3}", "aaaa", Some(&[s(0, 3)]));
    check("a{2,3}?", "aaaa", Some(&[s(0, 2)]));
    check("a{2}", "a aa", Some(&[s(2, 4)]));
    check("a{2,}", "aaaaa", Some(&[s(0, 5)]));
    check("(a{1,3})(a*)", "aaaaa", Some(&[s(0, 5), s(0, 3), s(3, 5)]));
    check("(a|ab)(c|bcd)(d*)", "abcd", Some(&[s(0, 4), s(0, 1), s(1, 4), s(4, 4)]));
    // An empty iteration of an unbounded loop is a dead end, so the group stays unset.
    check("(a*)*", "b", Some(&[s(0, 0), None]));
    check("(a*)+", "b", Some(&[s(0, 0), s(0, 0)]));
    check("(a|b)*?c", "abc", Some(&[s(0, 3), s(1, 2)]));
    check("x*", "", Some(&[s(0, 0)]));
}

#[test]
fn anchors_and_boundaries() {
    check("^abc$", "abc", Some(&[s(0, 3)]));
    check("^abc$", "abc\n", None);
    check("(?m)^b$", "a\nb\nc", Some(&[s(2, 3)]));
    check("\\bfoo\\b", "afoo foo", Some(&[s(5, 8)]));
    check("foo\\b", "foo", Some(&[s(0, 3)]));
    check("\\Bo\\B", "foo", Some(&[s(1, 2)]));
    check("\\Bf", "foo", None);
    check("\\Bo", "foo", Some(&[s(1, 2)]));
    check("\\Aa|b\\z", "aab", Some(&[s(0, 1)]));
    check("b\\z", "abab", Some(&[s(3, 4)]));
    check("\\b", "  ", None);
    check("é\\b", "café", Some(&[s(3, 5)]));
}

#[test]
fn groups_and_names() {
    check(
        "(?P<y>\\d{4})-(?<m>\\d\\d)",
        "on 2026-12",
        Some(&[s(3, 10), s(3, 7), s(8, 10)]),
    );
    check("(?:ab)+(c)?", "ababd", Some(&[s(0, 4), None]));
    check("(a)|(b)", "b", Some(&[s(0, 1), None, s(0, 1)]));
    let re = Regex::new("(?P<y>\\d{4})-(?<m>\\d\\d)").unwrap();
    assert_eq!(re.group_names()[1].as_deref(), Some("y"));
    assert_eq!(re.group_names()[2].as_deref(), Some("m"));
}

#[test]
fn case_insensitive() {
    check("(?i)straße", "STRAßE", Some(&[s(0, 7)]));
    check("(?i)σ+", "Σσς", Some(&[s(0, 6)]));
    check("(?i)k", "\u{212A}", Some(&[s(0, 3)]));
    check("(?i)[a-z]+", "HeLLo", Some(&[s(0, 5)]));
    check("(?i)z", "Z", Some(&[s(0, 1)]));
    check("(?i)ǆ", "ǅ", Some(&[s(0, 2)]));
    check("a(?i:b)c", "aBc aBC", Some(&[s(0, 3)]));
    check("(?i)[^a]", "Aa", None);
    check("(?i)ā", "Ā", Some(&[s(0, 2)]));
}

#[test]
fn leftmost_first_not_longest() {
    check("a|ab", "ab", Some(&[s(0, 1)]));
    check("ab|a", "ab", Some(&[s(0, 2)]));
    check("(foo|foobar)", "foobar", Some(&[s(0, 3), s(0, 3)]));
    check("samwise|sam", "samwise", Some(&[s(0, 7)]));
}

#[test]
fn iteration_and_empty_matches() {
    let re = Regex::new("a*").unwrap();
    assert_eq!(re.find_iter("baaa"), vec![(0, 0), (1, 4), (4, 4)]);
    let re = Regex::new("").unwrap();
    assert_eq!(re.find_iter("é"), vec![(0, 0), (2, 2)]);
    let re = Regex::new("\\w+").unwrap();
    assert_eq!(re.find_iter("hi, wörld!"), vec![(0, 2), (4, 10)]);
    for engine in ALL_ENGINES {
        if engine == Engine::Literals {
            continue;
        }
        let re = Regex::new("\\b").unwrap();
        if engine == Engine::OnePass && !re.is_one_pass() {
            continue;
        }
        let v: Vec<_> = re
            .iter_with(engine, "ab cd", false)
            .iter()
            .map(|c| c[0].unwrap())
            .collect();
        assert_eq!(v, vec![0, 2, 3, 5], "{engine:?}");
    }
}

#[test]
fn strategies_are_chosen_and_explained() {
    let re = Regex::new("foo|bar|baz").unwrap();
    assert_eq!(*re.strategy(), netherwick::Strategy::Literals);
    assert!(re.reason().contains("Aho–Corasick"));
    assert_eq!(re.find_iter("a bar foo"), vec![(2, 5), (6, 9)]);
    let re = Regex::new("hello\\s+(\\w+)").unwrap();
    assert!(re.reason().contains("memmem for \"hello\""), "{}", re.reason());
    assert!(re.reason().contains("one-pass"), "{}", re.reason());
    let re = Regex::new("(a|ab)(c|bcd)").unwrap();
    assert!(!re.is_one_pass());
    assert!(re.reason().contains("not one-pass"));
}

#[test]
fn tiny_dfa_cache_flushes_but_stays_correct() {
    let hay = "xyz ".repeat(50) + "the quick brown fox";
    let opts = Options {
        max_dfa_states: Some(3),
        min_bytes_per_state: 0,
        ..Options::default()
    };
    let re = Regex::with_options("[a-z]+ [a-z]+ fox", opts).unwrap();
    assert_eq!(re.find(&hay), Some((204, 219)));
    let (_, _, flushes, gave_up) = re.dfa_stats();
    assert!(flushes >= 4, "flushes {flushes}");
    assert_eq!(gave_up, 0);
    let opts = Options {
        max_dfa_states: Some(2),
        min_bytes_per_state: 1000,
        ..Options::default()
    };
    let re = Regex::with_options("[a-z]+ [a-z]+ fox", opts).unwrap();
    let hay = "ab cd ef ".repeat(100) + "the quick brown fox";
    assert_eq!(re.find(&hay), Some((904, 919)));
    assert_eq!(
        re.dfa_stats().3,
        1,
        "should have fallen back to the Pike VM: {:?}",
        re.dfa_stats()
    );
}

#[test]
fn readme_example() {
    let re = Regex::new(r"(?P<y>\d{4})-(?P<m>\d\d)").unwrap();
    let caps = re.captures("due 2026-12").unwrap();
    assert_eq!((caps[2], caps[3]), (Some(4), Some(8)));
}
