//! Tern abstract syntax (spec 05 §4, §12).

use crate::lexer::Span;
use ftern_types::{Dec, UnitSig};

#[derive(Clone, Debug, Default)]
pub struct Model {
    pub tern_version: String,
    pub name: String,
    pub pack: Option<String>,
    pub decls: Vec<Decl>,
    /// File names by span file index.
    pub files: Vec<String>,
}

/// A literal used in declarations (calendar arguments, member attributes, settings).
#[derive(Clone, Debug, PartialEq)]
pub enum Lit {
    Num(Dec),
    Percent(Dec),
    Money(Dec, String),
    Qty(Dec, UnitSig),
    Str(String),
    Ident(String),
    Bool(bool),
    Date(String),
    At(String),
    List(Vec<Lit>),
    DayCount(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct CallLit {
    pub name: String,
    pub pos: Vec<Lit>,
    pub named: Vec<(String, Lit)>,
}

impl CallLit {
    pub fn get(&self, key: &str) -> Option<&Lit> {
        self.named.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TypeExpr {
    Number,
    Bool,
    Text,
    Date,
    Period,
    Timestamp,
    /// `money<CCY>[/unit]`: currency is a code, `Dim.attr`, or a type variable.
    Money {
        ccy: String,
        per: UnitSig,
    },
    Quantity(UnitSig),
    Member(String),
    FxRate(String, String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct DimRef {
    pub dim: String,
    pub level: Option<String>,
    pub via: Option<String>,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Class {
    Flow,
    Stock,
    Intensive,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Domain {
    Dense,
    Where(Expr),
    Within(String),
    Sparse,
}

#[derive(Clone, Debug)]
pub enum Decl {
    Calendar {
        name: String,
        call: CallLit,
        span: Span,
    },
    Time {
        name: String,
        calendar: String,
        secondary: bool,
        map: Option<String>,
        span: Span,
    },
    Unit {
        name: String,
        def: Option<(Dec, String)>,
        span: Span,
    },
    Currency {
        code: String,
        minor: u8,
        span: Span,
    },
    Dimension(DimDecl),
    Relation(RelDecl),
    Version(VersionDecl),
    Input(InputDecl),
    Measure(MeasureDecl),
    Check(CheckDecl),
    Fn(FnDecl),
    Solve(SolveDecl),
    Source {
        name: String,
        kind: String,
        arg: String,
        span: Span,
    },
    Statement(StatementDecl),
    Post(PostDecl),
    PeriodMap {
        name: String,
        from: String,
        to: String,
        source: String,
        span: Span,
    },
    Set {
        key: String,
        value: Lit,
        span: Span,
    },
}

#[derive(Clone, Debug, Default)]
pub struct DimDecl {
    pub name: String,
    pub literal_members: Vec<MemberLitDecl>,
    pub members_from: Option<MembersFrom>,
    pub attributes: Vec<(String, TypeExpr)>,
    pub levels: Vec<(String, String)>,
    pub hierarchies: Vec<(String, CallLit)>,
    pub default_hierarchy: Option<String>,
    pub ordered_by: Option<String>,
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MemberLitDecl {
    pub key: String,
    pub name: Option<String>,
    pub attrs: Vec<(String, Lit)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MembersFrom {
    /// `table` or `sql`
    pub kind: String,
    pub arg: String,
    pub key: String,
    pub name: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct RelDecl {
    pub name: String,
    pub dims: Vec<String>,
    pub from: Option<(String, String)>,
    pub attributes: Vec<(String, TypeExpr)>,
    pub unique_on: Vec<String>,
    pub rows: Vec<Vec<(String, Lit)>>,
    pub span: Span,
}

#[derive(Clone, Debug, Default)]
pub struct VersionDecl {
    pub name: String,
    pub kind: String,
    pub horizon: Option<(String, Option<String>)>,
    pub parent: Option<String>,
    pub actuals_through: Option<String>,
    pub opening: Option<String>,
    pub source: Option<CallLit>,
    pub role: Option<String>,
    pub rates: Option<String>,
    pub locked: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct InputDecl {
    pub name: String,
    pub ty: TypeExpr,
    pub over: Vec<DimRef>,
    pub domain: Domain,
    pub required: bool,
    pub default: Option<Expr>,
    pub range: Option<(Expr, Expr)>,
    pub class: Option<Class>,
    pub shared: bool,
    pub source: Option<(String, String)>,
    pub map_value: Option<String>,
    pub sums_to: Option<(Expr, String)>,
    pub signed_presentation: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct MeasureDecl {
    pub name: String,
    pub metric: bool,
    pub ty: Option<TypeExpr>,
    pub over: Option<Vec<DimRef>>,
    pub domain: Domain,
    pub class: Option<Class>,
    pub round: Option<(u8, Option<String>)>,
    pub format: Option<String>,
    pub expr: Expr,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct CheckDecl {
    pub name: String,
    pub expr: Expr,
    pub warn: bool,
    pub within_materiality: bool,
    pub message: Option<String>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct FnDecl {
    pub name: String,
    pub params: Vec<(String, TypeExpr)>,
    pub ret: TypeExpr,
    pub body: Expr,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct SolveDecl {
    pub name: String,
    pub max_iter: u32,
    pub tolerance: Option<Expr>,
    pub jacobi: bool,
    pub measures: Vec<MeasureDecl>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct StatementDecl {
    pub name: String,
    pub kind: String,
    pub book: Option<String>,
    pub lines: Vec<StatementLine>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum StatementLine {
    /// `line X = accounts(type: [...], tag: [...], cf_class: [...], keys: [...]) [except tag: [...]]`
    Accounts {
        name: String,
        select: CallLit,
        except: Option<CallLit>,
        span: Span,
    },
    /// `line X = <measure expr>`
    Measure {
        name: String,
        expr: Expr,
        span: Span,
    },
    Subtotal {
        name: String,
        expr: Expr,
        span: Span,
    },
    Metric {
        name: String,
        expr: Expr,
        format: Option<String>,
        span: Span,
    },
}

#[derive(Clone, Debug)]
pub struct PostDecl {
    pub measure: String,
    pub dr: Expr,
    pub cr: Expr,
    pub dims: Vec<String>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    pub kind: Box<ExprKind>,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Coalesce,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Arg {
    pub name: Option<String>,
    pub value: Expr,
    pub over: Option<Vec<DimRef>>,
    pub by: Option<Vec<DimRef>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Selector {
    /// `Dim:` or `Dim in`
    pub dim: Option<String>,
    pub is_in: bool,
    pub value: Expr,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ExprKind {
    Num(Dec),
    Percent(Dec),
    Money(Dec, String, UnitSig),
    Qty(Dec, UnitSig),
    Str(String),
    Bool(bool),
    Blank,
    Date(String),
    TimeLit(String),
    DayCount(String),
    /// `D."key"`
    MemberLit {
        dim: String,
        key: String,
    },
    Ref(String),
    /// `x.name`: an attribute, level, or unquoted member key (resolved by the checker).
    Attr(Expr, String),
    Neg(Expr),
    Not(Expr),
    Bin(BinOp, Expr, Expr),
    If {
        arms: Vec<(Expr, Expr)>,
        else_: Expr,
        lenient: bool,
    },
    Let {
        binds: Vec<(String, Expr)>,
        body: Expr,
    },
    Call {
        name: String,
        args: Vec<Arg>,
    },
    Index {
        base: Expr,
        sels: Vec<Selector>,
        lenient: bool,
    },
    IsBlank {
        e: Expr,
        not: bool,
    },
    In {
        e: Expr,
        list: Vec<Expr>,
    },
    List(Vec<Expr>),
    /// `1 year`, `1 quarter` (only in `ago`)
    Interval(Dec, String),
}
