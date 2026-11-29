use crate::common::*;
use crate::ledger::*;
use crate::*;
use ftern_engine::fx::{Rate, RateStore};
use ftern_types::{Calendar, Code, Date, Dec, Scheme};
use std::collections::{BTreeMap, BTreeSet};

fn d(s: &str) -> Dec {
    Dec::parse(s).unwrap()
}
fn dt(s: &str) -> Date {
    Date::parse(s).unwrap()
}

fn acct(book: &str, key: &str, ty: &str, cf: Option<&str>, tags: &[&str], monetary: bool) -> Account {
    Account {
        book: book.into(),
        key: key.into(),
        name: key.into(),
        ty: AccountType::parse(ty).unwrap(),
        monetary,
        cf_class: cf.map(String::from),
        cf_code: None,
        tags: tags.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>(),
        required_dims: vec![],
    }
}

fn ledger() -> Ledger {
    let mut l = Ledger {
        calendar: Some(
            Calendar::new(
                "F",
                Scheme::Monthly {
                    start: dt("2025-01-01"),
                    end: dt("2027-01-01"),
                    fiscal_year_start: 1,
                },
            )
            .unwrap(),
        ),
        ..Default::default()
    };
    for (ent, ccy, book) in [("US", "USD", "us_mgmt"), ("UK", "GBP", "uk_mgmt")] {
        l.entities.insert(
            ent.into(),
            Entity {
                key: ent.into(),
                name: ent.into(),
                currency: ccy.into(),
                counterparty_code: None,
            },
        );
        l.books.insert(
            book.into(),
            Book {
                key: book.into(),
                entity: ent.into(),
                basis: "management".into(),
                role: "local".into(),
                currency: ccy.into(),
            },
        );
        for a in [
            acct(book, "1000", "asset", Some("cash"), &["cash"], true),
            acct(book, "1100", "asset", Some("operating"), &["ar", "ic_receivable"], true),
            acct(book, "1500", "asset", Some("investing"), &[], false),
            acct(book, "1510", "contra_asset", Some("non_cash"), &["accumulated_depreciation"], false),
            acct(book, "1600", "asset", Some("investing"), &["ic_investment"], false),
            acct(book, "2000", "liability", Some("operating"), &["ap", "ic_payable"], true),
            acct(book, "2500", "liability", Some("financing"), &["debt"], true),
            acct(book, "3000", "equity", Some("financing"), &["ic_equity"], false),
            acct(book, "3100", "equity", Some("financing"), &["retained_earnings"], false),
            acct(book, "3200", "equity", Some("financing"), &["current_year_earnings"], false),
            acct(book, "3300", "equity", Some("non_cash"), &["cta"], false),
            acct(book, "3400", "equity", Some("financing"), &["nci_equity"], false),
            acct(book, "3500", "asset", Some("investing"), &["goodwill"], false),
            acct(book, "4000", "revenue", None, &[], false),
            acct(book, "4100", "contra_revenue", None, &[], false),
            acct(book, "5000", "expense", None, &[], false),
            acct(book, "5100", "expense", None, &["depreciation"], false),
            acct(book, "5200", "expense", None, &["fx_gain_loss"], false),
            acct(book, "9000", "statistical", None, &[], false),
        ] {
            l.accounts.insert((book.into(), a.key.clone()), a);
        }
    }
    l
}

fn je(book: &str, ent: &str, period: &str, ccy: &str, lines: Vec<Line>) -> Entry {
    let mut e = Entry::new(book, ent, period, EntryType::Origin, dt(&format!("{period}-15")), ccy, lines);
    e.description = "t".into();
    e
}

