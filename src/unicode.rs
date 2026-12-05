//! Lookups into the generated Unicode tables.

use crate::class::ClassSet;
use crate::unicode_tables as t;

fn table_contains(table: &[(u32, u32)], c: char) -> bool {
    let c = c as u32;
    let i = table.partition_point(|&(_, hi)| hi < c);
    i < table.len() && table[i].0 <= c
}

/// Python's definition of a word character: `str.isalnum()` or underscore.
pub fn is_word(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphanumeric() || c == '_';
    }
    table_contains(t::WORD, c)
}

/// A general category or property by name, as used by `\p{..}`.
pub fn property(name: &str) -> Option<ClassSet> {
    let table: &[(u32, u32)] = match name {
        "L" | "Letter" => t::CAT_L,
        "Lu" | "Uppercase_Letter" => t::CAT_LU,
        "Ll" | "Lowercase_Letter" => t::CAT_LL,
        "N" | "Number" => t::CAT_N,
        "Nd" | "Decimal_Number" | "digit" => t::CAT_ND,
        "P" | "Punctuation" => t::CAT_P,
        "Z" | "Separator" => t::CAT_Z,
        "Any" => return Some(ClassSet::any()),
        "ASCII" => return Some(ClassSet::from_ranges(vec![(0, 0x7F)])),
        _ => return None,
    };
    Some(ClassSet::from_table(table))
}

pub fn word_class() -> ClassSet {
    ClassSet::from_table(t::WORD)
}

pub fn digit_class() -> ClassSet {
    ClassSet::from_table(t::CAT_ND)
}

pub fn space_class() -> ClassSet {
    ClassSet::from_table(t::SPACE)
}

/// The longest span `hi - lo` of any run in `CASE_NEXT`.
const MAX_RUN_SPAN: u32 = {
    let mut i = 0;
    let mut m = 0;
    while i < t::CASE_NEXT.len() {
        let span = t::CASE_NEXT[i].1 - t::CASE_NEXT[i].0;
        if span > m {
            m = span;
        }
        i += 1;
    }
    m
};

/// Images under the "next member of the case orbit" map of every scalar in `ranges`.
pub fn case_map_ranges(ranges: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    for &(lo, hi) in ranges {
        // Runs are sorted by start but overlap (stride-2 runs interleave), so
        // their ends are not sorted: skip by start only, using the longest run.
        let first = t::CASE_NEXT.partition_point(|run| run.0 + MAX_RUN_SPAN < lo);
        for &(rlo, rhi, stride, delta) in &t::CASE_NEXT[first..] {
            if rlo > hi {
                break;
            }
            if rhi < lo {
                continue;
            }
            let a = lo.max(rlo);
            let b = hi.min(rhi);
            if a > b {
                continue;
            }
            let shift = |x: u32| (i64::from(x) + i64::from(delta)) as u32;
            if stride == 1 {
                out.push((shift(a), shift(b)));
            } else {
                let mut x = rlo + (a - rlo).div_ceil(stride) * stride;
                while x <= b {
                    out.push((shift(x), shift(x)));
                    x += stride;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories() {
        let l = property("L").unwrap();
        assert!(l.contains('a') && l.contains('ж') && l.contains('中') && !l.contains('1'));
        let lu = property("Lu").unwrap();
        assert!(lu.contains('Ж') && !lu.contains('ж'));
        assert!(property("Nd").unwrap().contains('٣'));
        assert!(property("P").unwrap().contains('¿'));
        assert!(property("Bogus").is_none());
        assert!(is_word('é') && is_word('_') && !is_word('-') && is_word('٣'));
        assert!(space_class().contains('\u{3000}') && space_class().contains('\u{1C}'));
    }

    /// The case runs overlap (interleaved stride-2 runs), so a binary search
    /// on run ends skipped some of them: `(?i)Ѣ` and `(?i)Ṡ` lost their
    /// other case. Every scalar is checked against a linear scan.
    #[test]
    fn case_map_finds_every_run() {
        for c in 0..=crate::class::MAX_CHAR {
            let want: Vec<(u32, u32)> = t::CASE_NEXT
                .iter()
                .filter(|&&(lo, hi, stride, _)| lo <= c && c <= hi && (c - lo) % stride == 0)
                .map(|&(_, _, _, d)| {
                    let x = (i64::from(c) + i64::from(d)) as u32;
                    (x, x)
                })
                .collect();
            assert_eq!(case_map_ranges(&[(c, c)]), want, "scalar {c:#X}");
        }
        let fold = |c: char| crate::class::ClassSet::single(c).case_fold();
        assert!(fold('Ѣ').contains('ѣ'));
        let s = fold('Ṡ');
        assert!(s.contains('ṡ') && s.contains('ẛ'));
        assert_eq!(fold('ẛ'), s);
    }
}
