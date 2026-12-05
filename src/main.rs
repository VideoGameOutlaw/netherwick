//! The `netherwick` command-line tool.

use netherwick::{Regex, bench, explain, fuzz};
use std::io::Write;
use std::process::ExitCode;

const USAGE: &str = "usage:
  netherwick grep [-n] [-c] [--color] PATTERN FILE...
  netherwick explain PATTERN
  netherwick bench [--size BYTES]
  netherwick fuzz [--seed N] [--iters N]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("grep") => grep(&args[1..]),
        Some("explain") if args.len() == 2 => explain(&args[1]).map(|s| print!("{s}")).map_err(|e| e.to_string()),
        Some("bench") => run_bench(&args[1..]),
        Some("fuzz") => run_fuzz(&args[1..]),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::from(2)
        }
    }
}

fn flag_value(args: &[String], name: &str, default: usize) -> Result<usize, String> {
    match args.iter().position(|a| a == name) {
        Some(i) => args
            .get(i + 1)
            .and_then(|v| v.parse().ok())
            .ok_or(format!("{name} needs a number")),
        None => Ok(default),
    }
}

/// Searches files line by line like `grep`. Lines that are not valid UTF-8
/// are searched with each invalid sequence read as U+FFFD; a file containing
/// a NUL byte is treated as binary and only reported as matching. A file that
/// cannot be read is reported and the remaining files are still searched.
/// Exit status: 0 if any line matched, 1 if none did, 2 if any file failed.
fn grep(args: &[String]) -> Result<(), String> {
    let mut numbers = false;
    let mut count = false;
    let mut color = false;
    let mut rest = Vec::new();
    for a in args {
        match a.as_str() {
            "-n" => numbers = true,
            "-c" => count = true,
            "--color" => color = true,
            _ => rest.push(a.clone()),
        }
    }
    if rest.len() < 2 {
        return Err(USAGE.to_string());
    }
    let re = Regex::new(&rest[0]).map_err(|e| e.to_string())?;
    let files = &rest[1..];
    let out = std::io::stdout();
    let mut out = std::io::BufWriter::new(out.lock());
    let mut any = false;
    let mut failed = false;
    for file in files {
        let bytes = match std::fs::read(file) {
            Ok(b) => b,
            Err(e) => {
                let _ = out.flush();
                eprintln!("{file}: {e}");
                failed = true;
                continue;
            }
        };
        let binary = bytes.contains(&0);
        let prefix = if files.len() > 1 {
            format!("{file}:")
        } else {
            String::new()
        };
        let mut n = 0usize;
        let body = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
        for (i, raw) in body.split(|&b| b == b'\n').enumerate() {
            if bytes.is_empty() {
                break;
            }
            let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
            let line = String::from_utf8_lossy(raw);
            let matches = if color && !binary {
                re.find_iter(&line)
            } else {
                re.find(&line).into_iter().collect()
            };
            if matches.is_empty() {
                continue;
            }
            n += 1;
            any = true;
            if count {
                continue;
            }
            if binary {
                let _ = writeln!(out, "Binary file {file} matches");
                break;
            }
            let _ = write!(out, "{prefix}");
            if numbers {
                let _ = write!(out, "{}:", i + 1);
            }
            if color {
                let mut last = 0;
                for (s, e) in matches {
                    let _ = write!(out, "{}\x1b[1;31m{}\x1b[0m", &line[last..s], &line[s..e]);
                    last = e;
                }
                let _ = writeln!(out, "{}", &line[last..]);
            } else {
                let _ = out.write_all(raw);
                let _ = writeln!(out);
            }
        }
        if count {
            let _ = writeln!(out, "{prefix}{n}");
        }
    }
    let _ = out.flush();
    if failed {
        std::process::exit(2);
    }
    if !any {
        std::process::exit(1);
    }
    Ok(())
}

fn run_bench(args: &[String]) -> Result<(), String> {
    let size = flag_value(args, "--size", 4 << 20)?;
    println!(
        "corpus size: {:.1} MB each (best of 3 for meta, 1 run for the Pike VM; reference on 64 KiB)",
        size as f64 / 1e6
    );
    println!(
        "{:<17} {:<38} {:>8} {:>10} {:>10} {:>11}",
        "case", "pattern", "matches", "meta MB/s", "pike MB/s", "ref MB/s"
    );
    for r in bench::run(size) {
        let reference = r.reference_mbs.map_or("timeout".to_string(), |v| format!("{v:.2}"));
        println!(
            "{:<17} {:<38} {:>8} {:>10.1} {:>10.1} {:>11}",
            r.name,
            format!("{} ({})", r.pattern, r.corpus),
            r.matches,
            r.meta_mbs,
            r.pike_mbs,
            reference
        );
    }
    println!("\nReDoS: (a+)+$ against \"a\" x n + \"b\"");
    println!("{:>7} {:>14} {:>22}", "n", "netherwick µs", "reference steps");
    for r in bench::redos(&[10, 15, 20, 22, 24, 26, 1_000, 1_000_000]) {
        let steps = match r.reference_steps {
            None => "not run".to_string(),
            Some(None) => "> 20,000,000 (gave up)".to_string(),
            Some(Some(s)) => s.to_string(),
        };
        println!("{:>7} {:>14.1} {:>22}", r.n, r.meta_us, steps);
    }
    Ok(())
}

fn run_fuzz(args: &[String]) -> Result<(), String> {
    let seed = flag_value(args, "--seed", 1)? as u64;
    let iters = flag_value(args, "--iters", 10_000)?;
    let rep = fuzz::run(seed, iters);
    println!(
        "cases {} compared {} skipped {} one-pass {} literal-set {} failures {}",
        rep.cases,
        rep.cases - rep.skipped - rep.failures.len(),
        rep.skipped,
        rep.one_pass,
        rep.literal,
        rep.failures.len()
    );
    for f in &rep.failures {
        println!("{f}\n");
    }
    if rep.failures.is_empty() {
        Ok(())
    } else {
        Err("engines disagree".into())
    }
}