fn seed(l: &mut Ledger) {
    let es = vec![
        je(
            "us_mgmt",
            "US",
            "2025-01",
            "USD",
            vec![Line::dr("1000", d("1000.00")), Line::cr("3000", d("1000.00"))],
        ),
        je(
            "us_mgmt",
            "US",
            "2025-01",
            "USD",
            vec![Line::dr("1100", d("500.00")), Line::cr("4000", d("500.00"))],
        ),
        je(
            "us_mgmt",
            "US",
            "2025-01",
            "USD",
            vec![Line::dr("4100", d("20.00")), Line::cr("1100", d("20.00"))],
        ),
        je(
            "us_mgmt",
            "US",
            "2025-01",
            "USD",
            vec![Line::dr("5000", d("200.00")), Line::cr("1000", d("200.00"))],
        ),
        je(
            "us_mgmt",
            "US",
            "2025-01",
            "USD",
            vec![Line::dr("1500", d("300.00")), Line::cr("1000", d("300.00"))],
        ),
        je(
            "us_mgmt",
            "US",
            "2025-01",
            "USD",
            vec![Line::dr("5100", d("10.00")), Line::cr("1510", d("10.00"))],
        ),
        je(
            "us_mgmt",
            "US",
            "2025-02",
            "USD",
            vec![Line::dr("1000", d("400.00")), Line::cr("1100", d("400.00"))],
        ),
    ];
    l.post_journals(es, "test").unwrap();
}

#[test]
fn posting_rules() {
    let mut l = ledger();
    let bad = je(
        "us_mgmt",
        "US",
        "2025-01",
        "USD",
        vec![Line::dr("1000", d("10.00")), Line::cr("4000", d("9.99"))],
    );
    assert_eq!(l.post_journal(bad, "t").unwrap_err().code, Code::Unbalanced);
    let mut two = Line::dr("1000", d("1"));
    two.credit = d("1");
    assert_eq!(
        l.post_journal(je("us_mgmt", "US", "2025-01", "USD", vec![two, Line::cr("4000", d("0"))]), "t")
            .unwrap_err()
            .code,
        Code::Unbalanced
    );
    let stat = je("us_mgmt", "US", "2025-01", "USD", vec![Line::dr("9000", d("1")), Line::cr("4000", d("1"))]);
    assert_eq!(l.post_journal(stat, "t").unwrap_err().code, Code::Account);
    let sub = je(
        "us_mgmt",
        "US",
        "2025-01",
        "USD",
        vec![Line::dr("1000", d("1.001")), Line::cr("4000", d("1.001"))],
    );
    assert_eq!(l.post_journal(sub, "t").unwrap_err().code, Code::Currency);
    let id = l
        .post_journal(
            je(
                "us_mgmt",
                "US",
                "2025-01",
                "USD",
                vec![Line::dr("1000", d("10.00")), Line::cr("4000", d("10.00"))],
            ),
            "t",
        )
        .unwrap();
    let rev = l.reversal_of(&id, None).unwrap();
    l.post_journal(rev.clone(), "t").unwrap();
    assert_eq!(l.post_journal(rev, "t").unwrap_err().code, Code::Reversal);
    l.set_status("us_mgmt", "2025-01", PeriodStatus::HardClosed).unwrap();
    let late = je(
        "us_mgmt",
        "US",
        "2025-01",
        "USD",
        vec![Line::dr("1000", d("1.00")), Line::cr("4000", d("1.00"))],
    );
    assert_eq!(l.post_journal(late.clone(), "t").unwrap_err().code, Code::PeriodLock);
    l.set_status("us_mgmt", "2025-01", PeriodStatus::SoftClosed).unwrap();
    l.post_journal(late, "t").unwrap();
    assert!(l.entries.last().unwrap().late);
}

