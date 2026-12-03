//! Error codes and the error value (spec 16).

use std::fmt;

/// Stable error codes. The string form (`FTERN_*`) never changes within a spec major version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Code {
    Parse,
    Name,
    Type,
    Unit,
    Currency,
    Shape,
    Replicate,
    Aggregate,
    Cycle,
    Statement,
    Limit,
    Domain,
    Grain,
    Missing,
    Blank,
    Lookup,
    DivZero,
    Overflow,
    Convergence,
    Check,
    Identity,
    Unbalanced,
    PeriodLock,
    VersionLock,
    Actuals,
    Account,
    Dimension,
    Reversal,
    Map,
    Tag,
    Policy,
    Rate,
    Overlap,
    PeriodAlign,
    Alloc,
    Weights,
    Breakback,
    Hold,
    Conflict,
    Provenance,
    LineageOff,
    Tamper,
    Schema,
    Io,
    Connect,
    Guard,
    Internal,
}

impl Code {
    pub const ALL: &'static [Code] = &[
        Code::Parse,
        Code::Name,
        Code::Type,
        Code::Unit,
        Code::Currency,
        Code::Shape,
        Code::Replicate,
        Code::Aggregate,
        Code::Cycle,
        Code::Statement,
        Code::Limit,
        Code::Domain,
        Code::Grain,
        Code::Missing,
        Code::Blank,
        Code::Lookup,
        Code::DivZero,
        Code::Overflow,
        Code::Convergence,
        Code::Check,
        Code::Identity,
        Code::Unbalanced,
        Code::PeriodLock,
        Code::VersionLock,
        Code::Actuals,
        Code::Account,
        Code::Dimension,
        Code::Reversal,
        Code::Map,
        Code::Tag,
        Code::Policy,
        Code::Rate,
        Code::Overlap,
        Code::PeriodAlign,
        Code::Alloc,
        Code::Weights,
        Code::Breakback,
        Code::Hold,
        Code::Conflict,
        Code::Provenance,
        Code::LineageOff,
        Code::Tamper,
        Code::Schema,
        Code::Io,
        Code::Connect,
        Code::Guard,
        Code::Internal,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Code::Parse => "FTERN_PARSE",
            Code::Name => "FTERN_NAME",
            Code::Type => "FTERN_TYPE",
            Code::Unit => "FTERN_UNIT",
            Code::Currency => "FTERN_CURRENCY",
            Code::Shape => "FTERN_SHAPE",
            Code::Replicate => "FTERN_REPLICATE",
            Code::Aggregate => "FTERN_AGGREGATE",
            Code::Cycle => "FTERN_CYCLE",
            Code::Statement => "FTERN_STATEMENT",
            Code::Limit => "FTERN_LIMIT",
            Code::Domain => "FTERN_DOMAIN",
            Code::Grain => "FTERN_GRAIN",
            Code::Missing => "FTERN_MISSING",
            Code::Blank => "FTERN_BLANK",
            Code::Lookup => "FTERN_LOOKUP",
            Code::DivZero => "FTERN_DIVZERO",
            Code::Overflow => "FTERN_OVERFLOW",
            Code::Convergence => "FTERN_CONVERGENCE",
            Code::Check => "FTERN_CHECK",
            Code::Identity => "FTERN_IDENTITY",
            Code::Unbalanced => "FTERN_UNBALANCED",
            Code::PeriodLock => "FTERN_PERIOD_LOCK",
            Code::VersionLock => "FTERN_VERSION_LOCK",
            Code::Actuals => "FTERN_ACTUALS",
            Code::Account => "FTERN_ACCOUNT",
            Code::Dimension => "FTERN_DIMENSION",
            Code::Reversal => "FTERN_REVERSAL",
            Code::Map => "FTERN_MAP",
            Code::Tag => "FTERN_TAG",
            Code::Policy => "FTERN_POLICY",
            Code::Rate => "FTERN_RATE",
            Code::Overlap => "FTERN_OVERLAP",
            Code::PeriodAlign => "FTERN_PERIOD_ALIGN",
            Code::Alloc => "FTERN_ALLOC",
            Code::Weights => "FTERN_WEIGHTS",
            Code::Breakback => "FTERN_BREAKBACK",
            Code::Hold => "FTERN_HOLD",
            Code::Conflict => "FTERN_CONFLICT",
            Code::Provenance => "FTERN_PROVENANCE",
            Code::LineageOff => "FTERN_LINEAGE_OFF",
            Code::Tamper => "FTERN_TAMPER",
            Code::Schema => "FTERN_SCHEMA",
            Code::Io => "FTERN_IO",
            Code::Connect => "FTERN_CONNECT",
            Code::Guard => "FTERN_GUARD",
            Code::Internal => "FTERN_INTERNAL",
        }
    }

    pub fn parse(s: &str) -> Option<Code> {
        Code::ALL.iter().copied().find(|c| c.as_str() == s)
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Where an error happened (spec 16 §2). Every field is optional.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct At {
    pub file: Option<String>,
    pub line: Option<u32>,
    pub col: Option<u32>,
    pub measure: Option<String>,
    pub version: Option<String>,
    pub entry: Option<String>,
    pub run: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub code: Code,
    pub message: String,
    pub at: Box<At>,
    /// Sample of failing cells or rows in canonical text form.
    pub cells: Vec<String>,
    pub fix: Option<String>,
}

impl Error {
    pub fn new(code: Code, message: impl Into<String>) -> Error {
        Error {
            code,
            message: message.into(),
            at: Box::default(),
            cells: Vec::new(),
            fix: None,
        }
    }
    pub fn fix(mut self, fix: impl Into<String>) -> Error {
        self.fix = Some(fix.into());
        self
    }
    pub fn measure(mut self, m: impl Into<String>) -> Error {
        if self.at.measure.is_none() {
            self.at.measure = Some(m.into());
        }
        self
    }
    pub fn version(mut self, v: impl Into<String>) -> Error {
        if self.at.version.is_none() {
            self.at.version = Some(v.into());
        }
        self
    }
    pub fn span(mut self, file: Option<&str>, line: u32, col: u32) -> Error {
        if self.at.line.is_none() {
            self.at.file = file.map(|s| s.to_string());
            self.at.line = Some(line);
            self.at.col = Some(col);
        }
        self
    }
    pub fn cell(mut self, c: impl Into<String>) -> Error {
        if self.cells.len() < 20 {
            self.cells.push(c.into());
        }
        self
    }
    pub fn cells(mut self, cs: impl IntoIterator<Item = String>) -> Error {
        for c in cs {
            self = self.cell(c);
        }
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ftern({}): {}", self.code, self.message)?;
        if let Some(m) = &self.at.measure {
            write!(f, " [measure {m}]")?;
        }
        if let (Some(l), Some(c)) = (self.at.line, self.at.col) {
            write!(f, " [{}:{}:{}]", self.at.file.as_deref().unwrap_or("<input>"), l, c)?;
        }
        if !self.cells.is_empty() {
            write!(f, " cells: {}", self.cells.join("; "))?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// Shorthand: `err(Code::Identity, "...")`.
pub fn err<T>(code: Code, msg: impl Into<String>) -> Result<T> {
    Err(Error::new(code, msg))
}
