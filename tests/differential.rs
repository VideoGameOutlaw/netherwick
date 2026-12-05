//! Differential fuzzing with fixed seeds: deterministic on every platform.

#[test]
fn engines_agree_with_each_other_and_the_reference() {
    let mut total = netherwick::fuzz::Report::default();
    for seed in 1..=4u64 {
        let rep = netherwick::fuzz::run(seed, 1500);
        total.cases += rep.cases;
        total.skipped += rep.skipped;
        total.one_pass += rep.one_pass;
        total.literal += rep.literal;
        total.failures.extend(rep.failures);
    }
    assert!(
        total.failures.is_empty(),
        "{} failures:\n{}",
        total.failures.len(),
        total.failures.join("\n\n")
    );
    assert!(total.skipped * 10 < total.cases, "too many skipped: {total:?}");
    assert!(total.one_pass > 100 && total.literal > 20, "{total:?}");
}

#[test]
fn hand_picked_tricky_cases() {
    let cases = [
        ("(a|ab)(c|bcd)(d*)", "abcd"),
        ("(a*)*b", "aaab"),
        ("(a*?)*?b", "aab"),
        ("(|a)+", "aa"),
        ("(|a){0,2}", "aa"),
        ("((a)|b)+", "ab"),
        ("(a?){2,}", "aa"),
        ("\\b(\\w+)\\b", "é ab"),
        ("(?m)^$", "a\n\nb\n"),
        ("(?i)(é|a)+", "ÉaA"),
        ("(?:a|b)*?b", "aab"),
        ("x*|y", "y"),
        ("$|a", "a"),
        ("\\B", "é a"),
    ];
    for (p, h) in cases {
        assert_eq!(netherwick::fuzz::check_case(p, h), Ok(true), "{p} on {h:?}");
    }
}
