//! Literal extraction: a finite set of strings such that every match begins
//! with one of them. When the set is "exact" it is the whole language.

use crate::hir::Hir;

const MAX_LITERALS: usize = 64;
const MAX_LEN: usize = 32;
const MAX_CLASS_EXPAND: u64 = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seq {
    pub lits: Vec<String>,
    pub exact: bool,
}

impl Seq {
    fn single(s: String) -> Seq {
        Seq {
            lits: vec![s],
            exact: true,
        }
    }

    pub fn usable_as_prefilter(&self) -> bool {
        !self.lits.is_empty() && self.lits.iter().all(|l| !l.is_empty())
    }
}

/// Prefix literals of `hir`, or None when no finite set describes the prefixes.
pub fn prefixes(hir: &Hir) -> Option<Seq> {
    match hir {
        Hir::Empty => Some(Seq::single(String::new())),
        Hir::Literal(chars) => Some(Seq::single(chars.iter().collect())),
        Hir::Class(set) => {
            if set.is_empty() || set.count() > MAX_CLASS_EXPAND {
                return None;
            }
            let mut lits = Vec::new();
            for &(lo, hi) in set.ranges() {
                for c in lo..=hi {
                    lits.push(char::from_u32(c)?.to_string());
                }
            }
            Some(Seq { lits, exact: true })
        }
        Hir::Look(_) => Some(Seq {
            lits: vec![String::new()],
            exact: false,
        }),
        Hir::Capture { sub, .. } => prefixes(sub),
        Hir::Repeat { min, sub, .. } => {
            if *min == 0 {
                return None;
            }
            let mut s = prefixes(sub)?;
            s.exact = false;
            Some(s)
        }
        Hir::Alt(items) => {
            let mut out = Seq {
                lits: Vec::new(),
                exact: true,
            };
            for item in items {
                let s = prefixes(item)?;
                out.exact &= s.exact;
                for l in s.lits {
                    if !out.lits.contains(&l) {
                        out.lits.push(l);
                    }
                }
                if out.lits.len() > MAX_LITERALS {
                    return None;
                }
            }
            Some(out)
        }
        Hir::Concat(items) => {
            let mut cur = Seq::single(String::new());
            let mut saw_look = false;
            for item in items {
                // Assertions consume nothing, so literals after them are still prefixes.
                if let Hir::Look(_) = item {
                    saw_look = true;
                    continue;
                }
                if !cur.exact {
                    break;
                }
                let Some(next) = prefixes(item) else {
                    cur.exact = false;
                    break;
                };
                if cur.lits.len() * next.lits.len() > MAX_LITERALS || cur.lits.iter().any(|l| l.len() >= MAX_LEN) {
                    cur.exact = false;
                    break;
                }
                let mut prod = Vec::new();
                for a in &cur.lits {
                    for b in &next.lits {
                        let s = format!("{a}{b}");
                        if !prod.contains(&s) {
                            prod.push(s);
                        }
                    }
                }
                cur = Seq {
                    lits: prod,
                    exact: next.exact,
                };
            }
            cur.exact &= !saw_look;
            Some(cur)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse;

    fn pre(p: &str) -> Option<Seq> {
        prefixes(&parse(p).unwrap().hir)
    }

    #[test]
    fn extracts_prefixes() {
        assert_eq!(
            pre("foo").unwrap(),
            Seq {
                lits: vec!["foo".into()],
                exact: true
            }
        );
        let s = pre("(a|ab)(c|bcd)").unwrap();
        assert_eq!(s.lits, vec!["ac", "abcd", "abc", "abbcd"]);
        assert!(s.exact);
        let s = pre("foo[0-9]+").unwrap();
        assert!(!s.exact && s.lits.iter().all(|l| l.starts_with("foo")));
        assert_eq!(pre("(?i)ab").unwrap().lits.len(), 4);
        assert!(!pre("a*b").is_some_and(|s| s.usable_as_prefilter()));
        let s = pre("\\bfoo\\b").unwrap();
        assert_eq!(s.lits, vec!["foo"]);
        assert!(!s.exact);
    }
}
