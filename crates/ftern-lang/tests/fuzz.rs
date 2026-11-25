//! Deterministic fuzzing on stable Rust (spec 18 M12): mutated and random sources through the
//! lexer, parser, checker and formatter. The property is "an error or a value, never a panic,
//! a hang or a stack overflow", plus `fmt` idempotence on whatever parses. The generator is a
//! fixed-seed xorshift, so every failure reproduces; raise FTERN_FUZZ_ITERS to run longer.

const SEED_SOURCES: &[&str] = &[
    include_str!("../../../examples/saas/model.tern"),
    include_str!("../../../examples/manufacturing/model.tern"),
    include_str!("../../../examples/lending/model.tern"),
    include_str!("sample.tern"),
];

const TOKENS: &[&str] = &[
    "(",
    ")",
    "[",
    "]",
    "{",
    "}",
    ",",
    ":",
    "=",
    "+",
    "-",
    "*",
    "/",
    "^",
    "??",
    "<",
    ">=",
    "!=",
    ".",
    "@FY26",
    "@2026-03",
    "if",
    "then",
    "else",
    "let",
    "in",
    "over",
    "by",
    "where",
    "sum(",
    "prev(",
    "fn",
    "measure",
    "input",
    "money<USD>",
    "number",
    "blank",
    "1",
    "0",
    "1.5",
    "100 USD",
    "25%",
    "\"x\"",
    "`odd name`",
    "#",
    "#[",
    "]#",
    "Time",
    "Product",
    "default:",
    "-> number",
    "\n",
    " ",
    "x",
    "Revenue",
    "collections_dso(",
    "spread(",
    "allocate(",
    "∑",
    "\u{0}",
];

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn iters() -> usize {
    std::env::var("FTERN_FUZZ_ITERS").ok().and_then(|v| v.parse().ok()).unwrap_or(1500)
}

fn mutate(r: &mut Rng, src: &str) -> String {
    let mut chars: Vec<char> = src.chars().collect();
    for _ in 0..1 + r.below(6) {
        if chars.is_empty() {
            break;
        }
        let at = r.below(chars.len());
        match r.below(4) {
            0 => {
                chars.remove(at);
            }
            1 => {
                let t = TOKENS[r.below(TOKENS.len())];
                for (k, c) in t.chars().enumerate() {
                    chars.insert((at + k).min(chars.len()), c);
                }
            }
            2 => {
                let len = r.below(40).min(chars.len() - at);
                chars.drain(at..at + len);
            }
            _ => {
                let j = r.below(chars.len());
                chars.swap(at, j);
            }
        }
    }
    chars.into_iter().collect()
}

fn exercise(src: &str) {
    let files = vec![("model.tern".to_string(), src.to_string())];
    let _ = ftern_lang::lexer::lex(src, 0);
    if let Ok(cm) = ftern_lang::compile(&files) {
        // Whatever compiles formats idempotently and keeps its meaning.
        let once = ftern_lang::fmt::format_files(&files).expect("a compiling model formats");
        let twice = ftern_lang::fmt::format_files(&once).expect("formatted text formats");
        assert_eq!(once, twice, "fmt is not idempotent");
        let _ = cm.nodes.len();
    }
    let _ = ftern_lang::parse_query(src.lines().next().unwrap_or(""));
    let _ = ftern_lang::parse_expr_str(src.lines().last().unwrap_or(""));
}

#[test]
fn mutated_models_never_panic() {
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    for i in 0..iters() {
        let seed = SEED_SOURCES[i % SEED_SOURCES.len()];
        let s = mutate(&mut r, seed);
        exercise(&s);
    }
}

#[test]
fn token_soup_never_panics() {
    let mut r = Rng(0xD1B5_4A32_D192_ED03);
    for _ in 0..iters() {
        let n = 1 + r.below(80);
        let mut s = String::from("tern 1.0\nmodel f\ncalendar C = monthly(start: 2026-01-01, end: 2027-01-01)\ntime Time = C\n");
        for _ in 0..n {
            s.push_str(TOKENS[r.below(TOKENS.len())]);
            s.push(' ');
        }
        exercise(&s);
        let tail: String = s.chars().rev().take(120).collect::<Vec<_>>().into_iter().rev().collect();
        let _ = ftern_lang::parse_query(&format!("query {}", tail.replace('\n', " ")));
    }
}

#[test]
fn queries_never_panic() {
    let mut r = Rng(0xA076_1D64_78BD_642F);
    let cm = ftern_lang::compile(&[("model.tern".into(), SEED_SOURCES[0].into())]).unwrap();
    let e = ftern_engine::Engine::new(cm).unwrap();
    let base = "query Revenue, Payroll by Product, Time where Time in @FY26.Q2";
    for _ in 0..iters() / 3 {
        let q = mutate(&mut r, base);
        let _ = e.query(&q, &["Budget".to_string()]);
    }
}