#[test]
fn tb_close_and_statements() {
    let mut l = ledger();
    seed(&mut l);
    let tb = l.trial_balance("us_mgmt", Some("US"), None, 1, None, CcyMode::Functional, None).unwrap();
    assert!(tb.identity_ok);
    let sc = statements::Scope {
        book: "us_mgmt",
        entity: Some("US"),
        as_recorded: None,
        plan: None,
    };
    let mut nom = |_: &str| -> ftern_types::Result<Option<Dec>> { Ok(None) };
    let is = statements::income_statement(&l, &statements::StatementDef::default_income(), &sc, 0, 1, &mut nom).unwrap();
    // revenue 500 − returns 20 = 480; expenses 210 → NI 270
    assert_eq!(is.summary["net_income"], money(d("270.00"), "USD"));
    let rev = is.rows.iter().find(|r| r[0] == SVal::from("Revenue")).unwrap();
    assert_eq!(rev[1], money(d("480.00"), "USD"));
    let bs = statements::balance_sheet(&l, &statements::StatementDef::default_balance(), &sc, 1, &mut nom).unwrap();
    assert_eq!(bs.summary["assets"], money(d("1270.00"), "USD"));
    // close: entry net = net income
    let c = l.close_period("us_mgmt", "US", "2025-02").unwrap();
    assert_eq!(c.summary["net_income"], money(d("270.00"), "USD"));
    l.post_journals(c.proposed.clone(), "t").unwrap();
    let is2 = statements::income_statement(&l, &statements::StatementDef::default_income(), &sc, 0, 1, &mut nom).unwrap();
    assert_eq!(is2.summary["net_income"], money(d("270.00"), "USD"));
    statements::balance_sheet(&l, &statements::StatementDef::default_balance(), &sc, 1, &mut nom).unwrap();
    // cash flow, both methods: Δcash = 1000 − 200 − 300 + 400 = 900
    let ind = statements::cash_flow_indirect(&l, &sc, 0, 1, true).unwrap();
    assert_eq!(ind.summary["net_change_in_cash"], money(d("900.00"), "USD"));
    assert!(ind.identity_ok);
    let dir = statements::cash_flow_direct(&l, &sc, 0, 1).unwrap();
    assert_eq!(dir.summary["net_change_in_cash"], money(d("900.00"), "USD"));
    let fc = statements::cash_forecast(&l, &sc, 0, 1, Some(d("1000"))).unwrap();
    assert_eq!(fc.summary["closing"], money(d("900.00"), "USD"));
    assert_eq!(fc.summary["first_period_below_minimum"], SVal::from("2025-01"));
}

#[test]
fn cash_break_is_shown_not_plugged() {
    let mut l = ledger();
    seed(&mut l);
    // An account without cf_class that moves makes the bridge fail loudly.
    l.accounts.get_mut(&("us_mgmt".into(), "1500".into())).unwrap().cf_class = None;
    let sc = statements::Scope {
        book: "us_mgmt",
        entity: Some("US"),
        as_recorded: None,
        plan: None,
    };
    assert_eq!(statements::cash_flow_indirect(&l, &sc, 0, 1, false).unwrap_err().code, Code::Tag);
}

#[test]
fn trial_balance_load_with_year_end() {
    let mut l = ledger();
    let rows = vec![
        ("2025-12".to_string(), "1000".to_string(), d("100")),
        ("2025-12".into(), "4000".into(), d("-100")),
        ("2026-01".into(), "1000".into(), d("130")),
        ("2026-01".into(), "3100".into(), d("-100")),
        ("2026-01".into(), "4000".into(), d("-30")),
    ];
    let r = l.load_trial_balance("us_mgmt", &rows, "t", None).unwrap();
    assert_eq!(r.summary["entries"], SVal::Int(3));
    let tb = l.trial_balance("us_mgmt", Some("US"), None, 12, None, CcyMode::Functional, None).unwrap();
    let cash = tb.rows.iter().find(|r| r[0] == SVal::from("1000")).unwrap();
    assert_eq!(cash[3], money(d("130"), "USD"));
    let unbalanced = vec![("2026-02".to_string(), "1000".to_string(), d("1"))];
    assert_eq!(l.load_trial_balance("us_mgmt", &unbalanced, "t", None).unwrap_err().code, Code::Unbalanced);
    let unmapped = vec![("2026-02".to_string(), "X99".to_string(), d("0"))];
    assert_eq!(l.load_trial_balance("us_mgmt", &unmapped, "t", None).unwrap_err().code, Code::Map);
}

#[test]
fn pvm_fixture() {
    let r = planning::pvm_core(&[("A".into(), d("100"), d("120"), d("10"), d("9"))], "USD").unwrap();
    assert_eq!(r.summary["volume"], money(d("200"), "USD"));
    assert_eq!(r.summary["rate"], money(d("-100"), "USD"));
    assert_eq!(r.summary["cross"], money(d("-20"), "USD"));
    assert_eq!(r.summary["total"], money(d("80"), "USD"));
}

