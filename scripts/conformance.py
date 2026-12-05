#!/usr/bin/env python3
"""Cross-checks Netherwick against Python's `re` on the syntax both support.

Writes tests/data/conformance.txt: one case per line, as
    <pattern hex> <haystack hex> <matches>
where hex is the UTF-8 bytes and <matches> lists every match of the
iteration, separated by '|', each as comma-separated group spans "s-e" or "_"
for an unset group (byte offsets). The Rust test tests/conformance.rs asserts
that every engine reproduces these results.

Intentional differences, handled here rather than hidden:
  * `$` without (?m) means end of text in Netherwick (like Rust's regex);
    Python's `$` also matches before a final newline. Patterns are translated
    to Python's `\\Z` for those cases.
  * After an empty match Netherwick resumes one character later; Python 3.7+
    may report a non-empty match at the same position. The iteration below
    uses Netherwick's rule with `pattern.search(text, pos)`.
  * Loops whose body can match the empty string follow Thompson-NFA rules
    (see README); such patterns are not generated here. `--differences`
    prints concrete examples.

Usage: conformance.py [--check] [--differences]
"""
import os
import random
import re
import sys

HAND = [
    ("abc", ["abc", "xabcx", "ab", ""]),
    ("a|ab", ["ab", "b"]),
    ("ab|a", ["ab"]),
    ("(a|ab)(c|bcd)(d*)", ["abcd", "acd"]),
    ("a+?", ["aaa"]),
    ("a*?b", ["aaab"]),
    ("a{2,3}", ["aaaaaaa"]),
    ("a{2,3}?", ["aaaaa"]),
    ("a{,2}", ["aaa"]),
    ("(a)|(b)", ["ab"]),
    ("(?:ab)+", ["ababab"]),
    ("(\\w+)@(\\w+)\\.com", ["mail bob@site.com and amy@x.com"]),
    ("\\bfoo\\b", ["foo food afoo foo"]),
    ("\\Bo\\B", ["foo"]),
    ("^\\w+", ["hello world"]),
    ("(?m)^\\w+$", ["one\ntwo\nthree"]),
    ("(?m)^$", ["a\n\nb\n"]),
    ("\\w+$", ["one two"]),
    ("(?s)a.b", ["a\nb"]),
    ("a.b", ["a\nb axb"]),
    ("[^a-c]+", ["abcdefabc"]),
    ("[a-c]+", ["xxabcabx"]),
    ("\\d+", ["a12b345", "x٣٤y"]),
    ("\\s+", ["a \t\nb"]),
    ("\\W+", ["a, b; c"]),
    ("(?i)hello", ["HeLLo hello"]),
    ("(?i)[a-c]+", ["xAbCx"]),
    ("(?i)straße", ["STRAßE"]),
    ("(?i)σ", ["Σς"]),
    ("é+", ["ééa"]),
    ("[éa]+", ["xaéax"]),
    ("(?P<year>\\d{4})-(?P<month>\\d\\d)", ["2026-12 and 1999-01"]),
    ("(?:(a)|b)+", ["abab"]),
    ("(a|b)*c", ["ababc"]),
    ("x*", ["axxb"]),
    ("", ["abc"]),
    ("\\b", ["ab cd"]),
    ("(a?)(b?)", ["ab", "b"]),
    ("a|b|c", ["cba"]),
    ("foo|foobar", ["foobar"]),
    ("(foo|foobar)baz", ["foobarbaz"]),
    ("\\x41\\u00e9", ["Aé"]),
    ("[\\]a]+", ["]a]"]),
    ("a{3}", ["aa aaa"]),
    ("(ab){2,}", ["abababx"]),
    ("(ab){1,2}?c", ["ababc"]),
    ("^$", ["", "a"]),
    ("$", ["ab"]),
    ("\\Aab", ["abab"]),
    ("ab\\Z", ["abab"]),
]


def to_python(p):
    if "(?m" in p:
        return p
    out, i = [], 0
    while i < len(p):
        c = p[i]
        if c == "\\":
            out.append(p[i:i + 2].replace("\\z", "\\Z"))
            i += 2
        elif c == "[":
            j = i + 1
            if j < len(p) and p[j] == "^":
                j += 1
            if j < len(p) and p[j] == "]":
                j += 1
            while j < len(p) and p[j] != "]":
                j += 2 if p[j] == "\\" else 1
            out.append(p[i:j + 1])
            i = j + 1
        elif c == "$":
            out.append("\\Z")
            i += 1
        else:
            out.append(c)
            i += 1
    return "".join(out)


def byte_off(text, i):
    return len(text[:i].encode("utf-8"))


def iterate(pattern, text):
    rx = re.compile(to_python(pattern))
    out, pos = [], 0
    while pos <= len(text):
        m = rx.search(text, pos)
        if not m:
            break
        groups = []
        for g in range(rx.groups + 1):
            s, e = m.span(g)
            groups.append("_" if s < 0 else f"{byte_off(text, s)}-{byte_off(text, e)}")
        out.append(",".join(groups))
        s, e = m.span()
        pos = e if e > s else e + 1
    return "|".join(out)


