//! Excel and CSV interoperability (spec 14 §8): import sheets into a workspace through a TOML
//! mapping, and export queries, statements and input templates as `.xlsx`.
//!
//! This is a host-side feature (the CLI and the Rust API). Agents cannot reach it: it reads
//! and writes files, which agents are never allowed to do (SECURITY.md).
//!
//! Rules:
//! - Imports are all or nothing. Every row is validated (members, periods, numbers) before
//!   anything is written; unmatched members are listed and nothing is written.
//! - Formulas are never evaluated or written: a formula cell is read as the value Excel last
//!   cached for it, and exports hold values only.
//! - Floats appear only here, at the binding boundary (spec 03 §1). A cell's float is read by
//!   its shortest round-trip text. An exported amount is written as a number only when the
//!   number is exact (at most 15 significant digits); otherwise it is written as text. The
//!   exact decimal text of every exported number is also kept in a hidden `_ftern_exact`
//!   sheet.

pub mod export;
pub mod import;

use calamine::{Data, Reader, open_workbook_auto};
use ftern_types::{Code, Date, Error, Result};
use std::path::Path;

/// Largest workbook or CSV accepted (bytes), and the most rows read from a sheet.
pub const MAX_FILE: u64 = 200 * 1024 * 1024;
pub const MAX_ROWS: usize = 2_000_000;

/// A sheet as text cells. `None` is an empty cell.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Grid {
    pub rows: Vec<Vec<Option<String>>>,
}

impl Grid {
    pub fn cell(&self, r: usize, c: usize) -> Option<&str> {
        self.rows.get(r).and_then(|row| row.get(c)).and_then(|x| x.as_deref())
    }
}

fn io(e: impl std::fmt::Display) -> Error {
    Error::new(Code::Io, e.to_string())
}

/// Excel's day 0 is 1899-12-30 (the 1900 leap-year bug is built into the serial numbers).
const EXCEL_EPOCH_OFFSET: i64 = 25_569;

/// Shortest round-trip text of a float read from a cell (the binding boundary, spec 03 §1).
/// Rust's `Display` for floats prints the shortest digits that read back as the same value.
fn float_text(f: f64) -> Result<String> {
    if !f.is_finite() {
        return Err(Error::new(Code::Type, "a cell holds an infinite or NaN number"));
    }
    let s = format!("{f}");
    Ok(if s == "-0" { "0".to_string() } else { s })
}

/// Canonical text of a cell.
pub fn cell_text(d: &Data) -> Result<Option<String>> {
    Ok(match d {
        Data::Empty => None,
        Data::String(s) => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_string())
        }
        Data::Int(i) => Some(i.to_string()),
        Data::Float(f) => Some(float_text(*f)?),
        Data::Bool(b) => Some(b.to_string()),
        Data::DateTime(dt) => {
            // A date serial: whole days since 1899-12-30. The time of day is dropped.
            let serial = float_text(dt.as_f64())?;
            let days: i64 = serial
                .split('.')
                .next()
                .unwrap_or("0")
                .parse()
                .map_err(|_| Error::new(Code::Type, "a date cell is out of range"))?;
            let d = Date((days - EXCEL_EPOCH_OFFSET) as i32);
            Some(d.to_string())
        }
        Data::DateTimeIso(s) => Some(s.chars().take(10).collect()),
        Data::DurationIso(s) => Some(s.clone()),
        Data::Error(e) => return Err(Error::new(Code::Type, format!("a cell holds the Excel error {e:?}"))),
    })
}

fn check_size(path: &Path) -> Result<()> {
    let n = std::fs::metadata(path).map_err(|e| io(format!("cannot read {}: {e}", path.display())))?.len();
    if n > MAX_FILE {
        return Err(Error::new(
            Code::Domain,
            format!("{} is larger than {} MB", path.display(), MAX_FILE / 1024 / 1024),
        ));
    }
    Ok(())
}

