//! Error messages and their spans.

use netherwick::Regex;

fn err(p: &str) -> (String, usize, usize) {
    let e = Regex::new(p).err().unwrap_or_else(|| panic!("{p:?} should not parse"));
    (e.message, e.start, e.end)
}

#[test]
fn spans_point_at_the_problem() {
    assert_eq!(err("ab(cd"), ("unclosed group: expected ')'".into(), 2, 3));
    assert_eq!(
        err("ab)"),
        ("unopened group: this ')' has no matching '('".into(), 2, 3)
    );
    assert_eq!(
        err("a**"),
        (
            "a repetition cannot directly follow another (possessive and nested forms are not supported)".into(),
            2,
            3
        )
    );
    assert_eq!(err("*a").0, "repetition operator has nothing to repeat");
    assert_eq!(
        err("x{3,2}"),
        ("invalid repetition range: 3 is greater than 2".into(), 1, 6)
    );
    assert_eq!(err("x{2"), ("unclosed counted repetition: expected '}'".into(), 1, 3));
    assert_eq!(err("x{1001}").0, "repetition count exceeds the limit of 1000");
    assert_eq!(
        err("[z-a]"),
        ("invalid class range: start is greater than end".into(), 1, 4)
    );
    assert_eq!(err("[ab"), ("unclosed character class: expected ']'".into(), 0, 1));
    assert_eq!(err("\\p{Greek}"), ("unknown Unicode property 'Greek'".into(), 0, 9));
    assert_eq!(err("(\\1)"), ("backreferences are not supported".into(), 1, 3));
    assert_eq!(err("(?=a)").0, "look-around assertions are not supported");
    assert_eq!(err("(?x)").0, "unknown group flag");
    assert_eq!(err("\\q").0, "unrecognized escape sequence");
    assert_eq!(err("(?P<n>a)(?P<n>b)").0, "duplicate group name");
    assert_eq!(err("\\x{D800}").0, "escape is not a Unicode scalar value");
    assert_eq!(err("abc\\"), ("pattern ends with a lone backslash".into(), 3, 4));
}

#[test]
fn display_draws_a_caret_under_the_span() {
    let e = Regex::new("héllo(").err().unwrap();
    let text = e.to_string();
    assert!(text.ends_with("    héllo(\n         ^"), "{text}");
}

#[test]
fn accepted_syntax() {
    for p in [
        "",
        "a|",
        "()",
        "(?i)a",
        "(?-i:a)",
        "(?is:a.)",
        "[]a]",
        "[a-]",
        "[-a]",
        "[\\]]",
        "\\x41\\x{1F600}\\u00e9",
        "a{,3}",
        "a{2,}?",
        "[[:a]]",
        "\\pL\\PL\\p{Nd}",
        "[\\w&&\\p{Lu}]",
        "(?<name>x)",
        "\\A\\z\\Z\\b\\B",
    ] {
        assert!(Regex::new(p).is_ok(), "{p:?} should parse: {:?}", Regex::new(p).err());
    }
    assert_eq!(Regex::new("[]a]+").unwrap().find("x]a]"), Some((1, 4)));
    assert_eq!(Regex::new("\\u00e9").unwrap().find("café"), Some((3, 5)));
}

/// Several errors used to end their span one byte past the position, which
/// split a following multi-byte character and made `Display` panic.
#[test]
fn spans_never_split_a_character() {
    for p in [
        "(?Pé)",
        "\\xé",
        "\\x{é",
        "\\uéééé",
        "(?P<é",
        "(?P<aé",
        "x{1,é}",
        "(?P<>é",
        "(?é)",
        "(?-é)",
    ] {
        let e = Regex::new(p).err().unwrap_or_else(|| panic!("{p:?} should not parse"));
        assert!(
            p.is_char_boundary(e.start) && p.is_char_boundary(e.end),
            "{p:?}: {}..{}",
            e.start,
            e.end
        );
        assert!(e.to_string().contains('^'));
    }
    let e = Regex::new("\\xé").err().unwrap();
    assert_eq!(
        (e.message.as_str(), e.start, e.end),
        ("invalid hexadecimal escape", 0, 4)
    );
}

/// Deep nesting must be a clean error, not a stack overflow, also with
/// patterns far past the limit.
#[test]
fn deep_nesting_is_an_error() {
    for p in [
        "(".repeat(100_000),
        "[".repeat(100_000),
        "(?:".repeat(100_000),
        "(?i:".repeat(50_000),
    ] {
        let e = Regex::new(&p).err().unwrap();
        assert!(e.message.contains("nested too deeply"), "{}", e.message);
    }
    let ok = format!("{}a{}", "(".repeat(150), ")".repeat(150));
    let re = Regex::new(&ok).unwrap();
    assert_eq!(re.groups(), 151);
    assert_eq!(re.captures("xa").unwrap()[300], Some(1));
}
