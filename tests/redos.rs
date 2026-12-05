//! Linear-time behaviour on patterns that make backtrackers explode.

use netherwick::{Engine, Regex};

#[test]
fn nested_quantifier_is_linear_for_automata_and_exponential_for_reference() {
    let re = Regex::new("(a+)+$").unwrap();
    // The automata engines answer a 200 000-character input; nothing here is timed.
    let hay = "a".repeat(200_000) + "b";
    assert_eq!(re.find(&hay), None);
    let short = "a".repeat(20_000) + "b";
    assert_eq!(re.search(Engine::PikeVm, &short, 0, true), None);
    let hay_ok = "a".repeat(200_000);
    assert_eq!(re.find(&hay_ok), Some((0, 200_000)));
    // The reference needs exponentially many steps: count them, don't time them.
    let mut prev = 0;
    for n in [8, 10, 12, 14] {
        let h = "a".repeat(n) + "b";
        let r = netherwick::reference::Reference::new(re.hir(), 2, u64::MAX);
        assert_eq!(r.search(&h, 0), Ok(None));
        let steps = r.steps();
        assert!(steps > 3 * prev, "n={n}: {steps} steps vs {prev}");
        prev = steps;
    }
    let h = "a".repeat(30) + "b";
    let r = netherwick::reference::Reference::new(re.hir(), 2, 10_000_000);
    assert!(r.search(&h, 0).is_err(), "the reference should exhaust its budget");
}

#[test]
fn backtracker_visits_each_state_position_once() {
    let re = Regex::new("(a|aa)*c").unwrap();
    let hay = "a".repeat(2000);
    assert_eq!(re.search(Engine::Backtrack, &hay, 0, true), None);
    assert_eq!(re.search(Engine::PikeVm, &hay, 0, true), None);
}
