//! WebAssembly exports for the browser page, with no binding generator: the
//! page writes UTF-8 into memory from `alloc`, calls `run`, and reads a JSON
//! document back from `out_ptr`/the returned length.

use netherwick::nfa::{State, describe};
use netherwick::pikevm::PikeVm;
use netherwick::{Engine, Regex};
use std::fmt::Write;

static mut OUT: Vec<u8> = Vec::new();

#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    let mut v = Vec::<u8>::with_capacity(len.max(1));
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p
}

/// # Safety
/// `ptr` must come from `alloc(len)` and not be freed twice.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dealloc(ptr: *mut u8, len: usize) {
    unsafe { drop(Vec::from_raw_parts(ptr, 0, len.max(1))) };
}

#[unsafe(no_mangle)]
pub extern "C" fn out_ptr() -> *const u8 {
    unsafe { (*std::ptr::addr_of!(OUT)).as_ptr() }
}

/// # Safety
/// The pointers must address `len` bytes of valid UTF-8 written by the page.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn run(pp: *const u8, pl: usize, tp: *const u8, tl: usize) -> usize {
    let pattern = unsafe { std::str::from_utf8(std::slice::from_raw_parts(pp, pl)).unwrap_or("") };
    let text = unsafe { std::str::from_utf8(std::slice::from_raw_parts(tp, tl)).unwrap_or("") };
    let json = analyze(pattern, text);
    unsafe {
        let out = &mut *std::ptr::addr_of_mut!(OUT);
        *out = json.into_bytes();
        out.len()
    }
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// Converts byte offsets to UTF-16 offsets, the unit of JavaScript strings.
fn utf16_map(text: &str) -> Vec<u32> {
    let mut map = vec![0u32; text.len() + 1];
    let mut u = 0u32;
    for (i, c) in text.char_indices() {
        for k in 0..c.len_utf8() {
            map[i + k] = u;
        }
        u += c.len_utf16() as u32;
    }
    map[text.len()] = u;
    map
}

pub fn analyze(pattern: &str, text: &str) -> String {
    let re = match Regex::new(pattern) {
        Ok(r) => r,
        Err(e) => {
            let m = utf16_map(pattern);
            return format!(
                "{{\"error\":{{\"message\":{},\"start\":{},\"end\":{}}}}}",
                esc(&e.message),
                m[e.start],
                m[e.end]
            );
        }
    };
    let map = utf16_map(text);
    let mut o = String::from("{\"error\":null,\"matches\":[");
    for (i, caps) in re.iter_with(Engine::Meta, text, true).iter().take(5000).enumerate() {
        if i > 0 {
            o.push(',');
        }
        let parts: Vec<String> = caps
            .iter()
            .map(|s| s.map_or("null".to_string(), |b| map[b].to_string()))
            .collect();
        let _ = write!(o, "[{}]", parts.join(","));
    }
    let _ = write!(
        o,
        "],\"strategy\":{},\"hir\":{},\"onepass\":{},",
        esc(&re.reason()),
        esc(&re.hir().dump()),
        re.is_one_pass()
    );
    let nfa = re.nfa();
    let _ = write!(
        o,
        "\"start\":{},\"unanchored\":{},\"nfa\":[",
        nfa.start_anchored, nfa.start_unanchored
    );
    for (i, st) in nfa.states.iter().enumerate() {
        let (kind, next): (&str, Vec<u32>) = match st {
            State::Range { next, .. } => ("char", vec![*next]),
            State::Union { alts } => ("union", alts.to_vec()),
            State::Save { next, .. } => ("save", vec![*next]),
            State::Look { next, .. } => ("look", vec![*next]),
            State::Match => ("match", vec![]),
            State::Fail => ("fail", vec![]),
        };
        let label = describe(st);
        let label = label.split(" -> ").next().unwrap_or("").to_string();
        let label = if matches!(st, State::Union { .. }) {
            "ε".to_string()
        } else {
            label
        };
        if i > 0 {
            o.push(',');
        }
        let nexts: Vec<String> = next.iter().map(u32::to_string).collect();
        let _ = write!(
            o,
            "{{\"kind\":\"{kind}\",\"label\":{},\"next\":[{}]}}",
            esc(&label),
            nexts.join(",")
        );
    }
    o.push_str("],\"trace\":[");
    let mut vm = PikeVm::new(nfa);
    for (i, step) in vm.trace(text, 400).iter().enumerate() {
        if i > 0 {
            o.push(',');
        }
        let threads: Vec<String> = step.threads.iter().map(u32::to_string).collect();
        let matched = step
            .matched
            .map_or("null".to_string(), |(s, e)| format!("[{},{}]", map[s], map[e]));
        let _ = write!(
            o,
            "{{\"at\":{},\"threads\":[{}],\"matched\":{matched}}}",
            map[step.at],
            threads.join(",")
        );
    }
    o.push_str("]}");
    o
}