#[test]
fn arr_fixture() {
    let line = |c: &str, from: &str, to: &str, amt: &str| planning::RecurringLine {
        id: c.into(),
        customer: c.into(),
        product: None,
        usage: false,
        valid_from: dt(from),
        valid_to: dt(to),
        qty: Dec::ONE,
        price: d(amt),
        ccy: "USD".into(),
        periods_per_year: 1,
    };
    let lines = vec![
        line("A", "2024-01-01", "2025-07-01", "120000"),
        line("A", "2025-07-01", "2027-01-01", "150000"),
        line("B", "2024-01-01", "2025-06-01", "80000"),
        line("C", "2025-03-01", "2027-01-01", "60000"),
        line("D", "2024-01-01", "2025-07-01", "40000"),
        line("D", "2025-07-01", "2027-01-01", "25000"),
    ];
    let id = |a: &Dec, _: &str| -> ftern_types::Result<Dec> { Ok(*a) };
    let r = planning::arr_bridge(&lines, dt("2024-12-31"), dt("2025-12-31"), dt("2023-12-31"), false, "USD", &id, None).unwrap();
    assert_eq!(r.summary["starting"], money(d("240000"), "USD"));
    assert_eq!(r.summary["new"], money(d("60000"), "USD"));
    assert_eq!(r.summary["expansion"], money(d("30000"), "USD"));
    assert_eq!(r.summary["contraction"], money(d("15000"), "USD"));
    assert_eq!(r.summary["churn"], money(d("80000"), "USD"));
    assert_eq!(r.summary["ending"], money(d("235000"), "USD"));
    assert_eq!(r.summary["grr"], SVal::Num(d("145000").div(&d("240000")).unwrap()));
    assert_eq!(r.summary["nrr"], SVal::Num(d("175000").div(&d("240000")).unwrap()));
    assert_eq!(r.summary["logo_gross_retention"], SVal::Num(d("2").div(&d("3")).unwrap()));
}

#[test]
fn allocations() {
    let r = planning::allocate(d("100.00"), &[("a".into(), Dec::ONE), ("b".into(), Dec::ONE), ("c".into(), Dec::ONE)], 2, "USD").unwrap();
    assert_eq!(r.rows[0][2], money(d("33.34"), "USD"));
    let svc = vec![
        (
            "S1".to_string(),
            d("100"),
            vec![("S2".to_string(), d("0.2")), ("P1".into(), d("0.4")), ("P2".into(), d("0.4"))],
        ),
        (
            "S2".to_string(),
            d("200"),
            vec![("S1".to_string(), d("0.1")), ("P1".into(), d("0.45")), ("P2".into(), d("0.45"))],
        ),
    ];
    let r = planning::allocate_reciprocal(&svc, 2, "USD").unwrap();
    assert_eq!(r.summary["total"], money(d("300.00"), "USD"));
    // x1 = 120 / 0.98
    assert_eq!(r.summary["service_total_S1"], money(d("122.448979591836734694"), "USD"));
    let sd = vec![
        ("S1".to_string(), d("100"), vec![("S2".to_string(), d("1")), ("P1".into(), d("1"))]),
        ("S2".to_string(), d("200"), vec![("P1".into(), d("1")), ("P2".into(), d("1"))]),
    ];
    let r = planning::allocate_stepdown(&sd, 2, "USD").unwrap();
    assert_eq!(r.summary["total"], money(d("300.00"), "USD"));
    let back = vec![("S1".to_string(), d("100"), vec![("S1".to_string(), d("1"))])];
    assert_eq!(planning::allocate_stepdown(&back, 2, "USD").unwrap_err().code, Code::Alloc);
    let singular = vec![("S1".to_string(), d("100"), vec![("S1".to_string(), d("1"))])];
    assert_eq!(planning::allocate_reciprocal(&singular, 2, "USD").unwrap_err().code, Code::Alloc);
}

