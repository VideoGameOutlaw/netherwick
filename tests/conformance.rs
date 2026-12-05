//! Results recorded from Python's `re` (see scripts/conformance.py) must be
//! reproduced by every engine.

use netherwick::{ALL_ENGINES, Engine, Regex, Strategy};

fn unhex(s: &str) -> String {
    let bytes: Vec<u8> = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect();
    String::from_utf8(bytes).unwrap()
}

fn render(caps: &[Vec<Option<usize>>]) -> String {
    caps.iter()
        .map(|c| {
            c.chunks(2)
                .map(|p| match (p[0], p[1]) {
                    (Some(s), Some(e)) => format!("{s}-{e}"),
                    _ => "_".to_string(),
                })
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect::<Vec<_>>()
        .join("|")
}

#[test]
fn matches_python_re_on_the_shared_subset() {
    let data = include_str!("data/conformance.txt");
    let mut n = 0;
    for line in data.lines() {
        let mut parts = line.splitn(3, ' ');
        let pattern = unhex(parts.next().unwrap());
        let hay = unhex(parts.next().unwrap());
        let want = parts.next().unwrap_or("");
        let re = Regex::new(&pattern).unwrap_or_else(|e| panic!("{e}"));
        for engine in ALL_ENGINES {
            if (engine == Engine::OnePass && !re.is_one_pass())
                || (engine == Engine::Literals && *re.strategy() != Strategy::Literals)
            {
                continue;
            }
            let got = render(&re.iter_with(engine, &hay, engine != Engine::Literals));
            let want = if engine == Engine::Literals {
                want.split('|')
                    .map(|m| m.split(',').next().unwrap())
                    .collect::<Vec<_>>()
                    .join("|")
            } else {
                want.to_string()
            };
            assert_eq!(got, want, "{engine:?} on pattern {pattern:?} haystack {hay:?}");
        }
        n += 1;
    }
    assert!(n > 900, "only {n} cases");
}
