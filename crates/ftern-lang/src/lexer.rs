//! Tern lexer (spec 05 §3).

use ftern_types::{Code, Error, Result};

/// The span file index of standalone text (a query, or an expression passed through the API).
/// It matches no model file, so an error in that text carries a line and column but never
/// names a model file. Errors inside a model file or a user function keep that file's index.
pub const STANDALONE_FILE: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Span {
    pub file: u32,
    pub line: u32,
    pub col: u32,
    pub start: u32,
    pub end: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ident(String),
    /// Backtick-quoted name.
    Quoted(String),
    Number(String),
    /// `8%` → text "8".
    Percent(String),
    Str(String),
    Date(String),
    /// `@FY26-03` → text after `@`.
    At(String),
    /// `ACT/365`, `30E/360`, …
    DayCount(String),
    Sym(&'static str),
    Eof,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub span: Span,
}

const SYMS: &[&str] = &[
    "??", "->", "..", "!=", "<=", ">=", "(", ")", "[", "]", "{", "}", ",", ":", ".", "=", "<", ">", "+", "-", "*", "/", "^", "?", ";",
];
const DAYCOUNTS: &[&str] = &["ACT/365", "ACT/360", "ACT/ACT", "30E/360", "30/360"];

pub fn lex(src: &str, file: u32) -> Result<Vec<Token>> {
    let b = src.as_bytes();
    let mut i = 0usize;
    let mut line = 1u32;
    let mut col = 1u32;
    let mut out = Vec::new();
    let err = |line: u32, col: u32, msg: String| Error::new(Code::Parse, msg).span(None, line, col);

    macro_rules! adv {
        ($n:expr) => {{
            for _ in 0..$n {
                if b[i] == b'\n' {
                    line += 1;
                    col = 1;
                } else if (b[i] & 0xC0) != 0x80 {
                    col += 1;
                }
                i += 1;
            }
        }};
    }

    while i < b.len() {
        let c = b[i];
        if c == b' ' || c == b'\t' || c == b'\r' || c == b'\n' {
            adv!(1);
            continue;
        }
        if c == b'#' {
            if b.get(i + 1) == Some(&b'[') {
                let (sl, sc) = (line, col);
                adv!(2);
                let mut depth = 1;
                while depth > 0 {
                    if i >= b.len() {
                        return Err(err(sl, sc, "unterminated block comment".into()));
                    }
                    if b[i] == b'#' && b.get(i + 1) == Some(&b'[') {
                        depth += 1;
                        adv!(2);
                    } else if b[i] == b']' && b.get(i + 1) == Some(&b'#') {
                        depth -= 1;
                        adv!(2);
                    } else {
                        adv!(1);
                    }
                }
            } else {
                while i < b.len() && b[i] != b'\n' {
                    adv!(1);
                }
            }
            continue;
        }
        let start = i;
        let (sl, sc) = (line, col);
        let rest = &src[i..];
        let mk = |tok: Tok, end: usize| Token {
            tok,
            span: Span {
                file,
                line: sl,
                col: sc,
                start: start as u32,
                end: end as u32,
            },
        };

        // Day-count names.
        if let Some(dc) = DAYCOUNTS.iter().find(|d| rest.starts_with(**d)) {
            let after = rest.as_bytes().get(dc.len()).copied().unwrap_or(b' ');
            if !(after.is_ascii_alphanumeric() || after == b'_') {
                adv!(dc.len());
                out.push(mk(Tok::DayCount(dc.to_string()), i));
                continue;
            }
        }
        // ISO date literal.
        if rest.len() >= 10 {
            let d = &rest.as_bytes()[..10];
            let is_date = d[..4].iter().all(u8::is_ascii_digit)
                && d[4] == b'-'
                && d[5..7].iter().all(u8::is_ascii_digit)
                && d[7] == b'-'
                && d[8..10].iter().all(u8::is_ascii_digit)
                && !rest.as_bytes().get(10).is_some_and(|x| x.is_ascii_alphanumeric());
            if is_date && (start == 0 || !b[start - 1].is_ascii_alphanumeric()) {
                adv!(10);
                out.push(mk(Tok::Date(rest[..10].to_string()), i));
                continue;
            }
        }
        if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let mut j = i;
            let mut seen_dot = false;
            while j < b.len() {
                let x = b[j];
                if x.is_ascii_digit() || (x == b'_' && j > i) {
                    j += 1;
                } else if x == b'.' && !seen_dot && b.get(j + 1).is_some_and(u8::is_ascii_digit) {
                    seen_dot = true;
                    j += 1;
                } else if (x == b'e' || x == b'E')
                    && (b.get(j + 1).is_some_and(u8::is_ascii_digit)
                        || (matches!(b.get(j + 1), Some(b'-') | Some(b'+')) && b.get(j + 2).is_some_and(u8::is_ascii_digit)))
                {
                    j += 2;
                    while j < b.len() && b[j].is_ascii_digit() {
                        j += 1;
                    }
                    break;
                } else {
                    break;
                }
            }
            let text = src[i..j].to_string();
            let n = j - i;
            adv!(n);
            if b.get(i) == Some(&b'%') {
                adv!(1);
                out.push(mk(Tok::Percent(text), i));
            } else {
                out.push(mk(Tok::Number(text), i));
            }
            continue;
        }
        if c == b'@' {
            let mut j = i + 1;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || matches!(b[j], b'_' | b'-' | b'.')) {
                j += 1;
            }
            // A trailing '.' or '-' belongs to what follows.
            while j > i + 1 && matches!(b[j - 1], b'.' | b'-') {
                j -= 1;
            }
            if j == i + 1 {
                return Err(err(sl, sc, "empty time literal after @".into()));
            }
            let text = src[i + 1..j].to_string();
            let n = j - i;
            adv!(n);
            out.push(mk(Tok::At(text), i));
            continue;
        }
        if c == b'"' {
            adv!(1);
            let mut s = String::new();
            loop {
                if i >= b.len() {
                    return Err(err(sl, sc, "unterminated string".into()));
                }
                let ch = src[i..].chars().next().expect("char");
                if ch == '"' {
                    adv!(1);
                    break;
                }
                if ch == '\\' {
                    let nx = src[i + 1..].chars().next().ok_or_else(|| err(sl, sc, "bad escape".into()))?;
                    match nx {
                        'n' => s.push('\n'),
                        't' => s.push('\t'),
                        '"' => s.push('"'),
                        '\\' => s.push('\\'),
                        _ => return Err(err(line, col, format!("unknown escape \\{nx}"))),
                    }
                    adv!(2);
                    continue;
                }
                s.push(ch);
                adv!(ch.len_utf8());
            }
            out.push(mk(Tok::Str(s), i));
            continue;
        }
        if c == b'`' {
            adv!(1);
            let s0 = i;
            while i < b.len() && b[i] != b'`' && b[i] != b'\n' {
                adv!(1);
            }
            if i >= b.len() || b[i] != b'`' {
                return Err(err(sl, sc, "unterminated backtick name".into()));
            }
            let name = src[s0..i].to_string();
            adv!(1);
            out.push(mk(Tok::Quoted(name), i));
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            let mut j = i;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                j += 1;
            }
            let text = src[i..j].to_string();
            let n = j - i;
            adv!(n);
            out.push(mk(Tok::Ident(text), i));
            continue;
        }
        if let Some(sym) = SYMS.iter().find(|s| rest.starts_with(**s)) {
            adv!(sym.len());
            out.push(mk(Tok::Sym(sym), i));
            continue;
        }
        return Err(err(sl, sc, format!("unexpected character {:?}", rest.chars().next().unwrap_or(' '))));
    }
    out.push(Token {
        tok: Tok::Eof,
        span: Span {
            file,
            line,
            col,
            start: i as u32,
            end: i as u32,
        },
    });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn toks(s: &str) -> Vec<Tok> {
        lex(s, 0).unwrap().into_iter().map(|t| t.tok).collect()
    }
    #[test]
    fn literals() {
        assert_eq!(
            toks("1_250.50 USD 8% @FY26-03 2026-03-15 ACT/365 x ?? y"),
            vec![
                Tok::Number("1_250.50".into()),
                Tok::Ident("USD".into()),
                Tok::Percent("8".into()),
                Tok::At("FY26-03".into()),
                Tok::Date("2026-03-15".into()),
                Tok::DayCount("ACT/365".into()),
                Tok::Ident("x".into()),
                Tok::Sym("??"),
                Tok::Ident("y".into()),
                Tok::Eof
            ]
        );
        assert_eq!(
            toks("0%..60% # c\n`Gross margin`")[..4],
            [
                Tok::Percent("0".into()),
                Tok::Sym(".."),
                Tok::Percent("60".into()),
                Tok::Quoted("Gross margin".into())
            ]
        );
        assert_eq!(toks("#[ a #[ b ]# ]# 1").len(), 2);
    }
}
