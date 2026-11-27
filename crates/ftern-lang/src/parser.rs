//! Recursive-descent parser for Tern (spec 05 §12).

use crate::ast::*;
use crate::lexer::{Span, Tok, Token, lex};
use ftern_types::{Code, Dec, Error, Result, UnitSig};

const DECL_KW: &[&str] = &[
    "calendar",
    "time",
    "unit",
    "currency",
    "dimension",
    "relation",
    "version",
    "input",
    "measure",
    "metric",
    "check",
    "fn",
    "solve",
    "source",
    "statement",
    "post",
    "period_map",
    "set",
    "model",
    "uses",
    "import",
    "tern",
];

pub struct Parser {
    toks: Vec<Token>,
    pos: usize,
    /// Inside a `let` binding a bare `in` ends the binding; membership needs brackets there.
    no_in: bool,
    /// Expression nesting depth, capped so hostile input cannot exhaust the stack.
    depth: u32,
}

/// Deepest expression nesting the parser accepts (brackets, unary operators, `^`).
pub const MAX_DEPTH: u32 = 64;
/// Deepest expression tree accepted, counting operator chains (`a + b + …` nests left).
/// The checker and evaluator recurse over the tree, so this bounds their stack use.
pub const MAX_TREE_DEPTH: usize = 256;

fn chain_too_long() -> Error {
    Error::new(Code::Parse, format!("an operator chain is longer than {MAX_TREE_DEPTH} terms")).fix("Split it into several measures, or use sum(... over D).")
}