fn rates() -> RateStore {
    let mut s = RateStore::default();
    let mut add = |id: &str, ty: &str, from: &str, to: &str, p: &str| {
        s.add(Rate {
            id: id.into(),
            base: "GBP".into(),
            quote: "USD".into(),
            rate_type: ty.into(),
            valid_from: dt(from),
            valid_to: dt(to),
            price: d(p),
            source: "t".into(),
        })
        .unwrap();
    };
    add("h", "historical", "2020-01-01", "2030-01-01", "1.20");
    add("a1", "average", "2025-01-01", "2025-02-01", "1.25");
    add("a2", "average", "2025-02-01", "2025-03-01", "1.27");
    add("c1", "closing", "2025-01-01", "2025-02-01", "1.26");
    add("c2", "closing", "2025-02-01", "2025-03-01", "1.30");
    s
}

#[test]
fn translation_and_consolidation() {
    let mut l = ledger();
    let es = vec![
        je(
            "uk_mgmt",
            "UK",
            "2025-01",
            "GBP",
            vec![Line::dr("1000", d("1000.00")), Line::cr("3000", d("1000.00"))],
        ),
        je(
            "uk_mgmt",
            "UK",
            "2025-01",
            "GBP",
            vec![Line::dr("1000", d("200.00")), Line::cr("4000", d("200.00"))],
        ),
        je(
            "uk_mgmt",
            "UK",
            "2025-02",
            "GBP",
            vec![Line::dr("1000", d("100.00")), Line::cr("4000", d("100.00"))],
        ),
    ];
    l.post_journals(es, "t").unwrap();
    let r = fxops::translate(&l, &rates(), "uk_mgmt", "UK", "2025-02", "USD").unwrap();
    // NA 1300 × 1.30 = 1690; equity 1000 × 1.20 = 1200; NI 200×1.25 + 100×1.27 = 377 → CTA 113
    assert_eq!(r.summary["cta"], money(d("113.00"), "USD"));
    let us = vec![je(
        "us_mgmt",
        "US",
        "2025-01",
        "USD",
        vec![Line::dr("1000", d("50.00")), Line::cr("3000", d("50.00"))],
    )];
    l.post_journals(us, "t").unwrap();
    let edges = vec![consol::OwnershipEdge {
        parent: "US".into(),
        child: "UK".into(),
        economic: d("0.8"),
        voting: d("0.8"),
        control: false,
        method_override: None,
        valid_from: dt("2020-01-01"),
        valid_to: dt("2030-01-01"),
    }];
    let books: BTreeMap<String, String> = [("US".to_string(), "us_mgmt".to_string()), ("UK".into(), "uk_mgmt".into())].into();
    let settings = ftern_engine::Settings::for_pack("fpa_v1", &BTreeMap::new()).unwrap();
    let c = consol::consolidate(&l, &rates(), &books, "US", "2025-02", "USD", &edges, &[], &settings).unwrap();
    assert_eq!(c.summary["method_UK"], SVal::from("full"));
    assert!(c.identity_ok);
    // NCI = 20% of UK equity (1200 + 377 + 113 = 1690) = 338
    assert_eq!(c.summary["nci_equity"], money(d("338.00"), "USD"));
    let cyc = vec![
        consol::OwnershipEdge {
            parent: "US".into(),
            child: "UK".into(),
            economic: d("0.6"),
            voting: d("0.6"),
            control: false,
            method_override: None,
            valid_from: dt("2020-01-01"),
            valid_to: dt("2030-01-01"),
        },
        consol::OwnershipEdge {
            parent: "UK".into(),
            child: "US".into(),
            economic: d("0.1"),
            voting: d("0.1"),
            control: false,
            method_override: None,
            valid_from: dt("2020-01-01"),
            valid_to: dt("2030-01-01"),
        },
    ];
    assert_eq!(
        consol::consolidate(&l, &rates(), &books, "US", "2025-02", "USD", &cyc, &[], &settings)
            .unwrap_err()
            .code,
        Code::Cycle
    );
}

