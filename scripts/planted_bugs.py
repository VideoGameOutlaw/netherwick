#!/usr/bin/env python3
"""Plants realistic bugs one at a time and shows that the test suite catches
each of them. Works on a copy of the project; the source tree is untouched.

Usage: planted_bugs.py [WORKDIR]   (default: a temporary directory)
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile

BUGS = [
    ("lazy counted repetition takes greedy priority", "src/nfa.rs",
     "cur = if *greedy {\n                                self.union(body, next)?\n                            } else {\n                                self.union(next, body)?\n                            };",
     "cur = self.union(body, next)?;"),
    ("off-by-one in {n,m}: one optional copy too few", "src/nfa.rs",
     "for _ in 0..(max - min) {",
     "for _ in 1..(max - min) {"),
    ("\\b treats the end of the text as a word character", "src/nfa.rs",
     "Look::WordBoundary => prev.is_some_and(unicode::is_word) != next.is_some_and(unicode::is_word),",
     "Look::WordBoundary => prev.is_some_and(unicode::is_word) != next.is_none_or(unicode::is_word),"),
    ("DFA cache flush forgets to re-add the current state", "src/dfa.rs",
     "            let cur_key = self.keys[cur as usize].clone();\n            self.flush();\n            *since_flush = 0;\n            cur = self.intern(cur_key);",
     "            self.flush();\n            *since_flush = 0;"),
    ("case folding drops the last scalar of every run", "src/unicode.rs",
     "let b = hi.min(rhi);",
     "let b = hi.min(rhi.saturating_sub(1));"),
    ("Pike VM keeps lower-priority threads after a match", "src/pikevm.rs",
     "                        matched = true;\n                        // Leftmost-first: everything after this thread has lower priority.\n                        break;",
     "                        matched = true;"),
    ("one-pass builder overwrites conflicting transitions", "src/onepass.rs",
     "if cell.next != NONE {",
     "if cell.next != NONE && cell.slots != slots {"),
    ("reverse DFA stops at the first start instead of the leftmost", "src/meta.rs",
     "LazyDfa::new(rev_nfa, Mode::Longest, opts.cache_bytes)",
     "LazyDfa::new(rev_nfa, Mode::LeftmostFirst, opts.cache_bytes)"),
    ("case runs looked up by their (unsorted) ends", "src/unicode.rs",
     "partition_point(|run| run.0 + MAX_RUN_SPAN < lo)",
     "partition_point(|run| run.1 < lo)"),
    ("error spans may end inside a multi-byte character", "src/parse.rs",
     "        while !self.pat.is_char_boundary(end) {\n            end += 1;\n        }\n",
     ""),
    ("character class ids truncated to 16 bits", "src/nfa.rs",
     "(self.starts.partition_point(|&s| s <= c) - 1) as u32",
     "(self.starts.partition_point(|&s| s <= c) - 1) as u16 as u32"),
    ("each copy of a repeated class gets its own range table", "src/nfa.rs",
     ".or_insert_with(|| set.ranges().into())\n                    .clone();",
     ".or_insert_with(|| set.ranges().into())\n                    .clone();\n                let ranges: std::sync::Arc<[(u32, u32)]> = ranges.to_vec().into();"),
    ("grep stops at the first unreadable file", "src/main.rs",
     "                failed = true;\n                continue;",
     "                return Err(format!(\"{file}: {e}\"));"),
]

TESTS = ["--lib", "--test", "engines", "--test", "differential", "--test", "conformance", "--test", "parse_errors",
         "--test", "limits", "--test", "cli", "--test", "threads"]


def main():
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    work = sys.argv[1] if len(sys.argv) > 1 else tempfile.mkdtemp(prefix="netherwick-planted-")
    copy = os.path.join(work, "src-copy")
    if os.path.exists(copy):
        shutil.rmtree(copy)
    ignore = shutil.ignore_patterns("target", "node_modules", "dist", ".git", "test-results")
    shutil.copytree(root, copy, ignore=ignore)
    env = dict(os.environ)
    env.setdefault("CARGO_TARGET_DIR", os.path.join(work, "target"))
    caught = 0
    for name, path, old, new in BUGS:
        file = os.path.join(copy, path)
        with open(file) as f:
            original = f.read()
        if original.count(old) != 1:
            sys.exit(f"cannot plant '{name}': pattern not found exactly once in {path}")
        with open(file, "w") as f:
            f.write(original.replace(old, new))
        proc = subprocess.run(["cargo", "test", "-q", "--no-fail-fast", *TESTS], cwd=copy, env=env,
                              capture_output=True, text=True)
        with open(file, "w") as f:
            f.write(original)
        out = proc.stdout + proc.stderr
        if "error[E" in out:
            sys.exit(f"planted bug '{name}' does not compile:\n{out[-2000:]}")
        failed = sorted(set(re.findall(r"^---- (\S+)", out, re.M)))
        ok = proc.returncode != 0 and failed
        caught += bool(ok)
        print(f"{'CAUGHT' if ok else 'MISSED'}  {name}")
        for t in failed[:6]:
            print(f"          failing: {t}")
    print(f"\n{caught}/{len(BUGS)} planted bugs caught")
    sys.exit(0 if caught == len(BUGS) else 1)


if __name__ == "__main__":
    main()
