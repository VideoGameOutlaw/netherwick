//! Compile-time size: large counted repetitions must stay small in memory or
//! fail with a clean error.

use netherwick::Regex;
use netherwick::nfa::State;
use std::collections::HashSet;

/// Bytes of character-range storage in the NFA, counting shared storage once.
fn range_bytes(re: &Regex) -> usize {
    let mut seen = HashSet::new();
    let mut total = 0;
    for st in &re.nfa().states {
        if let State::Range { ranges, .. } = st
            && seen.insert(ranges.as_ptr())
        {
            total += std::mem::size_of_val(&ranges[..]);
        }
    }
    total
}

/// Every copy of `\p{L}` (678 ranges) used to get its own range table,
/// so this pattern took over a gigabyte to compile; the copies share one now.
#[test]
fn repeated_classes_share_their_ranges() {
    let re = Regex::new(r"(?:\p{L}{1000}){40}").unwrap();
    assert!(re.nfa().states.len() > 40_000);
    let bytes = range_bytes(&re);
    assert!(bytes < 64 << 10, "{bytes} bytes of ranges");
    assert_eq!(re.find(&"é".repeat(500)), None);
    let re = Regex::new(r"x(?:\p{L}{100}){3}").unwrap();
    let hay = format!("x{}", "é".repeat(310));
    assert_eq!(re.find(&hay), Some((0, 601)));
}

#[test]
fn oversized_programs_are_clean_errors() {
    for p in [
        r"(?:\w{1000}){1000}",
        r"(?:(?:a{1000}){1000}){1000}",
        r"(?:[a-z]{1000}|x){300}",
    ] {
        let e = Regex::new(p).err().unwrap_or_else(|| panic!("{p} should be too big"));
        assert!(e.message.contains("exceeds"), "{}", e.message);
        assert_eq!((e.start, e.end), (0, p.len()));
    }
}

/// More than 65,536 character classes: class ids were stored in 16 bits, so
/// U+30000 (class 66,001) was read as class 465, a member of the big set.
#[test]
fn many_character_classes_keep_distinct_ids() {
    let mut p = String::from("[");
    for i in 0..33_000u32 {
        p.push_str(&format!("\\x{{{:X}}}", 0xE000 + 2 * i));
    }
    p.push_str("]|\\x{30000}z");
    let re = Regex::new(&p).unwrap();
    assert_eq!(re.find("\u{30000}"), None);
    assert_eq!(re.find("\u{30000}z"), Some((0, 5)));
    assert_eq!(re.find("\u{30001}\u{E002}"), Some((4, 7)));
    assert_eq!(re.find("\u{E001}"), None);
}
