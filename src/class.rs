//! Sets of Unicode scalar values stored as sorted, non-overlapping, non-adjacent
//! inclusive ranges, with the set algebra the parser needs.

use crate::unicode;

pub const MAX_CHAR: u32 = 0x10FFFF;
const SURROGATES: (u32, u32) = (0xD800, 0xDFFF);

#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct ClassSet {
    ranges: Vec<(u32, u32)>,
}

impl ClassSet {
    pub fn empty() -> ClassSet {
        ClassSet { ranges: Vec::new() }
    }

    pub fn any() -> ClassSet {
        ClassSet::from_ranges(vec![(0, MAX_CHAR)])
    }

    pub fn single(c: char) -> ClassSet {
        ClassSet {
            ranges: vec![(c as u32, c as u32)],
        }
    }

    /// Builds a canonical set from arbitrary ranges; surrogates are removed.
    pub fn from_ranges(mut v: Vec<(u32, u32)>) -> ClassSet {
        v.sort_unstable();
        let mut out: Vec<(u32, u32)> = Vec::with_capacity(v.len());
        for (lo, hi) in v {
            if lo > hi {
                continue;
            }
            match out.last_mut() {
                Some(last) if lo <= last.1.saturating_add(1) => last.1 = last.1.max(hi),
                _ => out.push((lo, hi)),
            }
        }
        let mut set = ClassSet { ranges: out };
        set.remove_surrogates();
        set
    }

    fn remove_surrogates(&mut self) {
        if self
            .ranges
            .iter()
            .any(|&(lo, hi)| lo <= SURROGATES.1 && hi >= SURROGATES.0)
        {
            let s = ClassSet {
                ranges: vec![SURROGATES],
            };
            self.ranges = self.raw_difference(&s);
        }
    }

    pub fn from_table(t: &[(u32, u32)]) -> ClassSet {
        ClassSet::from_ranges(t.to_vec())
    }

    pub fn ranges(&self) -> &[(u32, u32)] {
        &self.ranges
    }

    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    pub fn contains(&self, c: char) -> bool {
        let c = c as u32;
        self.ranges
            .binary_search_by(|&(lo, hi)| {
                if hi < c {
                    std::cmp::Ordering::Less
                } else if lo > c {
                    std::cmp::Ordering::Greater
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .is_ok()
    }

    /// The single character of a one-element set.
    pub fn as_single(&self) -> Option<char> {
        match self.ranges.as_slice() {
            [(lo, hi)] if lo == hi => char::from_u32(*lo),
            _ => None,
        }
    }

    pub fn count(&self) -> u64 {
        self.ranges.iter().map(|&(lo, hi)| u64::from(hi - lo) + 1).sum()
    }

    pub fn union(&self, other: &ClassSet) -> ClassSet {
        let mut v = self.ranges.clone();
        v.extend_from_slice(&other.ranges);
        ClassSet::from_ranges(v)
    }

    pub fn negate(&self) -> ClassSet {
        let mut out = Vec::new();
        let mut next = 0u32;
        for &(lo, hi) in &self.ranges {
            if lo > next {
                out.push((next, lo - 1));
            }
            next = hi + 1;
        }
        if next <= MAX_CHAR {
            out.push((next, MAX_CHAR));
        }
        ClassSet::from_ranges(out)
    }

    pub fn intersect(&self, other: &ClassSet) -> ClassSet {
        let (mut i, mut j) = (0, 0);
        let mut out = Vec::new();
        while i < self.ranges.len() && j < other.ranges.len() {
            let (a, b) = (self.ranges[i], other.ranges[j]);
            let lo = a.0.max(b.0);
            let hi = a.1.min(b.1);
            if lo <= hi {
                out.push((lo, hi));
            }
            if a.1 < b.1 {
                i += 1;
            } else {
                j += 1;
            }
        }
        ClassSet { ranges: out }
    }

    fn raw_difference(&self, other: &ClassSet) -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        let mut j = 0;
        for &(lo, hi) in &self.ranges {
            let mut lo = lo;
            while j < other.ranges.len() && other.ranges[j].1 < lo {
                j += 1;
            }
            let mut k = j;
            while k < other.ranges.len() && other.ranges[k].0 <= hi {
                let (olo, ohi) = other.ranges[k];
                if olo > lo {
                    out.push((lo, olo - 1));
                }
                if ohi >= hi {
                    lo = hi + 1;
                    break;
                }
                lo = ohi + 1;
                k += 1;
            }
            if lo <= hi {
                out.push((lo, hi));
            }
        }
        out
    }

    pub fn difference(&self, other: &ClassSet) -> ClassSet {
        ClassSet {
            ranges: self.raw_difference(other),
        }
    }

    /// Adds every simple case variant of every member (closure over case orbits).
    pub fn case_fold(&self) -> ClassSet {
        let mut cur = self.clone();
        // Orbits have at most four members, so three rounds reach every member.
        for _ in 0..3 {
            let mapped = ClassSet::from_ranges(unicode::case_map_ranges(&cur.ranges));
            let next = cur.union(&mapped);
            if next == cur {
                break;
            }
            cur = next;
        }
        cur
    }
}

impl std::fmt::Display for ClassSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if *self == ClassSet::any() {
            return f.write_str("ANY");
        }
        f.write_str("[")?;
        for (i, &(lo, hi)) in self.ranges.iter().enumerate() {
            if i == 12 {
                write!(f, "…+{}", self.ranges.len() - 12)?;
                break;
            }
            write!(f, "{}", show(lo))?;
            if hi != lo {
                write!(f, "-{}", show(hi))?;
            }
        }
        f.write_str("]")
    }
}