/// Depth of an expression tree, measured without recursion.
pub fn tree_depth<'a>(e: &'a Expr) -> usize {
    let mut max = 0;
    let mut stack: Vec<(&'a Expr, usize)> = vec![(e, 1)];
    while let Some((x, d)) = stack.pop() {
        max = max.max(d);
        let mut push = |c: &'a Expr| stack.push((c, d + 1));
        match &*x.kind {
            ExprKind::Attr(b, _) | ExprKind::Neg(b) | ExprKind::Not(b) => push(b),
            ExprKind::Bin(_, a, b) => {
                push(a);
                push(b);
            }
            ExprKind::If { arms, else_, .. } => {
                for (c, v) in arms {
                    push(c);
                    push(v);
                }
                push(else_);
            }
            ExprKind::Let { binds, body } => {
                for (_, v) in binds {
                    push(v);
                }
                push(body);
            }
            ExprKind::Call { args, .. } => {
                for a in args {
                    push(&a.value);
                }
            }
            ExprKind::Index { base, sels, .. } => {
                push(base);
                for s in sels {
                    push(&s.value);
                }
            }
            ExprKind::IsBlank { e, .. } => push(e),
            ExprKind::In { e, list } => {
                push(e);
                for v in list {
                    push(v);
                }
            }
            ExprKind::List(xs) => {
                for v in xs {
                    push(v);
                }
            }
            _ => {}
        }
    }
    max
}

pub fn parse_model_files(files: &[(String, String)]) -> Result<Model> {
    let mut m = Model::default();
    for (i, (name, src)) in files.iter().enumerate() {
        m.files.push(name.clone());
        let toks = lex(src, i as u32).map_err(|e| with_file(e, name))?;
        let mut p = Parser {
            toks,
            pos: 0,
            no_in: false,
            depth: 0,
        };
        p.file(&mut m).map_err(|e| with_file(e, name))?;
    }
    if m.tern_version.is_empty() {
        return Err(Error::new(Code::Parse, "the model has no `tern <version>` header").fix("Start model.tern with `tern 1.0` and `model <name>`."));
    }
    if m.tern_version != "1.0" {
        return Err(Error::new(Code::Parse, format!("unsupported Tern version {}", m.tern_version)));
    }
    Ok(m)
}

fn with_file(mut e: Error, name: &str) -> Error {
    if e.at.file.is_none() {
        e.at.file = Some(name.to_string());
    }
    e
}

/// Parse a standalone expression (queries, API calls).
pub fn parse_expr_str(src: &str) -> Result<Expr> {
    let toks = lex(src, crate::lexer::STANDALONE_FILE)?;
    let mut p = Parser {
        toks,
        pos: 0,
        no_in: false,
        depth: 0,
    };
    let e = p.expr()?;
    p.expect_eof()?;
    Ok(e)
}

/// A parsed query (spec 05 §11).
#[derive(Clone, Debug)]
pub struct Query {
    pub exprs: Vec<(String, Expr)>,
    pub by: Vec<DimRef>,
    pub filter: Option<Expr>,
    pub versions: Vec<String>,
    pub as_recorded: Option<String>,
    pub order_by: Vec<String>,
    pub limit: Option<usize>,
}

pub fn parse_query(src: &str) -> Result<Query> {
    let toks = lex(src, crate::lexer::STANDALONE_FILE)?;
    let mut p = Parser {
        toks,
        pos: 0,
        no_in: false,
        depth: 0,
    };
    p.eat_kw("query");
    let mut exprs = Vec::new();
    loop {
        let start = p.pos;
        let e = p.expr()?;
        let label = if p.eat_kw("as") { p.ident()? } else { p.text_of(start, p.pos) };
        exprs.push((label, e));
        if !p.eat_sym(",") {
            break;
        }
    }
    let mut q = Query {
        exprs,
        by: vec![],
        filter: None,
        versions: vec![],
        as_recorded: None,
        order_by: vec![],
        limit: None,
    };
    loop {
        if p.eat_kw("by") {
            q.by = p.dimref_list_bare()?;
        } else if p.eat_kw("where") {
            q.filter = Some(p.expr()?);
        } else if p.eat_kw("for") {
            p.expect_kw("Version")?;
            p.expect_kw("in")?;
            p.expect_sym("(")?;
            loop {
                q.versions.push(p.ident()?);
                if !p.eat_sym(",") {
                    break;
                }
            }
            p.expect_sym(")")?;
        } else if p.eat_kw("as_recorded") {
            q.as_recorded = Some(p.string_or_ident()?);
        } else if p.eat_kw("order") {
            p.expect_kw("by")?;
            loop {
                q.order_by.push(p.ident()?);
                if !p.eat_sym(",") {
                    break;
                }
            }
        } else if p.eat_kw("limit") {
            q.limit = Some(p.number()?.to_i64().unwrap_or(0).max(0) as usize);
        } else {
            break;
        }
    }
    p.expect_eof()?;
    Ok(q)
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos].tok
    }
    fn peek_at(&self, k: usize) -> &Tok {
        &self.toks[(self.pos + k).min(self.toks.len() - 1)].tok
    }
    fn span(&self) -> Span {
        self.toks[self.pos].span
    }
    fn prev_span(&self) -> Span {
        self.toks[self.pos.saturating_sub(1)].span
    }
    fn bump(&mut self) -> Token {
        let t = self.toks[self.pos].clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }
    fn text_of(&self, a: usize, b: usize) -> String {
        let mut s = String::new();
        for k in a..b {
            let t = &self.toks[k];
            if k > a && t.span.start > self.toks[k - 1].span.end {
                s.push(' ');
            }
            s.push_str(&match &t.tok {
                Tok::Ident(x) | Tok::Number(x) | Tok::Date(x) | Tok::DayCount(x) => x.clone(),
                Tok::Quoted(x) => format!("`{x}`"),
                Tok::Percent(x) => format!("{x}%"),
                Tok::Str(x) => format!("{x:?}"),
                Tok::At(x) => format!("@{x}"),
                Tok::Sym(x) => x.to_string(),
                Tok::Eof => String::new(),
            });
        }
        s
    }
    fn error(&self, msg: impl Into<String>) -> Error {
        let s = self.span();
        Error::new(Code::Parse, msg).span(None, s.line, s.col)
    }
    fn is_kw(&self, kw: &str) -> bool {
        matches!(self.peek(), Tok::Ident(x) if x == kw)
    }
    fn eat_kw(&mut self, kw: &str) -> bool {
        if self.is_kw(kw) {
            self.bump();
            true
        } else {
            false
        }
    }
    fn expect_kw(&mut self, kw: &str) -> Result<()> {
        if self.eat_kw(kw) {
            Ok(())
        } else {
            Err(self.error(format!("expected `{kw}`, found {}", self.describe())))
        }
    }
    fn is_sym(&self, s: &str) -> bool {
        matches!(self.peek(), Tok::Sym(x) if *x == s)
    }
    fn eat_sym(&mut self, s: &str) -> bool {
        if self.is_sym(s) {
            self.bump();
            true
        } else {
            false
        }
    }
    fn expect_sym(&mut self, s: &str) -> Result<()> {
        if self.eat_sym(s) {
            Ok(())
        } else {
            Err(self.error(format!("expected `{s}`, found {}", self.describe())))
        }
    }
    fn expect_eof(&self) -> Result<()> {
        if matches!(self.peek(), Tok::Eof) {
            Ok(())
        } else {
            Err(self.error(format!("unexpected {}", self.describe())))
        }
    }
    fn describe(&self) -> String {
        match self.peek() {
            Tok::Eof => "end of input".into(),
            Tok::Ident(x) => format!("`{x}`"),
            Tok::Sym(x) => format!("`{x}`"),
            t => format!("{t:?}"),
        }
    }
    fn ident(&mut self) -> Result<String> {
        match self.peek().clone() {
            Tok::Ident(x) | Tok::Quoted(x) => {
                self.bump();
                Ok(x)
            }
            _ => Err(self.error(format!("expected a name, found {}", self.describe()))),
        }
    }
    fn string(&mut self) -> Result<String> {
        match self.peek().clone() {
            Tok::Str(x) => {
                self.bump();
                Ok(x)
            }
            _ => Err(self.error(format!("expected a string, found {}", self.describe()))),
        }
    }
    fn string_or_ident(&mut self) -> Result<String> {
        match self.peek().clone() {
            Tok::Str(x) | Tok::Ident(x) | Tok::Quoted(x) | Tok::Date(x) => {
                self.bump();
                Ok(x)
            }
            Tok::Number(x) => {
                self.bump();
                Ok(x)
            }
            _ => Err(self.error(format!("expected a name or string, found {}", self.describe()))),
        }
    }
    /// `a.b.c` joined with dots.
    fn qname(&mut self) -> Result<String> {
        let mut s = self.ident()?;
        while self.is_sym(".") && matches!(self.peek_at(1), Tok::Ident(_)) {
            self.bump();
            s.push('.');
            s.push_str(&self.ident()?);
        }
        Ok(s)
    }
    fn number(&mut self) -> Result<Dec> {
        let neg = self.eat_sym("-");
        match self.peek().clone() {
            Tok::Number(x) => {
                self.bump();
                let d = Dec::parse(&x)?;
                Ok(if neg { d.neg() } else { d })
            }
            _ => Err(self.error(format!("expected a number, found {}", self.describe()))),
        }
    }
    fn adjacent(&self) -> bool {
        self.pos > 0 && self.toks[self.pos - 1].span.end == self.toks[self.pos].span.start
    }
    fn same_line(&self) -> bool {
        self.pos > 0 && self.toks[self.pos - 1].span.line == self.toks[self.pos].span.line
    }
    fn at_decl_start(&self) -> bool {
        matches!(self.peek(), Tok::Ident(x) if DECL_KW.contains(&x.as_str())) || matches!(self.peek(), Tok::Eof)
    }

    /// Unit text right after a number on the same line: `seat`, `USD/seat`, `hour/head`.
    fn unit_after_number(&mut self) -> Option<(String, UnitSig)> {
        let Tok::Ident(first) = self.peek().clone() else { return None };
        if !self.same_line() || DECL_KW.contains(&first.as_str()) || is_reserved(&first) {
            return None;
        }
        self.bump();
        let mut rest = UnitSig::none();
        while (self.is_sym("/") || self.is_sym("*")) && self.adjacent() {
            let div = self.is_sym("/");
            if !matches!(self.peek_at(1), Tok::Ident(_)) || self.toks[self.pos].span.end != self.toks[self.pos + 1].span.start {
                break;
            }
            self.bump();
            let Ok(u) = self.ident() else { break };
            rest = if div { rest.div(&UnitSig::of(&u)) } else { rest.mul(&UnitSig::of(&u)) };
        }
        Some((first, rest))
    }

    fn num_with_unit(&mut self, d: Dec) -> ExprKind {
        match self.unit_after_number() {
            Some((u, rest)) if ftern_types::currency::is_code(&u) => ExprKind::Money(d, u, rest),
            Some((u, rest)) => ExprKind::Qty(d, UnitSig::of(&u).mul(&rest)),
            None => ExprKind::Num(d),
        }
    }

    // ---------- files and declarations ----------

    fn file(&mut self, m: &mut Model) -> Result<()> {
        loop {
            let span = self.span();
            if matches!(self.peek(), Tok::Eof) {
                return Ok(());
            }
            let kw = match self.peek().clone() {
                Tok::Ident(k) => k,
                _ => return Err(self.error(format!("expected a declaration, found {}", self.describe()))),
            };
            self.bump();
            match kw.as_str() {
                "tern" => {
                    m.tern_version = match self.bump().tok {
                        Tok::Number(x) => x,
                        _ => return Err(self.error("expected a version number after `tern`")),
                    }
                }
                "model" => m.name = self.ident()?,
                "uses" => {
                    self.expect_kw("pack")?;
                    m.pack = Some(self.ident()?);
                }
                "import" => {
                    self.string()?;
                }
                "calendar" => {
                    let name = self.ident()?;
                    self.expect_sym("=")?;
                    let call = self.call_lit()?;
                    m.decls.push(Decl::Calendar { name, call, span });
                }
                "time" => {
                    let name = self.ident()?;
                    self.expect_sym("=")?;
                    let calendar = self.ident()?;
                    let secondary = self.eat_kw("secondary");
                    let map = if self.eat_kw("map") { Some(self.ident()?) } else { None };
                    m.decls.push(Decl::Time {
                        name,
                        calendar,
                        secondary,
                        map,
                        span,
                    });
                }
                "unit" => {
                    let name = self.ident()?;
                    let def = if self.eat_sym("=") {
                        let n = self.number()?;
                        Some((n, self.ident()?))
                    } else {
                        None
                    };
                    m.decls.push(Decl::Unit { name, def, span });
                }
                "currency" => {
                    let code = self.ident()?;
                    self.expect_kw("minor")?;
                    let minor = self.number()?.to_i64().unwrap_or(-1);
                    if !(0..=18).contains(&minor) {
                        return Err(self.error("minor unit must be 0..18"));
                    }
                    m.decls.push(Decl::Currency {
                        code,
                        minor: minor as u8,
                        span,
                    });
                }
                "dimension" => m.decls.push(Decl::Dimension(self.dimension(span)?)),
                "relation" => m.decls.push(Decl::Relation(self.relation(span)?)),
                "version" => m.decls.push(Decl::Version(self.version(span)?)),
                "input" => m.decls.push(Decl::Input(self.input(span)?)),
                "measure" => m.decls.push(Decl::Measure(self.measure(span, false)?)),
                "metric" => m.decls.push(Decl::Measure(self.measure(span, true)?)),
                "check" => {
                    let name = self.ident()?;
                    self.expect_sym(":")?;
                    let expr = self.expr()?;
                    let mut c = CheckDecl {
                        name,
                        expr,
                        warn: false,
                        within_materiality: false,
                        message: None,
                        span,
                    };
                    loop {
                        if self.eat_kw("severity") {
                            c.warn = self.ident()? == "warn";
                        } else if self.eat_kw("within") {
                            self.expect_kw("materiality")?;
                            c.within_materiality = true;
                        } else if self.eat_kw("message") {
                            c.message = Some(self.string()?);
                        } else {
                            break;
                        }
                    }
                    m.decls.push(Decl::Check(c));
                }
                "fn" => {
                    let name = self.ident()?;
                    self.expect_sym("(")?;
                    let mut params = Vec::new();
                    if !self.is_sym(")") {
                        loop {
                            let p = self.ident()?;
                            self.expect_sym(":")?;
                            params.push((p, self.type_expr()?));
                            if !self.eat_sym(",") {
                                break;
                            }
                        }
                    }
                    self.expect_sym(")")?;
                    self.expect_sym("->")?;
                    let ret = self.type_expr()?;
                    self.expect_sym("=")?;
                    let body = self.expr()?;
                    m.decls.push(Decl::Fn(FnDecl { name, params, ret, body, span }));
                }
                "solve" => m.decls.push(Decl::Solve(self.solve(span)?)),
                "source" => {
                    let name = self.qname()?;
                    self.expect_sym("=")?;
                    let kind = self.ident()?;
                    let arg = self.string_or_ident()?;
                    if self.eat_sym("(") {
                        while !self.eat_sym(")") {
                            if matches!(self.peek(), Tok::Eof) {
                                return Err(self.error("unclosed source options"));
                            }
                            self.bump();
                        }
                    }
                    m.decls.push(Decl::Source { name, kind, arg, span });
                }
                "statement" => m.decls.push(Decl::Statement(self.statement(span)?)),
                "post" => {
                    let measure = self.ident()?;
                    self.expect_kw("dr")?;
                    let dr = self.expr()?;
                    self.expect_kw("cr")?;
                    let cr = self.expr()?;
                    let mut dims = Vec::new();
                    if self.eat_kw("dims") {
                        self.expect_sym("[")?;
                        while !self.eat_sym("]") {
                            dims.push(self.ident()?);
                            self.eat_sym(",");
                        }
                    }
                    m.decls.push(Decl::Post(PostDecl { measure, dr, cr, dims, span }));
                }
                "period_map" => {
                    let name = self.ident()?;
                    self.expect_kw("from")?;
                    let from = self.ident()?;
                    self.expect_kw("to")?;
                    let to = self.ident()?;
                    self.expect_sym("=")?;
                    self.eat_kw("table");
                    let source = self.qname()?;
                    m.decls.push(Decl::PeriodMap { name, from, to, source, span });
                }
                "set" => {
                    let key = self.ident()?;
                    self.expect_sym("=")?;
                    let value = self.lit()?;
                    m.decls.push(Decl::Set { key, value, span });
                }
                other => {
                    self.pos -= 1;
                    return Err(self.error(format!("unknown declaration `{other}`")));
                }
            }
        }
    }

    fn lit(&mut self) -> Result<Lit> {
        let neg = self.is_sym("-") && matches!(self.peek_at(1), Tok::Number(_) | Tok::Percent(_));
        if neg {
            self.bump();
        }
        let t = self.peek().clone();
        let l = match t {
            Tok::Number(x) => {
                self.bump();
                let mut d = Dec::parse(&x)?;
                if neg {
                    d = d.neg();
                }
                match self.num_with_unit(d) {
                    ExprKind::Money(d, c, per) if per.is_none() => Lit::Money(d, c),
                    ExprKind::Qty(d, u) => Lit::Qty(d, u),
                    ExprKind::Num(d) => Lit::Num(d),
                    _ => return Err(self.error("a price literal is not allowed here")),
                }
            }
            Tok::Percent(x) => {
                self.bump();
                let d = Dec::parse(&x)?.div_at(&Dec::from_i64(100), Dec::parse(&x)?.scale() + 2, ftern_types::Rounding::HalfEven)?;
                Lit::Percent(if neg { d.neg() } else { d })
            }
            Tok::Str(x) => {
                self.bump();
                Lit::Str(x)
            }
            Tok::Date(x) => {
                self.bump();
                Lit::Date(x)
            }
            Tok::At(x) => {
                self.bump();
                Lit::At(x)
            }
            Tok::DayCount(x) => {
                self.bump();
                Lit::DayCount(x)
            }
            Tok::Sym("[") => {
                self.bump();
                let mut v = Vec::new();
                while !self.eat_sym("]") {
                    v.push(self.lit()?);
                    if !self.eat_sym(",") {
                        self.expect_sym("]")?;
                        break;
                    }
                }
                Lit::List(v)
            }
            Tok::Ident(x) if x == "true" || x == "false" => {
                self.bump();
                Lit::Bool(x == "true")
            }
            Tok::Ident(x) if ftern_types::currency::is_code(&x) && matches!(self.peek_at(1), Tok::Number(_)) => {
                self.bump();
                let d = self.number()?;
                Lit::Money(d, x)
            }
            Tok::Ident(_) | Tok::Quoted(_) => {
                let mut s = self.qname()?;
                // `table ref.x`: a word followed by a name on the same line.
                while matches!(self.peek(), Tok::Ident(_)) && self.same_line() && !self.is_kw("of") && !self.at_decl_start() {
                    s.push(' ');
                    s.push_str(&self.qname()?);
                }
                Lit::Ident(s)
            }
            _ => return Err(self.error(format!("expected a literal, found {}", self.describe()))),
        };
        Ok(l)
    }

    fn call_lit(&mut self) -> Result<CallLit> {
        let name = self.ident()?;
        let mut c = CallLit {
            name,
            pos: vec![],
            named: vec![],
        };
        if self.eat_sym("(") {
            while !self.eat_sym(")") {
                if matches!(self.peek(), Tok::Ident(_)) && matches!(self.peek_at(1), Tok::Sym(":")) {
                    let k = self.ident()?;
                    self.bump();
                    c.named.push((k, self.lit()?));
                } else {
                    c.pos.push(self.lit()?);
                }
                if !self.eat_sym(",") {
                    self.expect_sym(")")?;
                    break;
                }
            }
        }
        Ok(c)
    }

    fn type_expr(&mut self) -> Result<TypeExpr> {
        let t = self.ident()?;
        Ok(match t.as_str() {
            "number" => TypeExpr::Number,
            "bool" => TypeExpr::Bool,
            "text" => TypeExpr::Text,
            "date" => TypeExpr::Date,
            "period" => TypeExpr::Period,
            "timestamp" => TypeExpr::Timestamp,
            "money" => {
                self.expect_sym("<")?;
                let ccy = self.qname()?;
                self.expect_sym(">")?;
                let mut per = UnitSig::none();
                while (self.is_sym("/") || self.is_sym("*")) && matches!(self.peek_at(1), Tok::Ident(_)) && self.same_line() {
                    let div = self.is_sym("/");
                    self.bump();
                    let u = UnitSig::of(&self.ident()?);
                    per = if div { per.div(&u) } else { per.mul(&u) };
                }
                TypeExpr::Money { ccy, per }
            }
            "quantity" => {
                self.expect_sym("<")?;
                let mut u = UnitSig::of(&self.ident()?);
                while self.is_sym("/") || self.is_sym("*") {
                    let div = self.is_sym("/");
                    self.bump();
                    let x = UnitSig::of(&self.ident()?);
                    u = if div { u.div(&x) } else { u.mul(&x) };
                }
                self.expect_sym(">")?;
                TypeExpr::Quantity(u)
            }
            "member" => {
                self.expect_sym("<")?;
                let d = self.ident()?;
                self.expect_sym(">")?;
                TypeExpr::Member(d)
            }
            "fx_rate" => {
                self.expect_sym("<")?;
                let a = self.ident()?;
                self.expect_sym("/")?;
                let b = self.ident()?;
                self.expect_sym(">")?;
                TypeExpr::FxRate(a, b)
            }
            other => return Err(self.error(format!("unknown type `{other}`"))),
        })
    }

    fn dimref(&mut self) -> Result<DimRef> {
        let span = self.span();
        let dim = self.ident()?;
        let mut level = None;
        if self.is_sym(".") && matches!(self.peek_at(1), Tok::Ident(_) | Tok::Quoted(_)) {
            self.bump();
            level = Some(self.ident()?);
        }
        let mut via = None;
        if self.eat_kw("via") {
            let h = self.ident()?;
            via = Some(h);
            if self.eat_sym(".") {
                level = Some(self.ident()?);
            }
        }
        Ok(DimRef { dim, level, via, span })
    }

    fn dimref_list(&mut self) -> Result<Vec<DimRef>> {
        self.expect_sym("[")?;
        let mut v = Vec::new();
        while !self.eat_sym("]") {
            v.push(self.dimref()?);
            if !self.eat_sym(",") {
                self.expect_sym("]")?;
                break;
            }
        }
        Ok(v)
    }

    fn dimref_list_bare(&mut self) -> Result<Vec<DimRef>> {
        if self.is_sym("[") {
            return self.dimref_list();
        }
        let mut v = vec![self.dimref()?];
        while self.is_sym(",") && matches!(self.peek_at(1), Tok::Ident(_) | Tok::Quoted(_)) && !matches!(self.peek_at(2), Tok::Sym(":") | Tok::Sym("(")) {
            if let Tok::Ident(k) = self.peek_at(1)
                && matches!(k.as_str(), "where" | "for" | "order" | "limit" | "as_recorded")
            {
                break;
            }
            self.bump();
            v.push(self.dimref()?);
        }
        Ok(v)
    }

    fn domain(&mut self) -> Result<Domain> {
        if self.eat_kw("where") {
            Ok(Domain::Where(self.expr()?))
        } else if self.eat_kw("within") {
            Ok(Domain::Within(self.ident()?))
        } else if self.eat_kw("sparse") {
            Ok(Domain::Sparse)
        } else {
            Ok(Domain::Dense)
        }
    }

    fn class(&mut self) -> Option<Class> {
        if self.eat_kw("stock") || self.eat_kw("balance") {
            Some(Class::Stock)
        } else if self.eat_kw("flow") {
            Some(Class::Flow)
        } else if self.eat_kw("intensive") {
            Some(Class::Intensive)
        } else {
            None
        }
    }

    fn dimension(&mut self, span: Span) -> Result<DimDecl> {
        let mut d = DimDecl {
            name: self.ident()?,
            span,
            ..Default::default()
        };
        self.expect_sym("{")?;
        while !self.eat_sym("}") {
            let kw = self.ident()?;
            match kw.as_str() {
                "members" => {
                    if self.eat_kw("from") {
                        let kind = self.ident()?;
                        let arg = if kind == "sql" { self.string()? } else { self.qname()? };
                        self.expect_kw("key")?;
                        let key = self.ident()?;
                        let name = if self.eat_kw("name") { Some(self.ident()?) } else { None };
                        self.eat_kw("label");
                        d.members_from = Some(MembersFrom { kind, arg, key, name });
                    } else {
                        self.expect_sym("[")?;
                        while !self.eat_sym("]") {
                            let key = self.string_or_ident()?;
                            d.literal_members.push(MemberLitDecl {
                                key,
                                name: None,
                                attrs: vec![],
                            });
                            if !self.eat_sym(",") {
                                self.expect_sym("]")?;
                                break;
                            }
                        }
                    }
                }
                "member" => {
                    let key = self.string_or_ident()?;
                    let name = if self.eat_kw("name") { Some(self.string()?) } else { None };
                    let mut attrs = Vec::new();
                    if self.eat_sym("{") {
                        while !self.eat_sym("}") {
                            let k = self.ident()?;
                            self.expect_sym(":")?;
                            attrs.push((k, self.lit()?));
                            if !self.eat_sym(",") {
                                self.expect_sym("}")?;
                                break;
                            }
                        }
                    }
                    d.literal_members.push(MemberLitDecl { key, name, attrs });
                }
                "attribute" => {
                    let n = self.ident()?;
                    self.expect_sym(":")?;
                    d.attributes.push((n, self.type_expr()?));
                }
                "level" => {
                    let n = self.ident()?;
                    self.expect_sym("=")?;
                    d.levels.push((n, self.ident()?));
                }
                "hierarchy" => {
                    let n = self.ident()?;
                    self.expect_sym("=")?;
                    d.hierarchies.push((n, self.call_lit()?));
                }
                "default" => {
                    self.expect_kw("hierarchy")?;
                    d.default_hierarchy = Some(self.ident()?);
                }
                "ordered" => {
                    self.expect_kw("by")?;
                    d.ordered_by = Some(self.ident()?);
                }
                "valid" => {
                    self.expect_kw("from")?;
                    d.valid_from = Some(self.ident()?);
                    if self.eat_kw("to") {
                        d.valid_to = Some(self.ident()?);
                    }
                }
                other => {
                    self.pos -= 1;
                    return Err(self.error(format!("unknown dimension item `{other}`")));
                }
            }
            self.eat_sym(";");
        }
        Ok(d)
    }

    fn relation(&mut self, span: Span) -> Result<RelDecl> {
        let mut r = RelDecl {
            name: self.ident()?,
            span,
            ..Default::default()
        };
        self.expect_sym("(")?;
        while !self.eat_sym(")") {
            r.dims.push(self.ident()?);
            self.eat_sym(",");
        }
        self.expect_sym("{")?;
        while !self.eat_sym("}") {
            let kw = self.ident()?;
            match kw.as_str() {
                "from" => {
                    let kind = self.ident()?;
                    let arg = if kind == "sql" { self.string()? } else { self.qname()? };
                    r.from = Some((kind, arg));
                }
                "attribute" => {
                    let n = self.ident()?;
                    self.expect_sym(":")?;
                    r.attributes.push((n, self.type_expr()?));
                }
                "unique" => {
                    self.expect_kw("on")?;
                    self.expect_sym("(")?;
                    while !self.eat_sym(")") {
                        r.unique_on.push(self.ident()?);
                        self.eat_sym(",");
                    }
                }
                "row" => {
                    self.expect_sym("{")?;
                    let mut row = Vec::new();
                    while !self.eat_sym("}") {
                        let k = self.ident()?;
                        self.expect_sym(":")?;
                        row.push((k, self.lit()?));
                        self.eat_sym(",");
                    }
                    r.rows.push(row);
                }
                other => {
                    self.pos -= 1;
                    return Err(self.error(format!("unknown relation item `{other}`")));
                }
            }
            self.eat_sym(";");
        }
        Ok(r)
    }

    fn time_range(&mut self) -> Result<(String, Option<String>)> {
        let a = match self.bump().tok {
            Tok::At(x) => x,
            _ => return Err(self.error("expected a time literal like @FY26")),
        };
        let b = if self.eat_sym("..") {
            match self.bump().tok {
                Tok::At(x) => Some(x),
                _ => return Err(self.error("expected a time literal after `..`")),
            }
        } else {
            None
        };
        Ok((a, b))
    }

    fn version(&mut self, span: Span) -> Result<VersionDecl> {
        let mut v = VersionDecl {
            name: self.ident()?,
            span,
            ..Default::default()
        };
        self.expect_kw("kind")?;
        v.kind = self.ident()?;
        loop {
            if self.eat_kw("horizon") {
                v.horizon = Some(self.time_range()?);
            } else if self.eat_kw("parent") {
                v.parent = Some(self.ident()?);
            } else if self.eat_kw("actuals_through") {
                v.actuals_through = Some(self.time_range()?.0);
            } else if self.eat_kw("opening") {
                v.opening = Some(self.ident()?);
            } else if self.eat_kw("source") {
                v.source = Some(self.call_lit()?);
            } else if self.eat_kw("role") {
                v.role = Some(self.ident()?);
            } else if self.eat_kw("rates") {
                v.rates = Some(self.ident()?);
            } else if self.eat_kw("locked") {
                v.locked = true;
            } else {
                break;
            }
        }
        Ok(v)
    }

    fn input(&mut self, span: Span) -> Result<InputDecl> {
        let name = self.ident()?;
        self.expect_sym(":")?;
        let ty = self.type_expr()?;
        self.expect_kw("over")?;
        let over = self.dimref_list()?;
        let domain = self.domain()?;
        let mut i = InputDecl {
            name,
            ty,
            over,
            domain,
            required: false,
            default: None,
            range: None,
            class: None,
            shared: false,
            source: None,
            map_value: None,
            sums_to: None,
            signed_presentation: false,
            span,
        };
        loop {
            if self.eat_kw("required") {
                i.required = true;
            } else if self.eat_kw("default") {
                i.default = Some(self.expr()?);
            } else if self.eat_kw("range") {
                let lo = self.expr()?;
                self.expect_sym("..")?;
                i.range = Some((lo, self.expr()?));
            } else if let Some(c) = self.class() {
                i.class = Some(c);
            } else if self.eat_kw("versioned") {
                i.shared = false;
            } else if self.eat_kw("shared") {
                i.shared = true;
            } else if self.eat_kw("source") {
                let kind = self.qname()?;
                let arg = if self.eat_sym("(") {
                    let mut a = String::new();
                    while !self.eat_sym(")") {
                        if matches!(self.peek(), Tok::Eof) {
                            return Err(self.error("unclosed source arguments"));
                        }
                        let t = self.bump();
                        if let Tok::Ident(x) | Tok::Str(x) = t.tok
                            && !matches!(self.peek(), Tok::Sym(":"))
                        {
                            a = x;
                        }
                    }
                    a
                } else {
                    self.string_or_ident()?
                };
                i.source = Some((kind, arg));
            } else if self.eat_kw("map") {
                self.expect_kw("value")?;
                i.map_value = Some(self.ident()?);
            } else if self.eat_kw("sums_to") {
                let e = self.expr()?;
                self.expect_kw("along")?;
                i.sums_to = Some((e, self.ident()?));
            } else if self.eat_kw("signed") {
                i.signed_presentation = self.ident()? == "presentation";
            } else {
                break;
            }
        }
        Ok(i)
    }

    fn measure(&mut self, span: Span, metric: bool) -> Result<MeasureDecl> {
        let name = self.ident()?;
        let ty = if self.eat_sym(":") { Some(self.type_expr()?) } else { None };
        let over = if self.eat_kw("over") { Some(self.dimref_list()?) } else { None };
        let domain = self.domain()?;
        let mut class = None;
        let mut round = None;
        let mut format = None;
        loop {
            if let Some(c) = self.class() {
                class = Some(c);
            } else if self.eat_kw("round") {
                let n = self.number()?.to_i64().unwrap_or(0).clamp(0, 38) as u8;
                let mode = if matches!(self.peek(), Tok::Ident(x) if ftern_types::Rounding::parse(x).is_some()) {
                    Some(self.ident()?)
                } else {
                    None
                };
                round = Some((n, mode));
            } else if self.eat_kw("format") {
                format = Some(self.ident()?);
            } else {
                break;
            }
        }
        self.expect_sym("=")?;
        let expr = self.expr()?;
        if self.eat_kw("format") {
            format = Some(self.ident()?);
        }
        Ok(MeasureDecl {
            name,
            metric,
            ty,
            over,
            domain,
            class,
            round,
            format,
            expr,
            span,
        })
    }

    fn solve(&mut self, span: Span) -> Result<SolveDecl> {
        let name = self.ident()?;
        let mut s = SolveDecl {
            name,
            max_iter: 100,
            tolerance: None,
            jacobi: false,
            measures: vec![],
            span,
        };
        loop {
            if self.eat_kw("max_iter") {
                s.max_iter = self.number()?.to_i64().unwrap_or(100).clamp(1, 100_000) as u32;
            } else if self.eat_kw("tolerance") {
                s.tolerance = Some(self.expr()?);
            } else if self.eat_kw("method") {
                s.jacobi = self.ident()? == "jacobi";
            } else {
                break;
            }
        }
        self.expect_sym("{")?;
        while !self.eat_sym("}") {
            let sp = self.span();
            self.expect_kw("measure")?;
            s.measures.push(self.measure(sp, false)?);
        }
        Ok(s)
    }

    fn statement(&mut self, span: Span) -> Result<StatementDecl> {
        let name = self.ident()?;
        self.expect_kw("kind")?;
        let kind = self.ident()?;
        let book = if self.eat_kw("book") { Some(self.ident()?) } else { None };
        let mut lines = Vec::new();
        self.expect_sym("{")?;
        while !self.eat_sym("}") {
            let sp = self.span();
            let kw = self.ident()?;
            let n = self.ident()?;
            self.expect_sym("=")?;
            match kw.as_str() {
                "line" if self.is_kw("accounts") && matches!(self.peek_at(1), Tok::Sym("(")) => {
                    let select = self.call_lit()?;
                    let except = if self.eat_kw("except") {
                        let mut c = CallLit {
                            name: "except".into(),
                            pos: vec![],
                            named: vec![],
                        };
                        loop {
                            let k = self.ident()?;
                            self.expect_sym(":")?;
                            c.named.push((k, self.lit()?));
                            if !self.eat_sym(",") {
                                break;
                            }
                        }
                        Some(c)
                    } else {
                        None
                    };
                    lines.push(StatementLine::Accounts {
                        name: n,
                        select,
                        except,
                        span: sp,
                    });
                }
                "line" => lines.push(StatementLine::Measure {
                    name: n,
                    expr: self.expr()?,
                    span: sp,
                }),
                "subtotal" => lines.push(StatementLine::Subtotal {
                    name: n,
                    expr: self.expr()?,
                    span: sp,
                }),
                "metric" => {
                    let expr = self.expr()?;
                    let format = if self.eat_kw("format") { Some(self.ident()?) } else { None };
                    lines.push(StatementLine::Metric {
                        name: n,
                        expr,
                        format,
                        span: sp,
                    });
                }
                other => return Err(self.error(format!("unknown statement item `{other}`"))),
            }
            self.eat_sym(";");
        }
        Ok(StatementDecl { name, kind, book, lines, span })
    }

    // ---------- expressions ----------

    fn mk(&self, kind: ExprKind, span: Span) -> Expr {
        Expr { kind: Box::new(kind), span }
    }

    fn enter(&mut self) -> Result<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(Error::new(Code::Parse, format!("expressions nest more than {MAX_DEPTH} deep")));
        }
        Ok(())
    }

    pub fn expr(&mut self) -> Result<Expr> {
        self.enter()?;
        let saved = self.no_in;
        self.no_in = false;
        let r = self.expr_inner();
        self.no_in = saved;
        self.depth -= 1;
        let e = r?;
        if self.depth == 0 && tree_depth(&e) > MAX_TREE_DEPTH {
            return Err(Error::new(Code::Parse, format!("an expression is more than {MAX_TREE_DEPTH} levels deep")).fix("Split it into several measures."));
        }
        Ok(e)
    }

    fn expr_inner(&mut self) -> Result<Expr> {
        let span = self.span();
        if self.is_kw("if") {
            self.bump();
            let lenient = self.is_sym("?") && self.adjacent();
            if lenient {
                self.bump();
            }
            let mut arms = Vec::new();
            let c = self.expr()?;
            self.expect_kw("then")?;
            arms.push((c, self.expr()?));
            while self.eat_kw("elif") {
                let c = self.expr()?;
                self.expect_kw("then")?;
                arms.push((c, self.expr()?));
            }
            self.expect_kw("else")?;
            let else_ = self.expr()?;
            return Ok(self.mk(ExprKind::If { arms, else_, lenient }, span));
        }
        if self.is_kw("case") {
            self.bump();
            let subject = self.or()?;
            let mut arms = Vec::new();
            while self.eat_kw("when") {
                let v = self.or()?;
                self.expect_kw("then")?;
                let r = self.expr()?;
                arms.push((self.mk(ExprKind::Bin(BinOp::Eq, subject.clone(), v), span), r));
            }
            self.expect_kw("else")?;
            let else_ = self.expr()?;
            self.eat_kw("end");
            return Ok(self.mk(ExprKind::If { arms, else_, lenient: false }, span));
        }
        if self.is_kw("let") {
            self.bump();
            let mut binds = Vec::new();
            loop {
                let n = self.ident()?;
                self.expect_sym("=")?;
                let saved = self.no_in;
                self.no_in = true;
                let value = self.or();
                self.no_in = saved;
                binds.push((n, value?));
                if !self.eat_sym(",") {
                    break;
                }
            }
            self.expect_kw("in")?;
            let body = self.expr()?;
            return Ok(self.mk(ExprKind::Let { binds, body }, span));
        }
        self.or()
    }

    fn or(&mut self) -> Result<Expr> {
        let mut l = self.and()?;
        let mut n = 0usize;
        while self.is_kw("or") {
            let span = self.span();
            self.bump();
            n += 1;
            if n > MAX_TREE_DEPTH {
                return Err(chain_too_long());
            }
            let r = self.and()?;
            l = self.mk(ExprKind::Bin(BinOp::Or, l, r), span);
        }
        Ok(l)
    }

    fn and(&mut self) -> Result<Expr> {
        let mut l = self.cmp()?;
        let mut n = 0usize;
        while self.is_kw("and") {
            let span = self.span();
            self.bump();
            n += 1;
            if n > MAX_TREE_DEPTH {
                return Err(chain_too_long());
            }
            let r = self.cmp()?;
            l = self.mk(ExprKind::Bin(BinOp::And, l, r), span);
        }
        Ok(l)
    }

    fn cmp(&mut self) -> Result<Expr> {
        let l = self.coal()?;
        let span = self.span();
        let op = match self.peek() {
            Tok::Sym("=") => Some(BinOp::Eq),
            Tok::Sym("!=") => Some(BinOp::Ne),
            Tok::Sym("<") => Some(BinOp::Lt),
            Tok::Sym("<=") => Some(BinOp::Le),
            Tok::Sym(">") => Some(BinOp::Gt),
            Tok::Sym(">=") => Some(BinOp::Ge),
            _ => None,
        };
        if let Some(op) = op {
            self.bump();
            let r = self.coal()?;
            return Ok(self.mk(ExprKind::Bin(op, l, r), span));
        }
        if !self.no_in && self.is_kw("in") {
            self.bump();
            let list = if self.eat_sym("(") {
                let mut v = Vec::new();
                while !self.eat_sym(")") {
                    v.push(self.expr()?);
                    if !self.eat_sym(",") {
                        self.expect_sym(")")?;
                        break;
                    }
                }
                v
            } else {
                vec![self.coal()?]
            };
            return Ok(self.mk(ExprKind::In { e: l, list }, span));
        }
        if self.is_kw("is") {
            self.bump();
            let not = self.eat_kw("not");
            self.expect_kw("blank")?;
            return Ok(self.mk(ExprKind::IsBlank { e: l, not }, span));
        }
        Ok(l)
    }

    fn coal(&mut self) -> Result<Expr> {
        let mut l = self.add()?;
        let mut n = 0usize;
        while self.is_sym("??") {
            let span = self.span();
            self.bump();
            n += 1;
            if n > MAX_TREE_DEPTH {
                return Err(chain_too_long());
            }
            let r = self.add()?;
            l = self.mk(ExprKind::Bin(BinOp::Coalesce, l, r), span);
        }
        Ok(l)
    }

    fn add(&mut self) -> Result<Expr> {
        let mut l = self.mul()?;
        let mut n = 0usize;
        loop {
            let span = self.span();
            let op = if self.is_sym("+") {
                BinOp::Add
            } else if self.is_sym("-") {
                BinOp::Sub
            } else {
                break;
            };
            self.bump();
            n += 1;
            if n > MAX_TREE_DEPTH {
                return Err(chain_too_long());
            }
            let r = self.mul()?;
            l = self.mk(ExprKind::Bin(op, l, r), span);
        }
        Ok(l)
    }

    fn mul(&mut self) -> Result<Expr> {
        let mut l = self.pow()?;
        let mut n = 0usize;
        loop {
            let span = self.span();
            let op = if self.is_sym("*") {
                BinOp::Mul
            } else if self.is_sym("/") {
                BinOp::Div
            } else {
                break;
            };
            self.bump();
            n += 1;
            if n > MAX_TREE_DEPTH {
                return Err(chain_too_long());
            }
            let r = self.pow()?;
            l = self.mk(ExprKind::Bin(op, l, r), span);
        }
        Ok(l)
    }

    fn pow(&mut self) -> Result<Expr> {
        let l = self.unary()?;
        if self.is_sym("^") {
            let span = self.span();
            self.bump();
            self.enter()?;
            let r = self.pow();
            self.depth -= 1;
            let r = r?;
            return Ok(self.mk(ExprKind::Bin(BinOp::Pow, l, r), span));
        }
        Ok(l)
    }

    fn unary(&mut self) -> Result<Expr> {
        let span = self.span();
        if self.eat_sym("-") {
            self.enter()?;
            let e = self.unary();
            self.depth -= 1;
            return Ok(self.mk(ExprKind::Neg(e?), span));
        }
        if self.eat_kw("not") {
            self.enter()?;
            let e = self.unary();
            self.depth -= 1;
            return Ok(self.mk(ExprKind::Not(e?), span));
        }
        self.postfix()
    }

    fn postfix(&mut self) -> Result<Expr> {
        let mut e = self.primary()?;
        loop {
            let span = self.span();
            if self.is_sym("[") {
                self.bump();
                let mut sels = Vec::new();
                while !self.eat_sym("]") {
                    let sel = if matches!(self.peek(), Tok::Ident(_) | Tok::Quoted(_)) && matches!(self.peek_at(1), Tok::Sym(":")) {
                        let d = self.ident()?;
                        self.bump();
                        Selector {
                            dim: Some(d),
                            is_in: false,
                            value: self.expr()?,
                        }
                    } else if matches!(self.peek(), Tok::Ident(_)) && matches!(self.peek_at(1), Tok::Ident(k) if k == "in") {
                        let d = self.ident()?;
                        self.bump();
                        self.expect_sym("(")?;
                        let mut v = Vec::new();
                        while !self.eat_sym(")") {
                            v.push(self.expr()?);
                            if !self.eat_sym(",") {
                                self.expect_sym(")")?;
                                break;
                            }
                        }
                        let ls = self.prev_span();
                        Selector {
                            dim: Some(d),
                            is_in: true,
                            value: self.mk(ExprKind::List(v), ls),
                        }
                    } else {
                        Selector {
                            dim: None,
                            is_in: false,
                            value: self.expr()?,
                        }
                    };
                    sels.push(sel);
                    if !self.eat_sym(",") {
                        self.expect_sym("]")?;
                        break;
                    }
                }
                let lenient = self.is_sym("?") && self.adjacent();
                if lenient {
                    self.bump();
                }
                e = self.mk(ExprKind::Index { base: e, sels, lenient }, span);
            } else if self.is_sym(".") && self.adjacent() {
                self.bump();
                match self.peek().clone() {
                    Tok::Str(k) => {
                        self.bump();
                        let dim = dim_path(&e).ok_or_else(|| self.error("a quoted member needs a dimension before it"))?;
                        e = self.mk(ExprKind::MemberLit { dim, key: k }, span);
                    }
                    Tok::Ident(k) | Tok::Quoted(k) => {
                        self.bump();
                        e = self.mk(ExprKind::Attr(e, k), span);
                    }
                    Tok::Number(k) => {
                        self.bump();
                        let dim = dim_path(&e).ok_or_else(|| self.error("a member key needs a dimension before it"))?;
                        e = self.mk(ExprKind::MemberLit { dim, key: k }, span);
                    }
                    _ => return Err(self.error("expected a name after `.`")),
                }
            } else {
                break;
            }
        }
        Ok(e)
    }

    fn primary(&mut self) -> Result<Expr> {
        let span = self.span();
        let t = self.peek().clone();
        let is_ident = matches!(t, Tok::Ident(_));
        let kind = match t {
            Tok::Number(x) => {
                self.bump();
                let d = Dec::parse(&x)?;
                if matches!(self.peek(), Tok::Ident(u) if matches!(u.as_str(), "year" | "years" | "quarter" | "quarters" | "month" | "months"))
                    && self.same_line()
                {
                    let u = self.ident()?;
                    ExprKind::Interval(d, u.trim_end_matches('s').to_string())
                } else {
                    self.num_with_unit(d)
                }
            }
            Tok::Percent(x) => {
                self.bump();
                let d = Dec::parse(&x)?;
                ExprKind::Percent(d.div_at(&Dec::from_i64(100), d.scale() + 2, ftern_types::Rounding::HalfEven)?)
            }
            Tok::Str(x) => {
                self.bump();
                ExprKind::Str(x)
            }
            Tok::Date(x) => {
                self.bump();
                ExprKind::Date(x)
            }
            Tok::At(x) => {
                self.bump();
                ExprKind::TimeLit(x)
            }
            Tok::DayCount(x) => {
                self.bump();
                ExprKind::DayCount(x)
            }
            Tok::Sym("(") => {
                self.bump();
                let e = self.expr()?;
                self.expect_sym(")")?;
                return Ok(e);
            }
            Tok::Sym("[") => {
                self.bump();
                let mut v = Vec::new();
                while !self.eat_sym("]") {
                    v.push(self.expr()?);
                    if !self.eat_sym(",") {
                        self.expect_sym("]")?;
                        break;
                    }
                }
                ExprKind::List(v)
            }
            Tok::Ident(x) if x == "true" || x == "false" => {
                self.bump();
                ExprKind::Bool(x == "true")
            }
            Tok::Ident(x) if x == "blank" => {
                self.bump();
                ExprKind::Blank
            }
            Tok::Ident(x) if ftern_types::currency::is_code(&x) && matches!(self.peek_at(1), Tok::Number(_)) && !matches!(self.peek_at(2), Tok::Sym("(")) => {
                self.bump();
                let d = self.number()?;
                ExprKind::Money(d, x, UnitSig::none())
            }
            Tok::Ident(x) | Tok::Quoted(x) => {
                if is_ident && is_reserved(&x) {
                    return Err(self.error(format!("expected an expression, found keyword `{x}`")));
                }
                self.bump();
                if self.is_sym("(") && self.adjacent() {
                    self.bump();
                    let args = self.args()?;
                    ExprKind::Call { name: x, args }
                } else {
                    ExprKind::Ref(x)
                }
            }
            _ => return Err(self.error(format!("expected an expression, found {}", self.describe()))),
        };
        Ok(self.mk(kind, span))
    }

    fn args(&mut self) -> Result<Vec<Arg>> {
        let mut args = Vec::new();
        while !self.eat_sym(")") {
            let name = if matches!(self.peek(), Tok::Ident(_)) && matches!(self.peek_at(1), Tok::Sym(":")) {
                let n = self.ident()?;
                self.bump();
                Some(n)
            } else {
                None
            };
            let value = self.expr()?;
            let mut a = Arg {
                name,
                value,
                over: None,
                by: None,
            };
            loop {
                if self.is_kw("over") && !matches!(self.peek_at(1), Tok::Sym(":")) {
                    self.bump();
                    a.over = Some(self.dimref_list_bare()?);
                } else if self.is_kw("by") && !matches!(self.peek_at(1), Tok::Sym(":")) {
                    self.bump();
                    a.by = Some(self.dimref_list_bare()?);
                } else {
                    break;
                }
            }
            args.push(a);
            if !self.eat_sym(",") {
                self.expect_sym(")")?;
                break;
            }
        }
        Ok(args)
    }
}

