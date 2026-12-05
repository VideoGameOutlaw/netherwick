//! Literal search used to skip ahead to candidate match starts: a word-at-a-time
//! memchr, a memmem built on it, and a dense Aho–Corasick automaton for sets.

use crate::literal::Seq;

#[derive(Clone, Debug)]
pub enum Prefilter {
    Byte(u8),
    Substring(Vec<u8>),
    Set(AhoCorasick),
}

impl Prefilter {
    pub fn new(seq: &Seq) -> Option<Prefilter> {
        if !seq.usable_as_prefilter() {
            return None;
        }
        Some(match seq.lits.as_slice() {
            [one] if one.len() == 1 => Prefilter::Byte(one.as_bytes()[0]),
            [one] => Prefilter::Substring(one.as_bytes().to_vec()),
            many => Prefilter::Set(AhoCorasick::new(many)),
        })
    }

    /// The smallest offset >= `at` where one of the literals starts.
    pub fn find(&self, hay: &str, at: usize) -> Option<usize> {
        let h = hay.as_bytes();
        match self {
            Prefilter::Byte(b) => memchr(*b, &h[at..]).map(|i| at + i),
            Prefilter::Substring(n) => memmem(n, h, at),
            Prefilter::Set(ac) => ac.leftmost_start(h, at),
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Prefilter::Byte(b) => format!("a memchr for {:?}", *b as char),
            Prefilter::Substring(n) => format!("a memmem for {:?}", String::from_utf8_lossy(n)),
            Prefilter::Set(ac) => format!(
                "an Aho–Corasick automaton over {} literals ({} states)",
                ac.lits.len(),
                ac.out.len()
            ),
        }
    }
}

const LO: u64 = 0x0101_0101_0101_0101;
const HI: u64 = 0x8080_8080_8080_8080;

/// Position of the first `needle` byte, eight bytes per step.
pub fn memchr(needle: u8, h: &[u8]) -> Option<usize> {
    let rep = LO * u64::from(needle);
    let mut i = 0;
    while i + 8 <= h.len() {
        let w = u64::from_le_bytes(h[i..i + 8].try_into().unwrap()) ^ rep;
        let z = w.wrapping_sub(LO) & !w & HI;
        if z != 0 {
            return Some(i + (z.trailing_zeros() / 8) as usize);
        }
        i += 8;
    }
    h[i..].iter().position(|&b| b == needle).map(|p| i + p)
}

/// Substring search: memchr for the rarest byte of the needle, then verify.
pub fn memmem(n: &[u8], h: &[u8], at: usize) -> Option<usize> {
    let (ri, rb) = n
        .iter()
        .enumerate()
        .min_by_key(|&(_, &b)| rank(b))
        .map(|(i, &b)| (i, b))?;
    let mut pos = at + ri;
    while pos < h.len() {
        let j = pos + memchr(rb, &h[pos..])?;
        let s = j - ri;
        if s + n.len() <= h.len() && &h[s..s + n.len()] == n {
            return Some(s);
        }
        pos = j + 1;
    }
    None
}

/// A rough "how common is this byte in text" rank: lower is rarer.
fn rank(b: u8) -> u8 {
    match b {
        b' ' => 255,
        b'e' | b't' | b'a' | b'o' | b'i' | b'n' | b's' | b'r' | b'h' => 200,
        b'a'..=b'z' => 150,
        b'0'..=b'9' | b'A'..=b'Z' => 100,
        0x80..=0xFF => 120,
        _ => 50,
    }
}

/// A dense Aho–Corasick automaton: 256 transitions per state, with failure
/// links folded in, and for every state the longest literal ending there.
#[derive(Clone, Debug)]
pub struct AhoCorasick {
    pub lits: Vec<Vec<u8>>,
    trans: Vec<u32>,
    out: Vec<usize>,
}

impl AhoCorasick {
    pub fn new(lits: &[String]) -> AhoCorasick {
        let mut trans = vec![u32::MAX; 256];
        let mut out = vec![0usize];
        for lit in lits {
            let mut s = 0usize;
            for &b in lit.as_bytes() {
                let t = trans[s * 256 + b as usize];
                s = if t == u32::MAX {
                    let n = out.len();
                    out.push(0);
                    trans.extend(std::iter::repeat_n(u32::MAX, 256));
                    trans[s * 256 + b as usize] = n as u32;
                    n
                } else {
                    t as usize
                };
            }
            out[s] = out[s].max(lit.len());
        }
        // Breadth-first: fill missing edges from the failure state.
        let mut fail = vec![0usize; out.len()];
        let mut queue = std::collections::VecDeque::new();
        for t in trans.iter_mut().take(256) {
            if *t == u32::MAX {
                *t = 0;
            } else {
                queue.push_back(*t as usize);
            }
        }
        while let Some(s) = queue.pop_front() {
            out[s] = out[s].max(out[fail[s]]);
            for b in 0..256 {
                let t = trans[s * 256 + b];
                let via_fail = trans[fail[s] * 256 + b];
                if t == u32::MAX {
                    trans[s * 256 + b] = via_fail;
                } else {
                    fail[t as usize] = via_fail as usize;
                    queue.push_back(t as usize);
                }
            }
        }
        AhoCorasick {
            lits: lits.iter().map(|l| l.as_bytes().to_vec()).collect(),
            trans,
            out,
        }
    }

    /// The leftmost start of any literal occurrence at or after `at`.
    pub fn leftmost_start(&self, h: &[u8], at: usize) -> Option<usize> {
        let maxlen = self.lits.iter().map(Vec::len).max().unwrap_or(0);
        let mut s = 0usize;
        let mut best: Option<usize> = None;
        for (i, &b) in h.iter().enumerate().skip(at) {
            if let Some(bs) = best
                && i >= bs + maxlen
            {
                break;
            }
            s = self.trans[s * 256 + b as usize] as usize;
            let len = self.out[s];
            if len > 0 {
                let start = i + 1 - len;
                best = Some(best.map_or(start, |b: usize| b.min(start)));
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memchr_and_memmem() {
        let h = b"0123456789abcdefghij";
        for (i, &b) in h.iter().enumerate() {
            assert_eq!(memchr(b, h), Some(i));
        }
        assert_eq!(memchr(b'z', h), None);
        assert_eq!(memmem(b"def", h, 0), Some(13));
        assert_eq!(memmem(b"def", h, 14), None);
        assert_eq!(memmem(b"aab", b"aaaab", 0), Some(2));
    }

    #[test]
    fn aho_corasick_leftmost_start() {
        let ac = AhoCorasick::new(&["bcd".to_string(), "abcdef".to_string(), "x".to_string()]);
        assert_eq!(ac.leftmost_start(b"zzabcdefg", 0), Some(2));
        assert_eq!(ac.leftmost_start(b"zzabcdxg", 0), Some(3));
        assert_eq!(ac.leftmost_start(b"zzabcdxg", 4), Some(6));
        assert_eq!(ac.leftmost_start(b"zzz", 0), None);
    }
}