/// A printable form of a scalar value for HIR and NFA dumps.
pub fn show(c: u32) -> String {
    match char::from_u32(c) {
        Some(ch) if ch.is_ascii_alphanumeric() => ch.to_string(),
        Some(ch) if ch.is_ascii_graphic() => format!("\\{ch}"),
        Some(ch) if !ch.is_ascii() && !ch.is_control() && !ch.is_whitespace() && c < 0x3000 => ch.to_string(),
        _ => format!("\\x{{{c:X}}}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(v: &[(u32, u32)]) -> ClassSet {
        ClassSet::from_ranges(v.to_vec())
    }

    #[test]
    fn canonicalizes_and_merges() {
        assert_eq!(set(&[(5, 9), (1, 3), (4, 4)]).ranges(), &[(1, 9)]);
        assert_eq!(set(&[(1, 3), (5, 6)]).ranges(), &[(1, 3), (5, 6)]);
    }

    #[test]
    fn algebra() {
        let a = set(&[(10, 20), (30, 40)]);
        let b = set(&[(15, 35)]);
        assert_eq!(a.intersect(&b).ranges(), &[(15, 20), (30, 35)]);
        assert_eq!(a.difference(&b).ranges(), &[(10, 14), (36, 40)]);
        assert_eq!(a.union(&b).ranges(), &[(10, 40)]);
        let n = a.negate();
        assert_eq!(n.ranges()[0], (0, 9));
        assert!(n.contains('\u{D7FF}') && n.contains('\u{E000}') && !n.contains('\u{14}'));
        assert_eq!(n.negate(), a);
        assert_eq!(ClassSet::any().count(), 0x110000 - 0x800);
    }

    #[test]
    fn folds_case_orbits() {
        let k = ClassSet::single('k').case_fold();
        assert_eq!(k, set(&[(0x4B, 0x4B), (0x6B, 0x6B), (0x212A, 0x212A)]));
        let sigma = ClassSet::single('σ').case_fold();
        assert!(sigma.contains('Σ') && sigma.contains('ς'));
        let az = set(&[(0x61, 0x7A)]).case_fold();
        assert!(az.contains('A') && az.contains('Z') && az.contains('\u{17F}'));
        let latin = ClassSet::single('ā').case_fold();
        assert!(latin.contains('Ā'));
        let z = ClassSet::single('z').case_fold();
        assert!(z.contains('Z'));
    }
}