fn dim_path(e: &Expr) -> Option<String> {
    match &*e.kind {
        ExprKind::Ref(d) => Some(d.clone()),
        ExprKind::Attr(b, l) => dim_path(b).map(|d| format!("{d}.{l}")),
        _ => None,
    }
}

fn is_reserved(w: &str) -> bool {
    matches!(
        w,
        "then"
            | "elif"
            | "else"
            | "and"
            | "or"
            | "not"
            | "in"
            | "is"
            | "over"
            | "by"
            | "where"
            | "within"
            | "required"
            | "default"
            | "range"
            | "dr"
            | "cr"
            | "dims"
            | "as"
            | "for"
            | "end"
            | "when"
    )
}

/// The sample model from spec 05 §2, used by tests.
pub fn tests_sample() -> &'static str {
    SAMPLE_SRC
}

pub const SAMPLE_SRC: &str = include_str!("../tests/sample.tern");

#[cfg(test)]
mod tests {
    use super::*;

    pub const SAMPLE: &str = super::SAMPLE_SRC;

    #[test]
    fn parses_sample() {
        let m = parse_model_files(&[("model.tern".into(), SAMPLE.into())]).unwrap();
        assert_eq!(m.name, "acme_plan");
        assert_eq!(m.pack.as_deref(), Some("fpa_v1"));
        let names: Vec<String> = m
            .decls
            .iter()
            .filter_map(|d| match d {
                Decl::Measure(x) => Some(x.name.clone()),
                Decl::Input(x) => Some(x.name.clone()),
                _ => None,
            })
            .collect();
        assert!(names.contains(&"Heads".to_string()));
        assert!(names.contains(&"PayrollPerHead".to_string()));
        let price = m.decls.iter().find_map(|d| match d {
            Decl::Input(i) if i.name == "Price" => Some(i.ty.clone()),
            _ => None,
        });
        assert_eq!(
            price,
            Some(TypeExpr::Money {
                ccy: "USD".into(),
                per: UnitSig::parse("1/seat").unwrap()
            })
        );
    }

