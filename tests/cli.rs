//! The `grep` subcommand on awkward files: invalid UTF-8, binary data,
//! CRLF endings, a huge line and an unreadable path among good ones.

use std::process::Command;

fn run(args: &[&str], dir: &std::path::Path) -> (String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_netherwick"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        out.status.code().unwrap(),
    )
}

#[test]
fn grep_keeps_going_past_bad_files() {
    let dir = std::env::temp_dir().join(format!("netherwick-cli-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("inv.txt"), b"hello\nwor\xffld\nfoo\n").unwrap();
    std::fs::write(dir.join("bin.dat"), b"abc\0def\nhello\n").unwrap();
    std::fs::write(dir.join("crlf.txt"), b"a\r\nhello\r\n").unwrap();
    let huge = format!("{}hello{}\n", "x".repeat(3_000_000), "é".repeat(1_000_000));
    std::fs::write(dir.join("huge.txt"), &huge).unwrap();

    let files = ["inv.txt", "missing.txt", "bin.dat", "crlf.txt"];
    let (out, code) = run(&[&["grep", "-n", "hello|r.ld"][..], &files].concat(), &dir);
    assert_eq!(
        out,
        "inv.txt:1:hello\ninv.txt:2:wor\u{FFFD}ld\nBinary file bin.dat matches\ncrlf.txt:2:hello\n"
    );
    assert_eq!(code, 2, "a missing file makes the exit status 2");

    let (out, code) = run(&["grep", "-c", "hello", "bin.dat", "inv.txt"], &dir);
    assert_eq!((out.as_str(), code), ("bin.dat:1\ninv.txt:1\n", 0));
    let (out, code) = run(&["grep", "-c", "zzz", "inv.txt"], &dir);
    assert_eq!((out.as_str(), code), ("0\n", 1));

    let (out, code) = run(&["grep", "--color", r"hello\w*", "huge.txt"], &dir);
    assert_eq!(code, 0);
    assert_eq!(out.len(), huge.len() + 11);
    assert!(out.contains(&format!("\x1b[1;31mhello{}\x1b[0m", "é".repeat(1_000_000))));
    std::fs::remove_dir_all(&dir).unwrap();
}