def gen_cases(seed=2026, n=300):
    rng = random.Random(seed)
    atoms = ["a", "b", "c", "é", ".", "[ab]", "[^a]", "\\w", "\\s", "\\d", "x", "[a-c]", "A"]
    quants = ["*", "+", "?", "{2}", "{1,2}", "*?", "+?", "??", "{0,2}"]

    def piece():
        a = rng.choice(atoms)
        return a + (rng.choice(quants) if rng.random() < 0.5 else "")

    def group():
        alts = ["".join(rng.choice(atoms) for _ in range(rng.randint(1, 3))) for _ in range(rng.randint(1, 2))]
        kind = rng.choice(["(", "(?:"])
        return kind + "|".join(alts) + ")" + rng.choice(["", "+", "*", "?", "{1,2}", "+?"])

    cases = []
    for _ in range(n):
        parts = [piece() if rng.random() < 0.6 else group() for _ in range(rng.randint(1, 4))]
        if rng.random() < 0.15:
            parts.insert(0, rng.choice(["^", "\\b"]))
        if rng.random() < 0.15:
            parts.append(rng.choice(["$", "\\b"]))
        p = "".join(parts)
        if rng.random() < 0.15:
            p = "(?i)" + p
        hays = ["".join(rng.choice("abcé xA\n") for _ in range(rng.randint(0, 10))) for _ in range(3)]
        cases.append((p, hays))
    return cases


def gen_unicode_cases(seed=2027, n=300):
    """Case-folding orbits (long s, Kelvin sign, sharp s, sigma, Cyrillic yat,
    s with dot above), word boundaries next to non-ASCII letters, multi-line
    anchors, negated case-insensitive classes and captures inside nested and
    repeated groups. Unbounded loops only get bodies that cannot match empty."""
    rng = random.Random(seed)
    atoms = ["a", "s", "k", "ß", "σ", "Ѣ", "ṡ", "é", "ü", "_", "1", " ", ".", "\\w", "\\W", "\\d", "\\s",
             "[^a]", "[a-zé]", "(?i:s)", "(?i:k)", "(?i:ß)", "(?i:σ)", "(?i:ѣ)", "(?i:ẛ)", "(?i:[^k])",
             "(?i:[^\\W])", "(?i:[k-s])", "(?i:[^σa])"]
    looks = ["\\b", "\\B", "\\A", "\\z", "(?m:^)", "(?m:$)"]

    def gen(d):
        r = rng.random()
        if d == 0 or r < 0.3:
            if rng.random() < 0.15:
                return rng.choice(looks), True
            return rng.choice(atoms), False
        if r < 0.55:
            parts = [gen(d - 1) for _ in range(rng.randint(2, 3))]
            return "".join(p for p, _ in parts), all(e for _, e in parts)
        if r < 0.7:
            (a, ea), (b, eb) = gen(d - 1), gen(d - 1)
            return rng.choice(["(", "(?:"]) + a + "|" + b + ")", ea or eb
        inner, empty = gen(d - 1)
        qs = ["?", "{2}", "{1,2}", "{0,2}"] if empty else ["*", "+", "?", "{2}", "{0,2}", "{1,3}", "{2,}"]
        q = rng.choice(qs) + ("?" if rng.random() < 0.3 else "")
        zero = q[0] in "*?" or q.startswith("{0")
        return rng.choice(["(", "(?:"]) + inner + ")" + q, empty or zero

    chars = ["a", "s", "S", "ſ", "k", "K", "\u212a", "ß", "\u1e9e", "σ", "ς", "Σ", "Ѣ", "ѣ", "ᲇ", "ṡ", "Ṡ", "ẛ",
             "é", "ü", "_", "1", " ", "\n"]
    cases = []
    for _ in range(n):
        p, _ = gen(rng.randint(1, 4))
        hays = ["".join(rng.choice(chars) for _ in range(rng.randint(0, 10))) for _ in range(3)]
        cases.append((p, hays))
    return cases


def build():
    lines = []
    for pattern, hays in HAND + gen_cases() + gen_unicode_cases():
        for h in hays:
            lines.append(f"{pattern.encode().hex()} {h.encode().hex()} {iterate(pattern, h)}")
    return "\n".join(lines) + "\n"


def differences():
    for p, h in [("(a*)*", "b"), ("(a*?)*?b", "aab"), ("|a", "a"), ("a$", "a\n")]:
        py = [m.span(0) + (m.span(1) if re.compile(p).groups else ()) for m in re.finditer(p, h)]
        print(f"{p!r} on {h!r}: Python re.finditer gives {py}")


def main():
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    path = os.path.join(root, "tests", "data", "conformance.txt")
    if "--differences" in sys.argv:
        differences()
        return
    data = build()
    if "--check" in sys.argv:
        with open(path) as f:
            old = f.read()
        if old != data:
            sys.exit("conformance.txt is out of date with this Python's re; rerun scripts/conformance.py")
        print(f"conformance data matches Python {sys.version.split()[0]} ({data.count(chr(10))} cases)")
        return
    with open(path, "w") as f:
        f.write(data)
    print(f"wrote {data.count(chr(10))} cases to {path}")


if __name__ == "__main__":
    main()
