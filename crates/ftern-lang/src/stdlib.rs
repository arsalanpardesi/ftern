//! The registry of built-in functions (spec 05 §8). the Markdown reference (`ftern stdlib --markdown`) is generated from it
//! (`ftern stdlib --markdown`), and a test keeps the two in step with the checker.
//!
//! User functions (`fn` declarations and the workspace function library) may not reuse these
//! names.

/// `(name, group, signature, meaning)`.
pub const BUILTINS: &[(&str, &str, &str, &str)] = &[
    // 8.1 Arithmetic and numeric
    ("abs", "numeric", "abs(x)", "Absolute value."),
    ("sign", "numeric", "sign(x)", "-1, 0 or 1."),
    ("min_of", "numeric", "min_of(a, b, …)", "Smallest of its arguments, cell by cell."),
    ("max_of", "numeric", "max_of(a, b, …)", "Largest of its arguments, cell by cell."),
    ("avg_of", "numeric", "avg_of(a, b, …)", "Mean of its arguments, cell by cell."),
    ("clamp", "numeric", "clamp(x, lo, hi)", "x limited to [lo, hi]."),
    (
        "round",
        "numeric",
        "round(x, scale, mode?)",
        "Round to `scale` decimals (half_even by default, or the named mode).",
    ),
    ("round_to", "numeric", "round_to(x, step, mode?)", "Round to a multiple of `step`."),
    ("floor", "numeric", "floor(x)", "Round toward −∞ to an integer."),
    ("ceiling", "numeric", "ceiling(x)", "Round toward +∞ to an integer."),
    ("trunc", "numeric", "trunc(x)", "Round toward 0 to an integer."),
    ("mod", "numeric", "mod(a, b)", "Remainder with the sign of b."),
    ("pow", "numeric", "pow(x, y)", "x to the power y (reference algorithm, 03 §1.1)."),
    ("sqrt", "numeric", "sqrt(x)", "Square root (reference algorithm)."),
    ("exp", "numeric", "exp(x)", "e to the power x."),
    ("ln", "numeric", "ln(x)", "Natural logarithm."),
    ("log10", "numeric", "log10(x)", "Base-10 logarithm."),
    ("safe_div", "numeric", "safe_div(a, b, else: d)", "a / b, or `d` when b is zero or blank."),
    (
        "percent_change",
        "numeric",
        "percent_change(new, old)",
        "(new − old) / old; blank when old is 0.",
    ),
    ("cagr", "numeric", "cagr(start, end, years)", "Compound annual growth rate."),
    // 8.2 Aggregation
    (
        "sum",
        "aggregation",
        "sum(x over D | by D.Level)",
        "Total over the named dimensions (additive values only).",
    ),
    (
        "agg",
        "aggregation",
        "agg(x over D)",
        "Aggregate by the value's additivity class (sum for flows, closing for stocks).",
    ),
    ("avg", "aggregation", "avg(x over D)", "Mean over the named dimensions."),
    ("wavg", "aggregation", "wavg(x, w over D)", "Weighted mean."),
    ("min", "aggregation", "min(x over D)", "Smallest value."),
    ("max", "aggregation", "max(x over D)", "Largest value."),
    ("count", "aggregation", "count(x over D)", "Non-blank cells."),
    ("count_distinct", "aggregation", "count_distinct(x over D)", "Distinct non-blank values."),
    ("first", "aggregation", "first(x over D)", "First non-blank value in member order."),
    ("last", "aggregation", "last(x over D)", "Last non-blank value in member order."),
    ("median", "aggregation", "median(x over D)", "Median."),
    ("percentile", "aggregation", "percentile(x over D, p)", "p-th percentile (0–1)."),
    ("total", "aggregation", "total(x)", "x summed over every dimension but Time."),
    // 8.3 Time and ordered dimensions
    (
        "prev",
        "time",
        "prev(x, n = 1, default: d)",
        "Value n leaves earlier; before the horizon the opening source, then `default`, then blank.",
    ),
    ("next", "time", "next(x, n = 1, default: d)", "Value n leaves later (not inside a recursion)."),
    ("shift", "time", "shift(x, n)", "Value n leaves later (negative n: earlier)."),
    ("ago", "time", "ago(x, 1 year | 1 quarter)", "Same fiscal position one year or quarter earlier."),
    ("ytd", "time", "ytd(x)", "Cumulative within the fiscal year (flows)."),
    ("qtd", "time", "qtd(x)", "Cumulative within the fiscal quarter (flows)."),
    ("htd", "time", "htd(x)", "Cumulative within the fiscal half (flows)."),
    ("ltm", "time", "ltm(x)", "Trailing twelve months (one fiscal year of leaves)."),
    ("rolling", "time", "rolling(x, n, sum | avg)", "Trailing window of n leaves."),
    ("cum", "time", "cum(x)", "Cumulative from the start of the horizon."),
    ("opening", "time", "opening(x)", "A stock's value at the start of the period."),
    ("closing", "time", "closing(x)", "A stock's value at the end of the period."),
    ("movement", "time", "movement(x)", "x − prev(x) for a stock (a flow)."),
    (
        "yearfrac",
        "time",
        "yearfrac(Time, basis)",
        "Fraction of a year in the period under a day count.",
    ),
    ("days", "time", "days(Time)", "Days in the period."),
    ("is_actual", "time", "is_actual(Time)", "True at or before the version's actuals_through."),
    ("in_period", "time", "in_period(date, Time)", "True when the date falls in the period."),
    (
        "days_overlap",
        "time",
        "days_overlap(start, end, Time)",
        "Days of [start, end) inside the period.",
    ),
    ("period_of", "time", "period_of(date)", "The leaf containing a date."),
    // 8.4 Logic and blank
    ("coalesce", "logic", "coalesce(a, b, …)", "First non-blank argument."),
    ("is_blank", "logic", "is_blank(x)", "True when x is blank."),
    ("is_member", "logic", "is_member(x, D)", "True when x names a member of D."),
    // 8.5 Lookup and relation
    (
        "lookup",
        "lookup",
        "lookup(relation, attribute, at: date?, on_missing: blank, on_many: error|first|sum)",
        "An attribute of the relation tuple matching the current cell.",
    ),
    ("exists", "lookup", "exists(relation)", "True when a relation tuple matches the current cell."),
    ("rank", "lookup", "rank(x over D)", "1 for the largest value."),
    ("top", "lookup", "top(x, n over D)", "True for the n largest values."),
    // 8.6 Distribution (exact)
    (
        "spread",
        "distribution",
        "spread(total, over: D, by: weights)",
        "Split a total across D by weights; parts sum exactly (largest remainder).",
    ),
    ("spread_even", "distribution", "spread_even(total, over: D)", "Equal weights."),
    (
        "spread_days",
        "distribution",
        "spread_days(total, over: Time)",
        "Weights are days in each leaf.",
    ),
    (
        "allocate",
        "distribution",
        "allocate(pool, to: D, by: driver)",
        "Split a pool by a driver's share; zero or blank driver totals are FTERN_ALLOC.",
    ),
    (
        "round_preserving",
        "distribution",
        "round_preserving(x over D, scale)",
        "Round each cell, keeping the total exact.",
    ),
    // 8.7 Finance
    (
        "fx",
        "finance",
        "fx(x, to: CCY, rate: closing|average|historical|spot, on: date?)",
        "Currency conversion (spec 11).",
    ),
    ("convert", "finance", "convert(x, to: unit)", "Unit conversion between declared units."),
    ("pmt", "finance", "pmt(rate, nper, pv, fv = 0, type = 0)", "Excel PMT."),
    ("ipmt", "finance", "ipmt(rate, per, nper, pv, fv = 0, type = 0)", "Excel IPMT."),
    ("ppmt", "finance", "ppmt(rate, per, nper, pv, fv = 0, type = 0)", "Excel PPMT."),
    (
        "npv",
        "finance",
        "npv(rate, flows over Time)",
        "Excel NPV: the first flow is discounted one period.",
    ),
    (
        "xnpv",
        "finance",
        "xnpv(rate, flows over Time, dates?)",
        "Excel XNPV (ACT/365 from the first date). Without dates, each flow is dated its period's last day.",
    ),
    (
        "irr",
        "finance",
        "irr(flows over Time, guess?)",
        "Newton–Raphson with bisection fallback; FTERN_CONVERGENCE rather than a guess.",
    ),
    (
        "xirr",
        "finance",
        "xirr(flows over Time, dates?, guess?)",
        "The rate at which xnpv is zero, by the same algorithm as irr.",
    ),
    (
        "accrue",
        "finance",
        "accrue(balance, annual_rate, basis)",
        "balance × rate × yearfrac(Time, basis).",
    ),
    (
        "depreciate",
        "finance",
        "depreciate(cost, life, method: straight_line|declining, salvage?, start: date)",
        "Depreciation as a flow over Time.",
    ),
    (
        "collections_dso",
        "working_capital",
        "collections_dso(revenue, days, opening, output: flow|closing, scale?)",
        "Cash collected when receivables run `days` of trailing revenue (spec 10 §5).",
    ),
    (
        "payments_dpo",
        "working_capital",
        "payments_dpo(spend, days, opening, output: flow|closing, scale?)",
        "Cash paid when payables run `days` of trailing spend.",
    ),
    (
        "inventory_dio",
        "working_capital",
        "inventory_dio(cogs, days, opening, output: flow|closing, scale?)",
        "Purchases that keep `days` of trailing cogs in inventory.",
    ),
    (
        "deferred_billing",
        "working_capital",
        "deferred_billing(bookings, annual|quarterly|monthly|upfront, recognition, output: billings|revenue|closing, scale?)",
        "Billings, ratable revenue and the deferred balance of bookings.",
    ),
    // 8.8 Text and members
    ("concat", "text", "concat(a, b, …)", "Join text."),
    ("upper", "text", "upper(s)", "Upper case."),
    ("lower", "text", "lower(s)", "Lower case."),
    ("starts_with", "text", "starts_with(s, prefix)", "True when s starts with prefix."),
    ("contains", "text", "contains(s, part)", "True when s contains part."),
    ("key", "text", "key(m)", "A member's key."),
    ("name", "text", "name(m)", "A member's name."),
    ("label", "text", "label(m)", "A member's display label."),
];

pub fn is_builtin(name: &str) -> bool {
    BUILTINS.iter().any(|b| b.0 == name)
}

/// The built-in function reference as Markdown (`ftern stdlib --markdown`).
pub fn markdown() -> String {
    let mut out = String::from(
        "# Tern standard library\n\n<!-- Generated by `ftern stdlib --markdown` from crates/ftern-lang/src/stdlib.rs. Do not edit by hand. -->\n\n\
Built-in functions (spec 05 §8). User functions (`fn` declarations and the workspace function\nlibrary, 05 §4.9) may not reuse these names.\n",
    );
    let mut group = "";
    for (name, g, sig, doc) in BUILTINS {
        if *g != group {
            group = g;
            out.push_str(&format!("\n## {}\n\n| Function | Signature | Meaning |\n|---|---|---|\n", g.replace('_', " ")));
        }
        out.push_str(&format!("| `{name}` | `{}` | {} |\n", sig.replace('|', "\\|"), doc.replace('|', "\\|")));
    }
    out
}
