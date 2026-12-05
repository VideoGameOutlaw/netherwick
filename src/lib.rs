//! Netherwick: a regular-expression engine with several matching strategies
//! that must agree exactly — a Pike VM, a bounded backtracker, a lazy DFA and
//! a one-pass DFA — plus literal prefilters and a meta engine that picks
//! between them. Matching is over Unicode scalar values of UTF-8 text with
//! leftmost-first (Perl-like) semantics.

pub mod backtrack;
pub mod bench;
pub mod class;
pub mod dfa;
pub mod fuzz;
pub mod hir;
pub mod literal;
pub mod meta;
pub mod nfa;
pub mod onepass;
pub mod parse;
pub mod pikevm;
pub mod prefilter;
pub mod reference;
pub mod unicode;
#[rustfmt::skip]
mod unicode_tables;

pub use meta::{ALL_ENGINES, Caps, Engine, Options, Regex, Strategy};
pub use parse::Error;

pub const UNICODE_VERSION: &str = unicode_tables::UNICODE_VERSION;

/// A full textual explanation of how a pattern compiles: HIR, NFA and strategy.
pub fn explain(pattern: &str) -> Result<String, Error> {
    let re = Regex::new(pattern)?;
    let mut s = String::new();
    s.push_str("== HIR ==\n");
    s.push_str(&re.hir().dump());
    s.push_str("\n== NFA (A> anchored start, U> unanchored start) ==\n");
    s.push_str(&re.nfa().dump());
    s.push_str("\n== Strategy ==\n");
    s.push_str(&re.reason());
    s.push('\n');
    Ok(s)
}