    #[test]
    fn expressions() {
        let e = parse_expr_str("Revenue[Product: Product.\"Widget\", @FY26] ?? 0 USD").unwrap();
        assert!(matches!(*e.kind, ExprKind::Bin(BinOp::Coalesce, _, _)));
        let e = parse_expr_str("12.50 USD/seat").unwrap();
        assert_eq!(
            *e.kind,
            ExprKind::Money(Dec::parse("12.50").unwrap(), "USD".into(), UnitSig::parse("1/seat").unwrap())
        );
        let e = parse_expr_str("sum(Revenue over Product, Customer)").unwrap();
        if let ExprKind::Call { args, .. } = &*e.kind {
            assert_eq!(args[0].over.as_ref().unwrap().len(), 2);
        } else {
            panic!()
        }
        assert!(parse_expr_str("if? x > 0 then 1 else 2").is_ok());
        assert!(parse_expr_str("ago(Revenue, 1 year)").is_ok());
        assert!(parse_expr_str("x +").is_err());
    }

    #[test]
    fn query() {
        let q = parse_query("query Revenue, GrossRevenue by Product.Family, Time where Time in @FY26 for Version in (Budget26, Fcst06)").unwrap();
        assert_eq!(q.exprs.len(), 2);
        assert_eq!(q.by.len(), 2);
        assert_eq!(q.versions, vec!["Budget26", "Fcst06"]);
    }
}
