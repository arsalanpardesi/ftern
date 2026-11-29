//! The ledger (spec 08): accounts, journals, posting, trial balance, loaders, close,
//! restatement, subledger tie-outs, schedules and revenue recognition.

use crate::common::*;
use ftern_types::{Calendar, Code, Date, Dec, Error, Result, Rounding, distribute};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AccountType {
    Asset,
    ContraAsset,
    Liability,
    ContraLiability,
    Equity,
    ContraEquity,
    Revenue,
    ContraRevenue,
    Expense,
    ContraExpense,
    Statistical,
    Memo,
}

impl AccountType {
    pub fn parse(s: &str) -> Option<AccountType> {
        use AccountType::*;
        Some(match s {
            "asset" => Asset,
            "contra_asset" => ContraAsset,
            "liability" => Liability,
            "contra_liability" => ContraLiability,
            "equity" => Equity,
            "contra_equity" => ContraEquity,
            "revenue" => Revenue,
            "contra_revenue" => ContraRevenue,
            "expense" => Expense,
            "contra_expense" => ContraExpense,
            "statistical" => Statistical,
            "memo" => Memo,
            _ => return None,
        })
    }
    pub fn as_str(self) -> &'static str {
        use AccountType::*;
        match self {
            Asset => "asset",
            ContraAsset => "contra_asset",
            Liability => "liability",
            ContraLiability => "contra_liability",
            Equity => "equity",
            ContraEquity => "contra_equity",
            Revenue => "revenue",
            ContraRevenue => "contra_revenue",
            Expense => "expense",
            ContraExpense => "contra_expense",
            Statistical => "statistical",
            Memo => "memo",
        }
    }
    /// Debit-normal accounts present `debit - credit` (spec 04 §3).
    pub fn debit_normal(self) -> bool {
        use AccountType::*;
        matches!(self, Asset | ContraLiability | ContraEquity | ContraRevenue | Expense)
    }
    pub fn is_bs(self) -> bool {
        use AccountType::*;
        matches!(self, Asset | ContraAsset | Liability | ContraLiability | Equity | ContraEquity)
    }
    pub fn is_is(self) -> bool {
        use AccountType::*;
        matches!(self, Revenue | ContraRevenue | Expense | ContraExpense)
    }
    pub fn is_contra(self) -> bool {
        use AccountType::*;
        matches!(self, ContraAsset | ContraLiability | ContraEquity | ContraRevenue | ContraExpense)
    }
    pub fn postable(self) -> bool {
        !matches!(self, AccountType::Statistical | AccountType::Memo)
    }
}

#[derive(Clone, Debug)]
pub struct Account {
    pub book: String,
    pub key: String,
    pub name: String,
    pub ty: AccountType,
    pub monetary: bool,
    pub cf_class: Option<String>,
    pub cf_code: Option<String>,
    pub tags: BTreeSet<String>,
    pub required_dims: Vec<String>,
}

impl Account {
    pub fn presentation(&self, debit: &Dec, credit: &Dec) -> Result<Dec> {
        if self.ty.debit_normal() { debit.sub(credit) } else { credit.sub(debit) }
    }
}