#[test]
fn remeasurement() {
    let mut l = ledger();
    // A GBP receivable in the US book.
    let mut e = je(
        "us_mgmt",
        "US",
        "2025-01",
        "GBP",
        vec![Line::dr("1100", d("100.00")), Line::cr("4000", d("100.00"))],
    );
    for ln in &mut e.lines {
        ln.fdebit = Some(if ln.debit.is_zero() { Dec::ZERO } else { d("125.00") });
        ln.fcredit = Some(if ln.credit.is_zero() { Dec::ZERO } else { d("125.00") });
        ln.rate_id = Some("a1".into());
    }
    l.post_journal(e, "t").unwrap();
    let r = fxops::remeasure(&l, &rates(), "us_mgmt", "US", "2025-02").unwrap();
    // required 100 × 1.30 = 130; carried 125 → gain 5
    assert_eq!(r.summary["gain_loss"], money(d("5.00"), "USD"));
    l.post_journals(r.proposed.clone(), "t").unwrap();
    let again = fxops::remeasure(&l, &rates(), "us_mgmt", "US", "2025-02").unwrap();
    assert!(again.proposed.is_empty());
}

#[test]
fn headcount_and_debt() {
    let cal = Calendar::new(
        "F",
        Scheme::Monthly {
            start: dt("2025-01-01"),
            end: dt("2026-01-01"),
            fiscal_year_start: 1,
        },
    )
    .unwrap();
    let emps = vec![
        planning::Employee {
            id: "e1".into(),
            department: "Sales".into(),
            start: dt("2024-01-01"),
            end: None,
            annual_salary: d("120000"),
        },
        planning::Employee {
            id: "e2".into(),
            department: "Sales".into(),
            start: dt("2025-01-15"),
            end: Some(dt("2025-03-01")),
            annual_salary: d("90000"),
        },
    ];
    let r = planning::headcount_roster(&emps, &cal, 0, 2, "USD").unwrap();
    assert_eq!(r.rows[0][3], SVal::Int(1)); // hire in Jan
    assert_eq!(r.rows[1][4], SVal::Int(1)); // term at end of Feb
    let ins = planning::Instrument {
        id: "loan".into(),
        opening_principal: d("1200.00"),
        draws: vec![],
        repayments: vec![],
        annual_rate: d("0.12"),
        day_count: ftern_types::DayCount::Thirty360,
        amortization: "straight".into(),
        maturity: Some(11),
    };
    let r = planning::debt_schedule(&ins, &cal, 0, 11, "USD").unwrap();
    assert_eq!(r.summary["closing_principal"], money(d("0.00"), "USD"));
}

#[test]
fn lineage_reproduces_outputs() {
    let r = planning::pvm_core(
        &[
            ("A".into(), d("100"), d("120"), d("10"), d("9")),
            ("B".into(), d("50"), d("40"), d("5"), d("6")),
        ],
        "USD",
    )
    .unwrap();
    let mut outs = BTreeMap::new();
    for k in ["volume", "rate", "cross"] {
        if let SVal::Money(v, _) = &r.summary[k] {
            outs.insert(k.to_string(), *v);
        }
    }
    assert!(lineage_reproduces(&r.lineage, &outs, &d("0.01")));
}

#[test]
fn close_period_multi_year_tb() {
    let mut l = ledger();
    // Load 2 fiscal years: FY25 (2025-12) and FY26 (2026-01). load_trial_balance auto-closes FY25
    // into retained earnings at the FY26 boundary; close_period_v1 at 2026-01 must match FY26 NI.
    let rows = vec![
        ("2025-12".into(), "1000".into(), d("1500.00")),
        ("2025-12".into(), "3000".into(), d("-1000.00")),
        ("2025-12".into(), "4000".into(), d("-800.00")),
        ("2025-12".into(), "5000".into(), d("300.00")),
        // FY26: RE now includes FY25 NI (-500), plus FY26 NI (-400 = -600 rev + 200 exp)
        ("2026-01".into(), "1000".into(), d("1900.00")),
        ("2026-01".into(), "3000".into(), d("-1000.00")),
        ("2026-01".into(), "3100".into(), d("-500.00")),
        ("2026-01".into(), "4000".into(), d("-600.00")),
        ("2026-01".into(), "5000".into(), d("200.00")),
    ];
    l.load_trial_balance("us_mgmt", &rows, "t", None).unwrap();
    let c = l.close_period("us_mgmt", "US", "2026-01").unwrap();
    assert!(c.identity_ok);
    assert_eq!(c.summary["net_income"], money(d("400.00"), "USD"));
    // Posting a year-end close for FY25 (2025-12) must still allow balance_sheet_v1 on 2025-12.
    let mut l2 = ledger();
    let fy1 = vec![
        ("2025-12".into(), "1000".into(), d("1500.00")),
        ("2025-12".into(), "3000".into(), d("-1000.00")),
        ("2025-12".into(), "4000".into(), d("-800.00")),
        ("2025-12".into(), "5000".into(), d("300.00")),
    ];
    l2.load_trial_balance("us_mgmt", &fy1, "t", None).unwrap();
    let c1 = l2.close_period("us_mgmt", "US", "2025-12").unwrap();
    l2.post_journals(c1.proposed, "t").unwrap();
    let sc = statements::Scope {
        book: "us_mgmt",
        entity: Some("US"),
        as_recorded: None,
        plan: None,
    };
    let bs = statements::balance_sheet(&l2, &statements::StatementDef::default_balance(), &sc, 11, &mut |_| Ok(None)).unwrap();
    assert!(bs.identity_ok);
}

