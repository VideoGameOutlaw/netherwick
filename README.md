# Netherwick

Netherwick is a regular-expression engine written from scratch in Rust with no dependencies, with four matching engines (a Pike VM, a bounded backtracker, a lazy DFA and a one-pass DFA) that are tested to give identical match spans and capture groups.

**[Open the live demo](https://videogameoutlaw.github.io/netherwick/)**: the engine compiled to WebAssembly, with matches highlighted, the NFA drawn and the Pike VM's threads shown one character at a time.

![The browser page: a pattern and text with highlighted matches, the Pike VM thread list at one step and the Thompson NFA drawn as a graph](docs/screenshot.png)

> Built by Claude Opus 5.5, published as an experiment.

## Features

- **Syntax**: literals, escapes (`\n \t \xHH \x{H…} \uHHHH`), classes with ranges, negation, nesting, intersection `&&` and difference `--`, `\d \w \s` and their negations, Unicode general categories `\p{L} \p{Lu} \p{Ll} \p{N} \p{Nd} \p{P} \p{Z}`, `.`, anchors `^ $ \A \z \b \B`, capturing, named (`(?P<n>…)`, `(?<n>…)`) and non-capturing groups, alternation, greedy and lazy `* + ? {n} {n,} {n,m} {,m}`, and the flags `i m s` (as `(?ims)`, `(?-i)` or scoped `(?i:…)`).
- **Unicode**: matching is by scalar value over UTF-8 text. Category tables and case-folding orbits (for example `k`, `K` and the Kelvin sign) are generated from Unicode 16.0 by `scripts/gen_unicode.py` into one compact source file.
- **Errors with spans**: `ab(cd` reports `unclosed group: expected ')' at 2..3` and draws a caret under the parenthesis.
- **Engines**: Pike VM, bounded backtracker, lazy DFA (forward and reverse), one-pass DFA, and literal search (memchr, memmem, Aho–Corasick).
- **Meta engine** that picks a strategy per pattern; `Regex::reason()` and `netherwick explain` say which and why.
- **Checks**: a differential fuzzer comparing every engine with each other and with an independent reference backtracker, 1,858 cases recorded from Python's `re`, a ReDoS test, and a planted-bug script.
- **CLI**: `grep`, `explain`, `bench`, `fuzz`. `grep` reads lines that are not valid UTF-8 with U+FFFD in place of each bad sequence, reports a file containing a NUL byte as `Binary file … matches`, and keeps searching after a file it cannot read (exit status 2).
- **Thread-safe**: `Regex` is `Send + Sync`. Each search borrows a DFA cache pair from a small pool inside the regex, so threads sharing one `Regex` never wait on each other while searching.

## How it works

**Parsing and HIR.** A recursive-descent parser turns the pattern straight into a high-level IR, applying flags as it goes. Case-insensitive literals and classes become classes closed under case orbits. Classes are sorted range sets with union, intersection, difference and negation (surrogates are always excluded). A simplification pass flattens concatenations and alternations, merges adjacent literals and turns alternations of single characters into one class.

**Thompson NFA.** The HIR compiles to states of six kinds: character range, ordered union (epsilon alternatives in priority order), capture save, assertion, match and fail. `x{n,m}` becomes `n` copies followed by `m-n` nested optional copies, so skipping one optional copy skips the rest; `x*` is a loop through one union state. Copies of a class share one range table, so `\p{L}{1000}` costs a thousand small states, not a thousand copies of the 678-range letter table. Unanchored search prepends a lazy `(?s:.)*?` loop.

**Pike VM.** Threads advance in lock step over the haystack, each carrying capture slots. The epsilon closure is computed depth-first in priority order and never visits a state twice at one position. When a thread reaches Match, all lower-priority threads are dropped, which gives leftmost-first semantics (Perl, Python, Rust) in O(states × length) time.

**Bounded backtracker.** A depth-first search over the same NFA with a bitset of visited (state, position) pairs. Each pair is explored once, so it runs in linear time too; the bitset (512 KiB by default) bounds the span it accepts. The meta engine uses it for capture groups once the match bounds are known.

**Lazy DFA.** A DFA state is a context (edge, newline, word or other character just consumed) plus the ordered list of NFA states reached after the last character, before their epsilon closure. The transition on a character class computes the closure with that character as look-ahead, which resolves `\b` and `$`, records whether Match was reached there (a match ending before the character), and then steps. In leftmost-first mode the closure stops at Match, exactly like the Pike VM. Character classes are equivalence classes of scalar values that every range and assertion treats alike. States are built on demand into a cache with a size limit; when it is full the cache is flushed and the current state re-added, and after repeated flushes that cover too few bytes the DFA gives up and the meta engine falls back to the Pike VM. A forward DFA finds where the leftmost-first match ends; a DFA for the reversed pattern, in longest-match mode, scans back from there to find where it starts.

**One-pass DFA.** If at every point of an anchored match the next character decides which NFA path to take, captures can be read off a single table walk. The builder computes each state's epsilon closure, assigning every character class at most one target together with the capture slots to set and the assertions that must hold; any conflict means the pattern is not one-pass, and the reason is reported.

**Prefilters.** Literal extraction finds a finite set of strings every match must start with. One byte uses a word-at-a-time memchr, one string uses memmem on its rarest byte, several strings use a dense Aho–Corasick automaton that reports the leftmost start of any literal. The lazy DFA calls the prefilter whenever it is back in its start state with no match pending. If the set is exactly the language of the pattern (for example `foo|bar|baz`), no regex engine runs at all: the leftmost start is found and the first alternative that matches there wins.

**Meta engine.** Literal set if possible; otherwise forward and reverse lazy DFA for the bounds, then the one-pass DFA for groups if the pattern qualifies, else the bounded backtracker on the match span, else the Pike VM. The two lazy DFAs are mutable caches; a search takes a pair out of a mutex-guarded pool (cloning a pristine pair, which shares the NFA, if the pool is empty) and puts it back afterwards, which is what makes `Regex` `Sync`.

**Reference matcher and the empty-loop rule.** `src/reference.rs` is a recursive backtracker over the HIR with continuations, written without the NFA. Everything about it is the textbook definition except one rule that the automata force: if a path returns to the decision point of an unbounded loop at the same position without consuming anything, that path is a dead end. Counted copies are distinct decision points. That is what "never revisit a state in an epsilon closure" means when stated in terms of the pattern, and it is where Netherwick, like Rust's regex and RE2, differs from Python on patterns such as `(a*)*` against `b`: Netherwick leaves group 1 unset, Python reports an empty group.

## Usage

```sh
cargo build --release
./target/release/netherwick grep -n --color '\b\w+ing\b' README.md
./target/release/netherwick explain '(?i)hello\s+(\w+)'
./target/release/netherwick bench
./target/release/netherwick fuzz --seed 1 --iters 100000
```

As a library:

```rust
let re = netherwick::Regex::new(r"(?P<y>\d{4})-(?P<m>\d\d)").unwrap();
let caps = re.captures("due 2026-12").unwrap();
assert_eq!((caps[2], caps[3]), (Some(4), Some(8)));
println!("{}", re.reason());
```

`Regex::search(Engine::…, …)` runs a single engine, which is how the tests compare them.

## Testing

```sh
cargo test --workspace --release           # unit, known-answer, fuzz, conformance, ReDoS
python3 scripts/conformance.py --check     # recorded data still matches this Python's re
python3 scripts/planted_bugs.py            # plants 13 bugs, shows each is caught
sh scripts/build-web.sh && (cd web && npm ci && npx playwright test)
```

- `tests/engines.rs`: known answers for every engine, plus the meta engine with a two-state DFA cache that must flush constantly and still agree, and a give-up test.
- `tests/differential.rs`: 6,000 random patterns and haystacks from fixed seeds; every engine, a tiny-cache meta engine, a meta engine whose DFA gives up after three flushes (so the Pike VM takes over mid-iteration) and the reference must produce identical iteration results including all groups. The generator includes case-folding orbits (`ſ`, the Kelvin sign, `ß`, sigma) and class algebra with negation under `(?i)`. `netherwick fuzz` runs more; 30,000 cases with seed 99 and 20,000 with seed 7 passed.
- `tests/conformance.rs`: 1,858 cases (50 hand-written patterns, 300 generated ASCII-leaning ones and 300 generated ones aimed at case-folding orbits, `\b` next to non-ASCII letters, `(?m)` anchors, negated `(?i)` classes and captures in nested repeated groups, each on several haystacks) recorded from Python 3.14's `re` by `scripts/conformance.py`, groups included. Two intentional differences are handled in the script, not hidden: `$` without `(?m)` means end of text here (Python also matches before a final newline), and after an empty match the next search starts one character later (Python 3.7+ can report a non-empty match at the same position: `|a` on `a`). Loops whose body can match empty are not generated there; `--differences` prints examples.
- `tests/limits.rs`: range tables are shared between copies, programs over 200,000 NFA states are clean errors, and a pattern with more than 65,536 character classes still matches correctly. `tests/parse_errors.rs` also checks that error spans never split a character and that 100,000 nested groups give an error, not a stack overflow.
- `tests/cli.rs`: `grep` on invalid UTF-8, a binary file, CRLF lines, a missing file and a 5 MB line. `tests/threads.rs`: eight threads sharing one `Regex` get the single-threaded results.
- `tests/redos.rs`: `(a+)+$` on 200,000 characters for the automata; for the reference, step counts that more than triple per two extra characters and an exhausted budget at 30.
- `scripts/planted_bugs.py` plants, one at a time: lazy priority lost in counted repetitions, an off-by-one in `{n,m}`, `\b` treating end of text as a word character, the DFA cache flush losing the current state, case folding dropping the last scalar of each run, the Pike VM not cutting lower-priority threads, the one-pass builder accepting conflicts, the reverse DFA using leftmost-first, case runs looked up by their unsorted ends, error spans ending inside a character, 16-bit character class ids, unshared range tables and `grep` stopping at an unreadable file. All 13 are caught by deterministic tests.

## Benchmarks

`netherwick bench` on generated 4.2 MB corpora (prose made of a fixed word list with some accented words, random DNA, log lines). Meta is the best of three runs, the Pike VM is one run of the same engine alone, and the reference runs on the first 64 KiB. Measured on an Intel Xeon E5-1680 v2 (2013, 3.0 GHz) under a load average between 9 and 20 from other work, so treat these as rough:

| case | pattern | matches | meta MB/s | Pike VM MB/s | reference MB/s |
|---|---|---:|---:|---:|---:|
| literal | `lantern` | 29,153 | 376 | 16.9 | 12.4 |
| literal set | `lantern\|harbor\|meadow\|bridge` | 116,951 | 95.7 | 6.6 | 9.9 |
| case-insensitive | `(?i)harbor` | 29,407 | 141 | 16.3 | 10.1 |
| word suffix | `\b\w+ing\b` | 87,775 | 65.3 | 6.1 | 3.2 |
| Unicode class | `\p{L}+ï\p{L}+` | 29,185 | 97.1 | 6.1 | 1.5 |
| DNA motif | `AC[GT]{3}TT` | 2,036 | 213 | 16.4 | 9.6 |
| date captures | `(\d{4})-(\d\d)-(\d\d) (\d\d):(\d\d)` | 68,215 | 47.1 | 4.9 | 5.2 |
| email | `[a-z]+@[a-z]+\.com` | 68,215 | 63.3 | 8.0 | 6.7 |

ReDoS, `(a+)+$` against `a`×n followed by `b`: the reference needs 10,240 steps at n=10, 327,680 at 15 and 10,485,760 at 20, and exhausts a 20-million-step budget from n=22. Netherwick answers n=1,000 in 8 µs and n=1,000,000 in 7.9 ms.

The naive reference is often not far behind the Pike VM on these easy patterns: the Pike VM copies capture slots for every thread at every character. The speed comes from the DFA and the prefilters, not from the NFA simulation.

## Limitations

- No look-around, backreferences, possessive quantifiers, atomic groups, Unicode scripts (`\p{Greek}`), POSIX classes or the `x` flag. Repetition counts are capped at 1,000 and compiled programs at 200,000 NFA states; nesting is capped at 200 groups or classes.
- Case-insensitive matching uses one-to-one case orbits built from single-character `lower()`/`upper()` mappings; `(?i)ß` does not match `SS`. Python's `re` adds a few equivalences these orbits lack: `(?i)i` matches `İ` there (not here), as do `ΐ`/`ΐ`, `ΰ`/`ΰ` and `ﬅ`/`ﬆ`. All 2,933 cased characters were checked: each matches every member of its orbit, as in Python.
- Patterns that keep tens of thousands of threads alive (for example `(?:\p{L}{1000}){40}` on a long run of letters) compile quickly but search in time proportional to haystack × NFA states, like any automaton without backtracking.
- `\w` and `\b` use Python's definition (alphanumeric or underscore), not Unicode's UTS #18 word characters.
- The lazy DFA walks UTF-8 by decoding characters and looks up non-ASCII classes by binary search; production engines compile UTF-8 into byte automata and are many times faster. There is no SIMD.
- The Pike VM and backtracker are allocated per search; iteration over many small matches pays for that.
- The one-pass builder is conservative: a conditional match (one behind an assertion) competing with a transition makes the pattern not one-pass.
- The reference matcher recurses once per character, so it only runs on short inputs.
- The DFA give-up rule counts bytes per search, so a `Regex` that flushes its cache during many short searches may fall back to the Pike VM more often than needed.

## Licence

MIT, see [LICENSE](LICENSE).