#[derive(Clone, Debug)]
pub struct Entity {
    pub key: String,
    pub name: String,
    pub currency: String,
    pub counterparty_code: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Book {
    pub key: String,
    pub entity: String,
    pub basis: String,
    pub role: String,
    pub currency: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PeriodStatus {
    Open,
    SoftClosed,
    HardClosed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EntryType {
    Origin,
    Adjustment,
    Accrual,
    Reversal,
    Close,
    Elimination,
    Remeasurement,
    Translation,
    Restatement,
    TbLoad,
    OpeningBalance,
    Plan,
}

impl EntryType {
    pub fn parse(s: &str) -> Option<EntryType> {
        use EntryType::*;
        Some(match s {
            "origin" => Origin,
            "adjustment" => Adjustment,
            "accrual" => Accrual,
            "reversal" => Reversal,
            "close" => Close,
            "elimination" => Elimination,
            "remeasurement" => Remeasurement,
            "translation" => Translation,
            "restatement" => Restatement,
            "tb_load" => TbLoad,
            "opening_balance" => OpeningBalance,
            "plan" => Plan,
            _ => return None,
        })
    }
    pub fn as_str(self) -> &'static str {
        use EntryType::*;
        match self {
            Origin => "origin",
            Adjustment => "adjustment",
            Accrual => "accrual",
            Reversal => "reversal",
            Close => "close",
            Elimination => "elimination",
            Remeasurement => "remeasurement",
            Translation => "translation",
            Restatement => "restatement",
            TbLoad => "tb_load",
            OpeningBalance => "opening_balance",
            Plan => "plan",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub account: String,
    pub debit: Dec,
    pub credit: Dec,
    pub fdebit: Option<Dec>,
    pub fcredit: Option<Dec>,
    pub rate_id: Option<String>,
    pub counterparty: Option<String>,
    pub dims: BTreeMap<String, String>,
    pub memo: Option<String>,
}

impl Line {
    pub fn dr(account: &str, amount: Dec) -> Line {
        Line {
            account: account.into(),
            debit: amount,
            credit: Dec::ZERO,
            fdebit: None,
            fcredit: None,
            rate_id: None,
            counterparty: None,
            dims: BTreeMap::new(),
            memo: None,
        }
    }
    pub fn cr(account: &str, amount: Dec) -> Line {
        Line {
            account: account.into(),
            debit: Dec::ZERO,
            credit: amount,
            fdebit: None,
            fcredit: None,
            rate_id: None,
            counterparty: None,
            dims: BTreeMap::new(),
            memo: None,
        }
    }
    /// A signed amount (debit positive) as a one-sided line.
    pub fn signed(account: &str, amount: Dec) -> Line {
        if amount.is_negative() {
            Line::cr(account, amount.neg())
        } else {
            Line::dr(account, amount)
        }
    }
    pub fn with_dims(mut self, dims: BTreeMap<String, String>) -> Line {
        self.dims = dims;
        self
    }
    pub fn net(&self) -> Result<Dec> {
        self.debit.sub(&self.credit)
    }
    pub fn fnet(&self) -> Result<Option<Dec>> {
        Ok(match (&self.fdebit, &self.fcredit) {
            (Some(d), Some(c)) => Some(d.sub(c)?),
            _ => None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: String,
    pub book: String,
    pub entity: String,
    pub period: String,
    pub entry_type: EntryType,
    pub date: Date,
    pub txn_ccy: String,
    pub lines: Vec<Line>,
    pub reverses: Option<String>,
    pub description: String,
    /// Monotone record sequence (the transaction clock; spec 08 §7).
    pub posted_seq: u64,
    pub posted_by: String,
    pub late: bool,
    /// Plan entries belong to a version.
    pub version: Option<String>,
    pub source_document: Option<String>,
    pub confidence: Option<Dec>,
}

impl Entry {
    pub fn new(book: &str, entity: &str, period: &str, ty: EntryType, date: Date, ccy: &str, lines: Vec<Line>) -> Entry {
        Entry {
            id: String::new(),
            book: book.into(),
            entity: entity.into(),
            period: period.into(),
            entry_type: ty,
            date,
            txn_ccy: ccy.into(),
            lines,
            reverses: None,
            description: String::new(),
            posted_seq: 0,
            posted_by: String::new(),
            late: false,
            version: None,
            source_document: None,
            confidence: None,
        }
    }
}

/// Valid-time account map from source account codes (spec 08 §3).
#[derive(Clone, Debug)]
pub struct AccountMapRow {
    pub book: String,
    pub source: String,
    pub account: String,
}

#[derive(Clone, Debug, Default)]
pub struct Ledger {
    pub calendar: Option<Calendar>,
    pub accounts: BTreeMap<(String, String), Account>,
    pub books: BTreeMap<String, Book>,
    pub entities: BTreeMap<String, Entity>,
    pub status: BTreeMap<(String, String), Vec<(u64, PeriodStatus)>>,
    pub entries: Vec<Entry>,
    pub account_map: Vec<AccountMapRow>,
    pub seq: u64,
    pub allow_restatement: bool,
    pub rounding: Option<Rounding>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CcyMode {
    Transaction,
    Functional,
}

#[derive(Clone, Debug, Default)]
pub struct Balance {
    pub debit: Dec,
    pub credit: Dec,
}

impl Ledger {
    pub fn cal(&self) -> Result<&Calendar> {
        self.calendar.as_ref().ok_or_else(|| Error::new(Code::Internal, "ledger has no calendar"))
    }

    pub fn period_idx(&self, key: &str) -> Result<usize> {
        self.cal()?
            .by_key(key)
            .ok_or_else(|| Error::new(Code::Domain, format!("{key} is not a leaf period")))
    }

    pub fn account(&self, book: &str, key: &str) -> Result<&Account> {
        self.accounts
            .get(&(book.to_string(), key.to_string()))
            .ok_or_else(|| Error::new(Code::Account, format!("account {key} is not in book {book}")))
    }

    pub fn tagged(&self, book: &str, tag: &str) -> Vec<&Account> {
        self.accounts.values().filter(|a| a.book == book && a.tags.contains(tag)).collect()
    }

    pub fn need_tag(&self, book: &str, tag: &str, rule: &str) -> Result<Vec<&Account>> {
        let v = self.tagged(book, tag);
        if v.is_empty() {
            return Err(Error::new(Code::Tag, format!("{rule} needs an account tagged `{tag}` in book {book}")).fix(format!("Tag an account with `{tag}`.")));
        }
        Ok(v)
    }

    pub fn period_status(&self, book: &str, period: &str, as_of_seq: Option<u64>) -> PeriodStatus {
        self.status
            .get(&(book.to_string(), period.to_string()))
            .and_then(|h| h.iter().rev().find(|(s, _)| as_of_seq.is_none_or(|a| *s <= a)).map(|x| x.1))
            .unwrap_or(PeriodStatus::Open)
    }

    pub fn set_status(&mut self, book: &str, period: &str, st: PeriodStatus) -> Result<()> {
        self.period_idx(period)?;
        self.seq += 1;
        self.status.entry((book.into(), period.into())).or_default().push((self.seq, st));
        Ok(())
    }

    fn validate(&self, e: &Entry) -> Result<bool> {
        let book = self
            .books
            .get(&e.book)
            .ok_or_else(|| Error::new(Code::Account, format!("unknown book {}", e.book)))?;
        if book.entity != e.entity && e.entry_type != EntryType::Elimination {
            return Err(Error::new(
                Code::Account,
                format!("book {} belongs to entity {}, not {}", e.book, book.entity, e.entity),
            ));
        }
        let entity = self
            .entities
            .get(&e.entity)
            .ok_or_else(|| Error::new(Code::Account, format!("unknown entity {}", e.entity)))?;
        self.period_idx(&e.period)?;
        if e.lines.is_empty() {
            return Err(Error::new(Code::Unbalanced, "an entry needs lines"));
        }
        let st = self.period_status(&e.book, &e.period, None);
        let mut late = false;
        match st {
            PeriodStatus::HardClosed => {
                if !(e.entry_type == EntryType::Restatement && self.allow_restatement) {
                    return Err(Error::new(Code::PeriodLock, format!("period {} of book {} is hard-closed", e.period, e.book))
                        .fix("Post a restatement entry (if the pack allows restatement) or reopen the period."));
                }
            }
            PeriodStatus::SoftClosed => late = true,
            PeriodStatus::Open => {}
        }
        let (mut dr, mut cr) = (Dec::ZERO, Dec::ZERO);
        let (mut fdr, mut fcr) = (Dec::ZERO, Dec::ZERO);
        let foreign = e.txn_ccy != entity.currency;
        let minor = ftern_types::currency::iso_minor(&e.txn_ccy).unwrap_or(2);
        for (i, l) in e.lines.iter().enumerate() {
            let acct = self.account(&e.book, &l.account)?;
            if !acct.ty.postable() {
                return Err(Error::new(
                    Code::Account,
                    format!("line {}: {} is a {} account and cannot be posted", i + 1, l.account, acct.ty.as_str()),
                ));
            }
            let one_sided = (l.debit.is_positive() && l.credit.is_zero()) || (l.credit.is_positive() && l.debit.is_zero());
            if !one_sided {
                return Err(Error::new(
                    Code::Unbalanced,
                    format!("line {}: exactly one of debit or credit must be positive", i + 1),
                ));
            }
            if l.debit.scale() > minor && l.debit.round(minor, Rounding::Down)? != l.debit
                || l.credit.scale() > minor && l.credit.round(minor, Rounding::Down)? != l.credit
            {
                return Err(Error::new(
                    Code::Currency,
                    format!("line {}: amounts must be at the {} minor unit ({minor} decimals)", i + 1, e.txn_ccy),
                ));
            }
            for d in &acct.required_dims {
                if !l.dims.contains_key(d) {
                    return Err(Error::new(
                        Code::Dimension,
                        format!("line {}: account {} requires dimension {d}", i + 1, l.account),
                    ));
                }
            }
            dr = dr.add(&l.debit)?;
            cr = cr.add(&l.credit)?;
            if foreign {
                let (Some(fd), Some(fc)) = (&l.fdebit, &l.fcredit) else {
                    return Err(Error::new(
                        Code::Currency,
                        format!(
                            "line {}: {} is not the functional currency {}; functional amounts and a rate are required",
                            i + 1,
                            e.txn_ccy,
                            entity.currency
                        ),
                    ));
                };
                if l.rate_id.is_none() {
                    return Err(Error::new(Code::Currency, format!("line {}: a foreign-currency line needs rate_id", i + 1)));
                }
                fdr = fdr.add(fd)?;
                fcr = fcr.add(fc)?;
            }
        }
        if dr != cr {
            return Err(Error::new(Code::Unbalanced, format!("debits {dr} ≠ credits {cr} ({})", e.txn_ccy)).cell(format!("difference {}", dr.sub(&cr)?)));
        }
        if foreign && fdr != fcr {
            return Err(Error::new(Code::Unbalanced, format!("functional debits {fdr} ≠ credits {fcr}")));
        }
        if e.entry_type == EntryType::Reversal {
            let orig_id = e
                .reverses
                .as_ref()
                .ok_or_else(|| Error::new(Code::Reversal, "a reversal must name the entry it reverses"))?;
            let orig = self
                .entries
                .iter()
                .find(|x| &x.id == orig_id)
                .ok_or_else(|| Error::new(Code::Reversal, format!("entry {orig_id} does not exist")))?;
            if self.entries.iter().any(|x| x.reverses.as_deref() == Some(orig_id)) {
                return Err(Error::new(Code::Reversal, format!("entry {orig_id} is already reversed")));
            }
            let swapped: Vec<(String, Dec, Dec)> = orig.lines.iter().map(|l| (l.account.clone(), l.credit, l.debit)).collect();
            let mine: Vec<(String, Dec, Dec)> = e.lines.iter().map(|l| (l.account.clone(), l.debit, l.credit)).collect();
            if swapped != mine {
                return Err(Error::new(
                    Code::Reversal,
                    "a reversal's lines must be the original lines with debit and credit swapped",
                ));
            }
        }
        Ok(late)
    }

    /// The only writer of actual journal lines (spec 08 §2).
    pub fn post_journal(&mut self, e: Entry, by: &str) -> Result<String> {
        Ok(self.post_journals(vec![e], by)?.remove(0))
    }

    /// Validate every entry, then commit all or none.
    pub fn post_journals(&mut self, entries: Vec<Entry>, by: &str) -> Result<Vec<String>> {
        let mut lates = vec![];
        for (i, e) in entries.iter().enumerate() {
            lates.push(self.validate(e).map_err(|mut err| {
                err.at.entry = Some(format!("#{}", i + 1));
                err
            })?);
        }
        let mut ids = vec![];
        for (mut e, late) in entries.into_iter().zip(lates) {
            self.seq += 1;
            e.posted_seq = self.seq;
            e.posted_by = by.to_string();
            e.late = late;
            if e.id.is_empty() {
                e.id = format!("JE{:08}", self.seq);
            }
            ids.push(e.id.clone());
            self.entries.push(e);
        }
        Ok(ids)
    }

    /// The reversal of a posted entry (proposed, not posted).
    pub fn reversal_of(&self, id: &str, period: Option<&str>) -> Result<Entry> {
        let o = self
            .entries
            .iter()
            .find(|e| e.id == id)
            .ok_or_else(|| Error::new(Code::Reversal, format!("entry {id} does not exist")))?;
        let mut r = o.clone();
        r.id = String::new();
        r.entry_type = EntryType::Reversal;
        r.reverses = Some(id.to_string());
        if let Some(p) = period {
            r.period = p.to_string();
        }
        for l in &mut r.lines {
            std::mem::swap(&mut l.debit, &mut l.credit);
            std::mem::swap(&mut l.fdebit, &mut l.fcredit);
        }
        r.description = format!("reversal of {id}");
        Ok(r)
    }

    /// Entries visible for a book/entity scope, period range, and recorded-time cut.
    /// `plan = Some((version, cut))` reads a plan version: actual entries before period index
    /// `cut` (the opening balances and stitched actuals) plus that version's plan entries.
    pub fn select<'a>(
        &'a self,
        book: &'a str,
        entity: Option<&'a str>,
        from: usize,
        to: usize,
        as_recorded: Option<u64>,
        plan: Option<(&'a str, usize)>,
    ) -> impl Iterator<Item = &'a Entry> + 'a {
        let cal = self.calendar.as_ref();
        self.entries.iter().filter(move |e| {
            let Some(i) = cal.and_then(|c| c.by_key(&e.period)) else { return false };
            e.book == book
                && entity.is_none_or(|x| e.entity == x)
                && as_recorded.is_none_or(|s| e.posted_seq <= s)
                && match (&e.version, plan) {
                    (None, None) => true,
                    (None, Some((_, cut))) => i < cut,
                    (Some(v), Some((p, _))) => v == p,
                    (Some(_), None) => false,
                }
                && i >= from
                && i <= to
        })
    }

    /// Account balances (debit and credit totals) over a period range.
    pub fn balances(
        &self,
        book: &str,
        entity: Option<&str>,
        from: usize,
        to: usize,
        as_recorded: Option<u64>,
        mode: CcyMode,
        exclude: &[EntryType],
        plan: Option<(&str, usize)>,
    ) -> Result<BTreeMap<String, Balance>> {
        let mut out: BTreeMap<String, Balance> = BTreeMap::new();
        for e in self.select(book, entity, from, to, as_recorded, plan) {
            if exclude.contains(&e.entry_type) {
                continue;
            }
            for l in &e.lines {
                let (d, c) = match mode {
                    CcyMode::Transaction => (l.debit, l.credit),
                    CcyMode::Functional => (l.fdebit.unwrap_or(l.debit), l.fcredit.unwrap_or(l.credit)),
                };
                let b = out.entry(l.account.clone()).or_default();
                b.debit = b.debit.add(&d)?;
                b.credit = b.credit.add(&c)?;
            }
        }
        Ok(out)
    }

    /// trial_balance_v1: balances at the end of `to` (from inception) or over a range.
    pub fn trial_balance(
        &self,
        book: &str,
        entity: Option<&str>,
        from: Option<usize>,
        to: usize,
        as_recorded: Option<u64>,
        mode: CcyMode,
        plan: Option<(&str, usize)>,
    ) -> Result<RunResult> {
        let ccy = self.books.get(book).map(|b| b.currency.clone()).unwrap_or_default();
        let mut r = RunResult::new("trial_balance", &["account", "name", "type", "debit", "credit", "presentation"]);
        r = r.arg("book", book).arg("to", &self.cal()?.periods[to].key);
        if let Some((v, _)) = plan {
            r = r.arg("version", v);
        }
        // A plan version reads its own scope: actuals before its first plan period, then its
        // plan entries (spec 10 §4), as every statement does.
        let bal = self.balances(book, entity, from.unwrap_or(0), to, as_recorded, mode, &[], plan)?;
        let (mut td, mut tc) = (Dec::ZERO, Dec::ZERO);
        for (k, b) in &bal {
            let a = self.account(book, k)?;
            if !a.ty.postable() {
                continue;
            }
            let net = b.debit.sub(&b.credit)?;
            let (d, c) = if net.is_negative() { (Dec::ZERO, net.neg()) } else { (net, Dec::ZERO) };
            td = td.add(&d)?;
            tc = tc.add(&c)?;
            let pres = a.presentation(&b.debit, &b.credit)?;
            r.row(vec![
                k.as_str().into(),
                a.name.as_str().into(),
                a.ty.as_str().into(),
                money(d, &ccy),
                money(c, &ccy),
                money(pres, &ccy),
            ]);
            r.lineage.push(LineageRow::operand(k, "journal_line", &format!("{book}/{k}"), net, &ccy));
        }
        r.identity_ok = td == tc;
        r.set("total_debit", money(td, &ccy));
        r.set("total_credit", money(tc, &ccy));
        if !r.identity_ok {
            return Err(identity("trial_balance_v1", "total debit = total credit", &td, &tc));
        }
        Ok(r)
    }

    fn map_account(&self, book: &str, source: &str) -> Option<String> {
        if self.accounts.contains_key(&(book.to_string(), source.to_string())) {
            return Some(source.to_string());
        }
        self.account_map
            .iter()
            .find(|m| m.book == book && m.source == source)
            .map(|m| m.account.clone())
    }

    /// load_trial_balance (spec 08 §3): balances per account at each period end, BS
    /// cumulative, IS year-to-date. Posts one `tb_load` entry per period with the activity,
    /// plus a `close` entry at each fiscal year boundary moving the prior year's P&L to
    /// retained earnings. The close is dated in the last period of the year it closes, as
    /// close_period_v1 dates a year-end close, so a plan version that opens on the next
    /// year's first period opens from closed balances. A TB that does not balance is rejected.
    pub fn load_trial_balance(&mut self, book: &str, rows: &[(String, String, Dec)], by: &str, suspense: Option<&str>) -> Result<RunResult> {
        let entity = self
            .books
            .get(book)
            .ok_or_else(|| Error::new(Code::Account, format!("unknown book {book}")))?
            .entity
            .clone();
        let ccy = self.books[book].currency.clone();
        // (period idx) -> account -> signed debit balance
        let mut by_period: BTreeMap<usize, BTreeMap<String, Dec>> = BTreeMap::new();
        let mut unmapped = BTreeMap::new();
        for (p, src, bal) in rows {
            let pi = self.period_idx(p)?;
            let acct = match self.map_account(book, src) {
                Some(a) => a,
                None => match suspense {
                    Some(s) => s.to_string(),
                    None => {
                        *unmapped.entry(src.clone()).or_insert(Dec::ZERO) = unmapped.get(src).copied().unwrap_or(Dec::ZERO).add(bal)?;
                        continue;
                    }
                },
            };
            let e = by_period.entry(pi).or_default().entry(acct).or_insert(Dec::ZERO);
            *e = e.add(bal)?;
        }
        if !unmapped.is_empty() {
            return Err(
                Error::new(Code::Map, format!("{} source account(s) are not mapped; nothing was loaded", unmapped.len()))
                    .cells(unmapped.iter().map(|(k, v)| format!("{k}: {v}"))),
            );
        }
        for (pi, accts) in &by_period {
            let s = sum(accts.values().copied())?;
            if !s.is_zero() {
                return Err(Error::new(
                    Code::Unbalanced,
                    format!("the trial balance for {} does not balance (net {s})", self.cal()?.periods[*pi].key),
                ));
            }
        }
        let re = self.need_tag(book, "retained_earnings", "load_trial_balance")?[0].key.clone();
        let cal = self.cal()?.clone();
        let mut entries = vec![];
        let mut prev: BTreeMap<String, Dec> = BTreeMap::new();
        let mut prev_fy: Option<i32> = None;
        let mut r = RunResult::new("load_trial_balance", &["period", "entry_type", "lines", "debit_total"]);
        let periods: Vec<usize> = by_period.keys().copied().collect();
        for pi in periods {
            let cur = &by_period[&pi];
            let p = &cal.periods[pi];
            let new_year = prev_fy.is_some_and(|y| y != p.fiscal_year);
            let mut close_lines = vec![];
            let mut closed = Dec::ZERO;
            let mut base = prev.clone();
            if new_year {
                for (k, b) in &prev {
                    if self.account(book, k)?.ty.is_is() && !b.is_zero() {
                        close_lines.push(Line::signed(k, b.neg()));
                        closed = closed.add(b)?;
                        base.insert(k.clone(), Dec::ZERO);
                    }
                }
                if !close_lines.is_empty() {
                    close_lines.push(Line::signed(&re, closed));
                    let e = base.entry(re.clone()).or_insert(Dec::ZERO);
                    *e = e.add(&closed)?;
                    // Date the close in the closed year's last period (spec 08 §3).
                    let closed_fy = prev_fy.expect("a new year follows a loaded one");
                    let last = cal
                        .periods
                        .iter()
                        .rev()
                        .find(|q| q.fiscal_year == closed_fy)
                        .ok_or_else(|| Error::new(Code::Internal, format!("no periods for FY{closed_fy}")))?;
                    let mut ce = Entry::new(book, &entity, &last.key, EntryType::Close, last.end.add_days(-1), &ccy, close_lines);
                    ce.description = format!("year-end close of FY{closed_fy} from trial balance");
                    entries.push(ce);
                }
            }
            let mut lines = vec![];
            let keys: BTreeSet<&String> = cur.keys().chain(base.keys()).collect();
            for k in keys {
                let act = cur.get(k).copied().unwrap_or(Dec::ZERO).sub(&base.get(k).copied().unwrap_or(Dec::ZERO))?;
                if !act.is_zero() {
                    lines.push(Line::signed(k, act));
                }
            }
            if !lines.is_empty() {
                let mut e = Entry::new(book, &entity, &p.key, EntryType::TbLoad, p.start, &ccy, lines);
                e.description = "trial balance load".into();
                entries.push(e);
            }
            prev = cur.clone();
            prev_fy = Some(p.fiscal_year);
        }
        for e in &entries {
            let dt = sum(e.lines.iter().map(|l| l.debit))?;
            r.row(vec![
                e.period.as_str().into(),
                e.entry_type.as_str().into(),
                SVal::Int(e.lines.len() as i64),
                money(dt, &ccy),
            ]);
        }
        let ids = self.post_journals(entries, by)?;
        r.set("entries", SVal::Int(ids.len() as i64));
        Ok(r)
    }

    /// close_period_v1 (spec 08 §6): the closing entry for a period (not posted).
    pub fn close_period(&self, book: &str, entity: &str, period: &str) -> Result<RunResult> {
        let pi = self.period_idx(period)?;
        let cye = self.need_tag(book, "current_year_earnings", "close_period_v1")?[0].key.clone();
        let ccy = self.books.get(book).map(|b| b.currency.clone()).unwrap_or_default();
        let bal = self.balances(book, Some(entity), 0, pi, None, CcyMode::Functional, &[], None)?;
        let mut lines = vec![];
        let mut net_credit = Dec::ZERO;
        for (k, b) in &bal {
            let a = self.account(book, k)?;
            if a.ty.is_is() {
                let net = b.debit.sub(&b.credit)?;
                if !net.is_zero() {
                    lines.push(Line::signed(k, net.neg()));
                    net_credit = net_credit.sub(&net)?;
                }
            }
        }
        let mut r = RunResult::new("close_period", &["account", "debit", "credit"]).arg("period", period);
        let cal = self.cal()?;
        let p = &cal.periods[pi];
        // Compare against unclosed net income for the current fiscal year (after any prior
        // mid-year close that already rolled P&L into current_year_earnings).
        let fy_start = cal.periods.iter().position(|x| x.fiscal_year == p.fiscal_year).unwrap_or(0);
        let mut ni_from = fy_start;
        for e in &self.entries {
            if e.book == book
                && e.entity == entity
                && e.entry_type == EntryType::Close
                && let Ok(ei) = self.period_idx(&e.period)
                && ei >= fy_start
                && ei <= pi
                && e.lines.iter().any(|l| l.account == cye)
            {
                ni_from = ni_from.max(ei + 1);
            }
        }
        let ni = if ni_from > pi {
            Dec::ZERO
        } else {
            self.net_income(book, Some(entity), ni_from, pi)?
        };
        if net_credit != ni {
            return Err(identity("close_period_v1", "closing entry net = net income", &net_credit, &ni));
        }
        if !lines.is_empty() {
            lines.push(Line::signed(&cye, net_credit.neg()));
        }
        let fy_end = self.cal()?.periods.get(pi + 1).is_none_or(|n| n.fiscal_year != p.fiscal_year);
        if fy_end && !lines.is_empty() {
            // At year end, current-year earnings (and dividends) roll to retained earnings.
            let re = self.need_tag(book, "retained_earnings", "close_period_v1")?[0].key.clone();
            let cye_bal = bal
                .get(&cye)
                .map(|b| b.credit.sub(&b.debit))
                .transpose()?
                .unwrap_or(Dec::ZERO)
                .add(&net_credit)?;
            let mut div = Dec::ZERO;
            for d in self.tagged(book, "dividends") {
                if let Some(b) = bal.get(&d.key) {
                    let n = b.debit.sub(&b.credit)?;
                    if !n.is_zero() {
                        lines.push(Line::signed(&d.key, n.neg()));
                        div = div.add(&n)?;
                    }
                }
            }
            if !cye_bal.is_zero() {
                lines.push(Line::signed(&cye, cye_bal));
            }
            let to_re = cye_bal.sub(&div)?;
            if !to_re.is_zero() {
                lines.push(Line::signed(&re, to_re.neg()));
            }
        }
        for l in &lines {
            r.row(vec![l.account.as_str().into(), money(l.debit, &ccy), money(l.credit, &ccy)]);
        }
        r.set("net_income", money(ni, &ccy));
        if !lines.is_empty() {
            let mut e = Entry::new(book, entity, period, EntryType::Close, p.end.add_days(-1), &ccy, merge_lines(lines)?);
            e.description = format!("close {period}");
            r.proposed.push(e);
        }
        Ok(r)
    }

    /// Net income (credit positive) over a range, excluding close entries.
    pub fn net_income(&self, book: &str, entity: Option<&str>, from: usize, to: usize) -> Result<Dec> {
        let bal = self.balances(book, entity, from, to, None, CcyMode::Functional, &[EntryType::Close], None)?;
        let mut ni = Dec::ZERO;
        for (k, b) in &bal {
            if self.account(book, k)?.ty.is_is() {
                ni = ni.add(&b.credit.sub(&b.debit)?)?;
            }
        }
        Ok(ni)
    }

    /// tie_out_v1 (spec 08 §5): subledger total vs GL presentation balance.
    pub fn tie_out(
        &self,
        book: &str,
        entity: &str,
        accounts: &[String],
        period: &str,
        subledger_total: Dec,
        reference: Option<Dec>,
        settings: &ftern_engine::Settings,
    ) -> Result<RunResult> {
        let pi = self.period_idx(period)?;
        let bal = self.balances(book, Some(entity), 0, pi, None, CcyMode::Functional, &[], None)?;
        let ccy = self.books.get(book).map(|b| b.currency.clone()).unwrap_or_default();
        let mut gl = Dec::ZERO;
        let mut r = RunResult::new("tie_out", &["account", "gl_presentation"]).arg("period", period);
        for a in accounts {
            let acct = self.account(book, a)?;
            let b = bal.get(a).cloned().unwrap_or_default();
            let p = acct.presentation(&b.debit, &b.credit)?;
            gl = gl.add(&p)?;
            r.row(vec![a.as_str().into(), money(p, &ccy)]);
        }
        let diff = subledger_total.sub(&gl)?;
        r.status = if diff.is_zero() {
            Status::Ok
        } else if settings.immaterial(&diff, &reference.unwrap_or(gl))? {
            Status::WithinMateriality
        } else {
            Status::Break
        };
        r.set("subledger_total", money(subledger_total, &ccy));
        r.set("gl_balance", money(gl, &ccy));
        r.set("difference", money(diff, &ccy));
        Ok(r)
    }
}

/// Combine lines on the same account into one net line (deterministic order).
pub fn merge_lines(lines: Vec<Line>) -> Result<Vec<Line>> {
    let mut net: BTreeMap<(String, BTreeMap<String, String>), Dec> = BTreeMap::new();
    for l in lines {
        let e = net.entry((l.account.clone(), l.dims.clone())).or_insert(Dec::ZERO);
        *e = e.add(&l.net()?)?;
    }
    Ok(net
        .into_iter()
        .filter(|(_, v)| !v.is_zero())
        .map(|((a, d), v)| Line::signed(&a, v).with_dims(d))
        .collect())
}

/// A straight-line schedule over leaf periods by days of intersection, exact by largest
/// remainder (spec 08 §8, §9).
pub fn straight_line(cal: &Calendar, total: &Dec, start: Date, end: Date, scale: u8) -> Result<Vec<(usize, Dec)>> {
    if end <= start {
        return Err(Error::new(Code::Domain, "schedule end must be after start"));
    }
    let mut idx = vec![];
    let mut days = vec![];
    for (i, p) in cal.periods.iter().enumerate() {
        let lo = start.max(p.start);
        let hi = end.min(p.end);
        let d = lo.days_until(&hi);
        if d > 0 {
            idx.push(i);
            days.push(Dec::from_i64(d as i64));
        }
    }
    if idx.is_empty() {
        return Err(Error::new(Code::Domain, "schedule does not overlap the calendar"));
    }
    let covered: i32 = days.iter().map(|d| d.to_i64().unwrap_or(0) as i32).sum();
    if covered != start.days_until(&end) {
        return Err(Error::new(Code::Domain, "schedule runs outside the calendar"));
    }
    let parts = distribute(total, &days, scale)?;
    Ok(idx.into_iter().zip(parts).collect())
}

#[derive(Clone, Debug)]
pub struct RevenueSchedule {
    pub id: String,
    pub book: String,
    pub entity: String,
    pub contract: String,
    pub amount: Dec,
    pub ccy: String,
    pub straight_line: bool,
    pub start: Date,
    pub end: Option<Date>,
    pub recognize_on: Option<Date>,
    pub deferred_account: String,
    pub revenue_account: String,
}

impl Ledger {
    /// recognize_revenue_v1 (spec 08 §9): proposed entries for one period. Already
    /// recognized (schedule, period) pairs are skipped and listed.
    pub fn recognize_revenue(&self, schedules: &[RevenueSchedule], book: &str, entity: &str, period: &str) -> Result<RunResult> {
        let pi = self.period_idx(period)?;
        let cal = self.cal()?;
        let p = &cal.periods[pi];
        let mut r = RunResult::new("recognize_revenue", &["schedule", "amount"]).arg("period", period);
        let mut skipped = vec![];
        for s in schedules.iter().filter(|s| s.book == book && s.entity == entity) {
            let marker = format!("revrec:{}:{}", s.id, period);
            if self.entries.iter().any(|e| e.description == marker) {
                skipped.push(s.id.clone());
                continue;
            }
            let minor = ftern_types::currency::iso_minor(&s.ccy).unwrap_or(2);
            let amt = if s.straight_line {
                let end = s.end.ok_or_else(|| Error::new(Code::Domain, format!("schedule {} needs an end date", s.id)))?;
                straight_line(cal, &s.amount, s.start, end, minor)?
                    .into_iter()
                    .find(|(i, _)| *i == pi)
                    .map(|x| x.1)
                    .unwrap_or(Dec::ZERO)
            } else {
                let on = s
                    .recognize_on
                    .ok_or_else(|| Error::new(Code::Domain, format!("schedule {} needs recognize_on", s.id)))?;
                if p.start <= on && on < p.end { s.amount } else { Dec::ZERO }
            };
            if amt.is_zero() {
                continue;
            }
            let lines = vec![Line::dr(&s.deferred_account, amt), Line::cr(&s.revenue_account, amt)];
            let mut e = Entry::new(book, entity, period, EntryType::Accrual, p.end.add_days(-1), &s.ccy, lines);
            e.description = marker;
            r.proposed.push(e);
            r.row(vec![s.id.as_str().into(), money(amt, &s.ccy)]);
            r.lineage.push(LineageRow::operand(&s.revenue_account, "revenue_schedule", &s.id, amt, &s.ccy));
        }
        r.set("skipped", SVal::Text(skipped.join(",")));
        Ok(r)
    }
}