/// The loader dates a year-end close in the closed year's last period (spec 08 §3), so a
/// plan version that starts on the next year's first period opens from closed balances:
/// its scope (actual entries before the cut) contains the close.
#[test]
fn tb_load_dates_the_close_in_the_closed_year() {
    let mut l = ledger();
    let rows = vec![
        ("2025-12".into(), "1000".into(), d("1500.00")),
        ("2025-12".into(), "3000".into(), d("-1000.00")),
        ("2025-12".into(), "4000".into(), d("-800.00")),
        ("2025-12".into(), "5000".into(), d("300.00")),
        ("2026-01".into(), "1000".into(), d("1900.00")),
        ("2026-01".into(), "3000".into(), d("-1000.00")),
        ("2026-01".into(), "3100".into(), d("-500.00")),
        ("2026-01".into(), "4000".into(), d("-600.00")),
        ("2026-01".into(), "5000".into(), d("200.00")),
    ];
    l.load_trial_balance("us_mgmt", &rows, "t", None).unwrap();
    let close: Vec<&Entry> = l.entries.iter().filter(|e| e.entry_type == EntryType::Close).collect();
    assert_eq!(close.len(), 1);
    assert_eq!(close[0].period, "2025-12", "dated in FY25's last period");
    assert!(close[0].description.contains("FY2025"), "{}", close[0].description);
    let cut = l.period_idx("2026-01").unwrap();
    let in_scope = l
        .select("us_mgmt", None, 0, cut, None, Some(("Budget", cut)))
        .filter(|e| e.entry_type == EntryType::Close)
        .count();
    assert_eq!(in_scope, 1, "a plan opening on 2026-01 sees FY25 closed");
    // The balance sheet at the closed year's end still ties.
    let sc = statements::Scope {
        book: "us_mgmt",
        entity: Some("US"),
        as_recorded: None,
        plan: None,
    };
    let at = l.period_idx("2025-12").unwrap();
    let bs = statements::balance_sheet(&l, &statements::StatementDef::default_balance(), &sc, at, &mut |_| Ok(None)).unwrap();
    assert!(bs.identity_ok);
}

#[test]
fn pvm_large_volume_exact_mix_split() {
    let r = planning::pvm_core(
        &[
            ("SalesCloud".into(), d("116892389"), d("117342389"), d("101.03"), d("104.03")),
            ("ServiceCloud".into(), d("112169581"), d("112619581"), d("95.97"), d("98.97")),
            ("PlatformCloud".into(), d("89304178"), d("89754178"), d("85.88"), d("88.88")),
            ("MarketingCloud".into(), d("37300419"), d("37750419"), d("121.22"), d("124.22")),
        ],
        "USD",
    )
    .unwrap();
    assert!(r.identity_ok);
    let SVal::Money(vol, _) = r.summary["volume"] else { panic!() };
    let SVal::Money(mix, _) = r.summary["mix"] else { panic!() };
    let SVal::Money(pure, _) = r.summary["pure_volume"] else { panic!() };
    assert_eq!(mix.add(&pure).unwrap(), vol);
}