/// Read one sheet of a workbook (xlsx, xlsm, xlsb, xls or ods), or a CSV file. `sheet` names
/// the sheet; without it the first sheet is read.
pub fn read_grid(path: &Path, sheet: Option<&str>) -> Result<Grid> {
    check_size(path)?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if ext == "csv" {
        let text = std::fs::read_to_string(path).map_err(|e| io(format!("cannot read {}: {e}", path.display())))?;
        return Ok(csv_grid(&text));
    }
    let mut wb = open_workbook_auto(path).map_err(|e| io(format!("cannot open {}: {e}", path.display())))?;
    let name = match sheet {
        Some(s) => s.to_string(),
        None => wb
            .sheet_names()
            .first()
            .cloned()
            .ok_or_else(|| Error::new(Code::Io, "the workbook has no sheets"))?,
    };
    let range = wb
        .worksheet_range(&name)
        .map_err(|e| Error::new(Code::Name, format!("no sheet {name:?}: {e}")))?;
    let (r0, c0) = range.start().map(|(r, c)| (r as usize, c as usize)).unwrap_or((0, 0));
    let mut rows = vec![vec![]; r0];
    for (i, row) in range.rows().enumerate() {
        if rows.len() > MAX_ROWS {
            return Err(Error::new(Code::Domain, format!("sheet {name:?} has more than {MAX_ROWS} rows")));
        }
        let mut out = vec![None; c0];
        for c in row {
            out.push(cell_text(c).map_err(|e| Error::new(e.code, format!("{name}!row {}: {}", r0 + i + 1, e.message)))?);
        }
        rows.push(out);
    }
    Ok(Grid { rows })
}

/// Sheet names of a workbook.
pub fn sheet_names(path: &Path) -> Result<Vec<String>> {
    check_size(path)?;
    let wb = open_workbook_auto(path).map_err(|e| io(format!("cannot open {}: {e}", path.display())))?;
    Ok(wb.sheet_names().to_vec())
}

/// RFC 4180 CSV into a grid (quoted fields may hold commas, quotes and newlines).
pub fn csv_grid(text: &str) -> Grid {
    let mut rows = vec![];
    let mut row: Vec<Option<String>> = vec![];
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    let push = |row: &mut Vec<Option<String>>, cur: &mut String| {
        let t = cur.trim().to_string();
        row.push((!t.is_empty()).then_some(t));
        cur.clear();
    };
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => push(&mut row, &mut cur),
            '\r' if !quoted => {}
            '\n' if !quoted => {
                push(&mut row, &mut cur);
                if row.iter().any(|x| x.is_some()) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() || !row.is_empty() {
        push(&mut row, &mut cur);
        if row.iter().any(|x| x.is_some()) {
            rows.push(row);
        }
    }
    Grid { rows }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_read_by_shortest_round_trip() {
        assert_eq!(float_text(0.1).unwrap(), "0.1");
        assert_eq!(float_text(1234.5).unwrap(), "1234.5");
        assert_eq!(float_text(-0.0).unwrap(), "0");
        assert_eq!(float_text(1e21).unwrap(), "1000000000000000000000");
        assert!(float_text(f64::NAN).is_err());
        let d = cell_text(&Data::DateTime(calamine::ExcelDateTime::new(
            46023.0,
            calamine::ExcelDateTimeType::DateTime,
            false,
        )))
        .unwrap();
        assert_eq!(d.as_deref(), Some("2026-01-01"));
    }

    #[test]
    fn csv_quotes_and_blank_lines() {
        let g = csv_grid("a,b\n\"x, y\",\"say \"\"hi\"\"\"\n\n,3\n");
        assert_eq!(g.rows.len(), 3);
        assert_eq!(g.cell(1, 0), Some("x, y"));
        assert_eq!(g.cell(1, 1), Some("say \"hi\""));
        assert_eq!(g.cell(2, 0), None);
        assert_eq!(g.cell(2, 1), Some("3"));
    }
}
