//! `ftern fmt` (spec 05 §13): canonical layout for Tern source.
//!
//! The formatter is layout-only and keeps every comment. It:
//! - indents two spaces per open `{`, `(` or `[` at the start of each line (a line that opens
//!   with closers is dedented first);
//! - turns tabs in indentation into spaces and strips trailing whitespace;
//! - keeps at most one blank line in a row, and none at the start or end of a file;
//! - ends the file with exactly one newline.
//!
//! Spacing inside a line is kept, so hand-aligned columns stay aligned. The text inside block
//! comments and multi-line strings is never touched.
//!
//! Safety: [`format_files`] re-parses its output and refuses to return text whose declarations
//! differ from the input's (positions aside). Formatting is idempotent: formatting formatted
//! text changes nothing.

use crate::ast::Model;
use crate::parser::parse_model_files;
use ftern_types::{Code, Error, Result};

const INDENT: &str = "  ";

/// Lexical state carried from one line to the next.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Carry {
    Code,
    BlockComment,
    Str,
}

/// Format one file's source text. Layout only: see the module docs.
pub fn format_source(src: &str) -> String {
    let text = src.replace("\r\n", "\n").replace('\r', "\n");
    let mut out: Vec<String> = vec![];
    let mut depth: i64 = 0;
    let mut carry = Carry::Code;
    let mut blank_run = 0usize;
    for raw in text.split('\n') {
        let starts_in_code = carry == Carry::Code;
        let (opens, leading_closers, next) = scan(raw, carry);
        carry = next;
        if !starts_in_code {
            // Inside a block comment or a string: the line is content, kept as written apart
            // from trailing whitespace outside strings.
            out.push(if carry == Carry::Str { raw.to_string() } else { raw.trim_end().to_string() });
            depth = (depth + opens).max(0);
            blank_run = 0;
            continue;
        }
        let body = raw.trim();
        if body.is_empty() {
            blank_run += 1;
            if blank_run == 1 && !out.is_empty() {
                out.push(String::new());
            }
            continue;
        }
        blank_run = 0;
        let level = (depth - leading_closers).max(0) as usize;
        let line = format!("{}{}", INDENT.repeat(level), body);
        out.push(if carry == Carry::Str { line } else { line.trim_end().to_string() });
        depth = (depth + opens).max(0);
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

/// Scan one line: the net bracket depth change, the number of closers before any other code
/// at the start of the line, and the lexical state at its end.
fn scan(line: &str, start: Carry) -> (i64, i64, Carry) {
    let b = line.as_bytes();
    let mut i = 0;
    let mut st = start;
    let mut net = 0i64;
    let mut leading = 0i64;
    let mut seen_code = false;
    while i < b.len() {
        match st {
            Carry::BlockComment => {
                if b[i] == b']' && b.get(i + 1) == Some(&b'#') {
                    st = Carry::Code;
                    i += 2;
                    continue;
                }
                i += 1;
            }
            Carry::Str => {
                if b[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if b[i] == b'"' {
                    st = Carry::Code;
                }
                i += 1;
            }
            Carry::Code => {
                let c = b[i];
                match c {
                    b'#' if b.get(i + 1) == Some(&b'[') => {
                        st = Carry::BlockComment;
                        i += 2;
                        continue;
                    }
                    b'#' => break,
                    b'"' => {
                        st = Carry::Str;
                        seen_code = true;
                    }
                    b'`' => {
                        // Backtick names do not span lines.
                        seen_code = true;
                        i += 1;
                        while i < b.len() && b[i] != b'`' {
                            i += 1;
                        }
                    }
                    b'{' | b'(' | b'[' => {
                        net += 1;
                        seen_code = true;
                    }
                    b'}' | b')' | b']' => {
                        net -= 1;
                        if !seen_code {
                            leading += 1;
                        }
                    }
                    b' ' | b'\t' => {}
                    _ => seen_code = true,
                }
                i += 1;
            }
        }
    }
    (net, leading, st)
}

/// Declarations with source positions removed, for comparing two parses (spec 04 §8 uses the
/// same rule for the model hash).
pub fn decl_fingerprint(m: &Model) -> String {
    let dbg = format!("{}{:?}{:?}{:?}", m.name, m.pack, m.tern_version, m.decls);
    let mut out = String::with_capacity(dbg.len());
    let mut rest = dbg.as_str();
    while let Some(i) = rest.find("span: Span {") {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let end = tail.find('}').map(|x| x + 1).unwrap_or(tail.len());
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// Format a model's files. The input must parse. The output is checked to parse to the same
/// declarations; if it does not, nothing is returned (`FTERN_INTERNAL`), so a formatter bug can
/// never change a model.
pub fn format_files(files: &[(String, String)]) -> Result<Vec<(String, String)>> {
    let before = parse_model_files(files)?;
    let out: Vec<(String, String)> = files.iter().map(|(p, s)| (p.clone(), format_source(s))).collect();
    let after = parse_model_files(&out).map_err(|e| Error::new(Code::Internal, format!("fmt produced text that does not parse ({e}); nothing was written")))?;
    if decl_fingerprint(&before) != decl_fingerprint(&after) {
        return Err(Error::new(Code::Internal, "fmt would change the model's declarations; nothing was written"));
    }
    Ok(out)
}

/// `fmt --annotate`: write the inferred value type on every measure and metric that does not
/// declare one (`measure X = …` becomes `measure X: money<USD> = …`). The result is checked:
/// it must compile to the same node types as the input.
pub fn annotate_files(files: &[(String, String)]) -> Result<Vec<(String, String)>> {
    let cm = crate::compile(files)?;
    let mut out = vec![];
    for (path, src) in files {
        let mut lines = vec![];
        for line in src.split('\n') {
            lines.push(annotate_line(line, &cm).unwrap_or_else(|| line.to_string()));
        }
        out.push((path.clone(), lines.join("\n")));
    }
    let out = format_files(&out)?;
    let cm2 = crate::compile(&out).map_err(|e| Error::new(Code::Internal, format!("annotated model does not compile ({e}); nothing was written")))?;
    for (n, ni) in &cm.nodes {
        if cm2.nodes.get(n).map(|x| &x.ty) != Some(&ni.ty) {
            return Err(Error::new(Code::Internal, format!("annotating {n} would change its type; nothing was written")));
        }
    }
    Ok(out)
}

fn annotate_line(line: &str, cm: &crate::CheckedModel) -> Option<String> {
    let indent_len = line.len() - line.trim_start().len();
    let body = &line[indent_len..];
    let kw = ["measure ", "metric "].into_iter().find(|k| body.starts_with(k))?;
    let rest = &body[kw.len()..];
    let rest_trim = rest.trim_start();
    let name_len = if let Some(r) = rest_trim.strip_prefix('`') {
        r.find('`')? + 2
    } else {
        rest_trim.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))?
    };
    let name_raw = &rest_trim[..name_len];
    let name = name_raw.trim_matches('`');
    let after = &rest_trim[name_len..];
    if after.trim_start().starts_with(':') {
        return None;
    }
    let ni = cm.nodes.get(name)?;
    if ni.is_input() {
        return None;
    }
    let lead = &rest[..rest.len() - rest_trim.len()];
    Some(format!("{}{kw}{lead}{name_raw}: {}{after}", &line[..indent_len], ni.ty.vt))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = "tern 1.0\r\nmodel m\n\n\n\n# a comment   \ncalendar C = monthly(start: 2026-01-01, end: 2027-01-01)\ntime Time = C\n\
dimension P {\n\tmembers [\"a\", \"b\"]   \n      }\n#[ block\n      keep   this\n]#\ninput X: number over [P, Time]\nmeasure Y = X * 2   # trailing\n\n\n";

    #[test]
    fn layout_and_comments() {
        let f = format_source(SRC);
        assert!(f.contains("# a comment\n"));
        assert!(f.contains("dimension P {\n  members [\"a\", \"b\"]\n}\n"));
        assert!(f.contains("      keep   this\n"), "block comment text is kept verbatim");
        assert!(f.contains("measure Y = X * 2   # trailing\n"));
        assert!(!f.contains("\n\n\n"));
        assert!(f.ends_with("trailing\n"));
        assert!(!f.contains('\r'));
    }

    #[test]
    fn idempotent_and_safe() {
        let files = vec![("model.tern".to_string(), SRC.to_string())];
        let once = format_files(&files).unwrap();
        let twice = format_files(&once).unwrap();
        assert_eq!(once, twice);
    }

    #[test]
    fn strings_and_backticks_do_not_count_brackets() {
        let s = "x {\n  name \"a { b\" `c(d`\n  y\n}\n";
        assert_eq!(format_source(s), s);
    }

    #[test]
    fn annotate_writes_inferred_types() {
        let files = vec![("model.tern".to_string(), SRC.to_string())];
        let out = annotate_files(&files).unwrap();
        assert!(out[0].1.contains("measure Y: number = X * 2"), "{}", out[0].1);
        assert_eq!(annotate_files(&out).unwrap(), out);
    }
}
