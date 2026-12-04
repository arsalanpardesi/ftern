//! Immutable raw snapshot & staging contract.
//!
//! Every connector extracts ERP data into a `Snapshot` whose amounts are exact `Dec` values
//! (never floats). Snapshots are content-addressed by SHA-256 and serialized deterministically
//! (`BTreeMap` order) so they can be archived, replayed in tests, and traced via provenance URIs.

use ftern_types::{Code, Dec, Error, Result};
use serde_json::{Value as J, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;

/// Trial balance row in the staging contract.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TbRow {
    pub entity: String,
    pub period_key: String,
    pub source_account: String,
    pub segments: BTreeMap<String, String>,
    pub debit: Dec,
    pub credit: Dec,
    pub currency: String,
    /// `"activity"` (period movement) or `"balance"` (cumulative balance).
    pub basis: String,
    pub source_locator: Option<String>,
}

/// Journal line row in the staging contract.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalRow {
    pub source_entry_id: String,
    pub line_no: u32,
    pub entity: String,
    pub period_key: String,
    pub entry_date: String,
    pub source_account: String,
    pub segments: BTreeMap<String, String>,
    pub debit: Dec,
    pub credit: Dec,
    pub txn_ccy: String,
    pub memo: Option<String>,
    pub source_locator: Option<String>,
}

/// ERP control total row for independent tie-out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlTotalRow {
    pub entity: String,
    pub period_key: String,
    pub source_account: String,
    pub debit: Dec,
    pub credit: Dec,
    pub currency: String,
    /// `"activity"` (period movement, the default) or `"balance"` (balance at period end:
    /// balance sheet cumulative, income statement fiscal year to date).
    pub basis: String,
}

/// Source chart-of-accounts row (used by `ftern connect propose`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountRow {
    pub source_account: String,
    pub name: String,
    pub kind: String,
    pub parent: Option<String>,
}

/// Source member row (departments, classes, locations, etc.).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberRow {
    pub dim: String,
    pub key: String,
    pub name: String,
    pub parent: Option<String>,
}

/// FX rate row from the ERP.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FxRateRow {
    pub base: String,
    pub quote: String,
    pub rate_type: String,
    pub valid_from: String,
    pub valid_to: String,
    pub price: Dec,
}

/// Metadata manifest for an immutable snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotManifest {
    pub snapshot_id: String,
    pub connector: String,
    pub account: String,
    pub grain: String,
    pub extracted_at: String,
    pub extracted_by: String,
    pub content_sha256: String,
    pub row_counts: BTreeMap<String, usize>,
    /// Periods for which the extract holds a complete set of control totals (a period whose
    /// control rows are all zero has none). Empty means: the periods that appear in
    /// `control_totals`.
    pub control_periods: Vec<String>,
}

impl SnapshotManifest {
    /// Provenance URI (`<connector>://<account>/<grain>/<snapshot-id>`).
    /// Identifies the snapshot; never fetched or followed.
    pub fn uri(&self) -> String {
        format!("{}://{}/{}/{}", self.connector, self.account, self.grain, self.snapshot_id)
    }
}

/// Complete extracted snapshot conforming to the staging contract.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub manifest: SnapshotManifest,
    pub accounts: Vec<AccountRow>,
    pub members: Vec<MemberRow>,
    pub trial_balance: Vec<TbRow>,
    pub journals: Vec<JournalRow>,
    pub fx_rates: Vec<FxRateRow>,
    pub control_totals: Vec<ControlTotalRow>,
}

fn dec_s(d: &Dec) -> String {
    d.to_string()
}

fn parse_dec(v: &J, field: &str) -> Result<Dec> {
    let s = v
        .as_str()
        .ok_or_else(|| Error::new(Code::Parse, format!("snapshot field {field} must be a decimal string")))?;
    Dec::parse(s)
}

fn str_field(obj: &serde_json::Map<String, J>, k: &str) -> Result<String> {
    obj.get(k)
        .and_then(|v| v.as_str())
        .map(String::from)
        .ok_or_else(|| Error::new(Code::Parse, format!("snapshot missing string field {k:?}")))
}

fn opt_str(obj: &serde_json::Map<String, J>, k: &str) -> Option<String> {
    obj.get(k).and_then(|v| v.as_str()).map(String::from)
}

fn segments_from_json(v: Option<&J>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Some(m) = v.and_then(|x| x.as_object()) {
        for (k, val) in m {
            if let Some(s) = val.as_str() {
                out.insert(k.clone(), s.to_string());
            }
        }
    }
    out
}

impl Snapshot {
    /// Serialize the data payload deterministically and compute its SHA-256 hash.
    pub fn data_json(&self) -> J {
        json!({
            "accounts": self.accounts.iter().map(|a| json!({
                "source_account": a.source_account,
                "name": a.name,
                "kind": a.kind,
                "parent": a.parent,
            })).collect::<Vec<_>>(),
            "members": self.members.iter().map(|m| json!({
                "dim": m.dim,
                "key": m.key,
                "name": m.name,
                "parent": m.parent,
            })).collect::<Vec<_>>(),
            "trial_balance": self.trial_balance.iter().map(|r| json!({
                "entity": r.entity,
                "period_key": r.period_key,
                "source_account": r.source_account,
                "segments": r.segments,
                "debit": dec_s(&r.debit),
                "credit": dec_s(&r.credit),
                "currency": r.currency,
                "basis": r.basis,
                "source_locator": r.source_locator,
            })).collect::<Vec<_>>(),
            "journals": self.journals.iter().map(|r| json!({
                "source_entry_id": r.source_entry_id,
                "line_no": r.line_no,
                "entity": r.entity,
                "period_key": r.period_key,
                "entry_date": r.entry_date,
                "source_account": r.source_account,
                "segments": r.segments,
                "debit": dec_s(&r.debit),
                "credit": dec_s(&r.credit),
                "txn_ccy": r.txn_ccy,
                "memo": r.memo,
                "source_locator": r.source_locator,
            })).collect::<Vec<_>>(),
            "fx_rates": self.fx_rates.iter().map(|r| json!({
                "base": r.base,
                "quote": r.quote,
                "rate_type": r.rate_type,
                "valid_from": r.valid_from,
                "valid_to": r.valid_to,
                "price": dec_s(&r.price),
            })).collect::<Vec<_>>(),
            "control_totals": self.control_totals.iter().map(|r| {
                let mut o = json!({
                    "entity": r.entity,
                    "period_key": r.period_key,
                    "source_account": r.source_account,
                    "debit": dec_s(&r.debit),
                    "credit": dec_s(&r.credit),
                    "currency": r.currency,
                });
                // Written only when not the default, so older snapshots keep their hash.
                if r.basis != "activity" {
                    o["basis"] = json!(r.basis);
                }
                o
            }).collect::<Vec<_>>(),
        })
    }

    /// Recompute content SHA-256 and row counts on the manifest.
    pub fn seal(&mut self) {
        let data_bytes = serde_json::to_vec(&self.data_json()).unwrap_or_default();
        let mut h = Sha256::new();
        h.update(&data_bytes);
        self.manifest.content_sha256 = hex::encode(h.finalize());
        let mut counts = BTreeMap::new();
        counts.insert("accounts".into(), self.accounts.len());
        counts.insert("members".into(), self.members.len());
        counts.insert("trial_balance".into(), self.trial_balance.len());
        counts.insert("journals".into(), self.journals.len());
        counts.insert("fx_rates".into(), self.fx_rates.len());
        counts.insert("control_totals".into(), self.control_totals.len());
        self.manifest.row_counts = counts;
    }

    /// Write immutable `manifest.json` + `data.json` into `dir`. Refuses to overwrite an
    /// existing snapshot.
    pub fn write_dir(&mut self, dir: &Path) -> Result<()> {
        self.seal();
        if dir.join("manifest.json").exists() {
            return Err(Error::new(Code::Io, format!("snapshot already exists at {}", dir.display())));
        }
        std::fs::create_dir_all(dir).map_err(|e| Error::new(Code::Io, format!("cannot create {}: {e}", dir.display())))?;
        let data_text = serde_json::to_string_pretty(&self.data_json()).map_err(|e| Error::new(Code::Internal, e.to_string()))?;
        let manifest_json = json!({
            "snapshot_id": self.manifest.snapshot_id,
            "connector": self.manifest.connector,
            "account": self.manifest.account,
            "grain": self.manifest.grain,
            "extracted_at": self.manifest.extracted_at,
            "extracted_by": self.manifest.extracted_by,
            "content_sha256": self.manifest.content_sha256,
            "row_counts": self.manifest.row_counts,
            "control_periods": self.manifest.control_periods,
        });
        let manifest_text = serde_json::to_string_pretty(&manifest_json).map_err(|e| Error::new(Code::Internal, e.to_string()))?;
        std::fs::write(dir.join("data.json"), data_text).map_err(|e| Error::new(Code::Io, format!("cannot write data.json: {e}")))?;
        std::fs::write(dir.join("manifest.json"), manifest_text).map_err(|e| Error::new(Code::Io, format!("cannot write manifest.json: {e}")))?;
        Ok(())
    }

    /// Load a snapshot directory and verify its SHA-256 content hash.
    pub fn read_dir(dir: &Path) -> Result<Self> {
        let m_text = std::fs::read_to_string(dir.join("manifest.json"))
            .map_err(|e| Error::new(Code::Io, format!("cannot read manifest.json in {}: {e}", dir.display())))?;
        let d_text =
            std::fs::read_to_string(dir.join("data.json")).map_err(|e| Error::new(Code::Io, format!("cannot read data.json in {}: {e}", dir.display())))?;
        let mj: J = serde_json::from_str(&m_text).map_err(|e| Error::new(Code::Parse, format!("invalid manifest.json: {e}")))?;
        let dj: J = serde_json::from_str(&d_text).map_err(|e| Error::new(Code::Parse, format!("invalid data.json: {e}")))?;
        let mo = mj.as_object().ok_or_else(|| Error::new(Code::Parse, "manifest.json must be an object"))?;
        let do_ = dj.as_object().ok_or_else(|| Error::new(Code::Parse, "data.json must be an object"))?;

        let mut row_counts = BTreeMap::new();
        if let Some(rc) = mo.get("row_counts").and_then(|v| v.as_object()) {
            for (k, v) in rc {
                if let Some(n) = v.as_u64() {
                    row_counts.insert(k.clone(), n as usize);
                }
            }
        }
        let manifest = SnapshotManifest {
            snapshot_id: str_field(mo, "snapshot_id")?,
            connector: str_field(mo, "connector")?,
            account: str_field(mo, "account")?,
            grain: str_field(mo, "grain")?,
            extracted_at: str_field(mo, "extracted_at")?,
            extracted_by: str_field(mo, "extracted_by")?,
            content_sha256: str_field(mo, "content_sha256")?,
            row_counts,
            control_periods: mo
                .get("control_periods")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                .unwrap_or_default(),
        };

        let mut accounts = vec![];
        if let Some(arr) = do_.get("accounts").and_then(|v| v.as_array()) {
            for item in arr {
                let o = item.as_object().ok_or_else(|| Error::new(Code::Parse, "account row must be object"))?;
                accounts.push(AccountRow {
                    source_account: str_field(o, "source_account")?,
                    name: str_field(o, "name")?,
                    kind: opt_str(o, "kind").unwrap_or_default(),
                    parent: opt_str(o, "parent"),
                });
            }
        }

        let mut members = vec![];
        if let Some(arr) = do_.get("members").and_then(|v| v.as_array()) {
            for item in arr {
                let o = item.as_object().ok_or_else(|| Error::new(Code::Parse, "member row must be object"))?;
                members.push(MemberRow {
                    dim: str_field(o, "dim")?,
                    key: str_field(o, "key")?,
                    name: str_field(o, "name")?,
                    parent: opt_str(o, "parent"),
                });
            }
        }

        let mut trial_balance = vec![];
        if let Some(arr) = do_.get("trial_balance").and_then(|v| v.as_array()) {
            for item in arr {
                let o = item.as_object().ok_or_else(|| Error::new(Code::Parse, "tb row must be object"))?;
                trial_balance.push(TbRow {
                    entity: str_field(o, "entity")?,
                    period_key: str_field(o, "period_key")?,
                    source_account: str_field(o, "source_account")?,
                    segments: segments_from_json(o.get("segments")),
                    debit: parse_dec(o.get("debit").unwrap_or(&J::Null), "debit")?,
                    credit: parse_dec(o.get("credit").unwrap_or(&J::Null), "credit")?,
                    currency: str_field(o, "currency")?,
                    basis: opt_str(o, "basis").unwrap_or_else(|| "activity".into()),
                    source_locator: opt_str(o, "source_locator"),
                });
            }
        }

        let mut journals = vec![];
        if let Some(arr) = do_.get("journals").and_then(|v| v.as_array()) {
            for item in arr {
                let o = item.as_object().ok_or_else(|| Error::new(Code::Parse, "journal row must be object"))?;
                journals.push(JournalRow {
                    source_entry_id: str_field(o, "source_entry_id")?,
                    line_no: o
                        .get("line_no")
                        .and_then(|v| v.as_u64())
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| Error::new(Code::Parse, "journal row needs an integer line_no"))?,
                    entity: str_field(o, "entity")?,
                    period_key: str_field(o, "period_key")?,
                    entry_date: str_field(o, "entry_date")?,
                    source_account: str_field(o, "source_account")?,
                    segments: segments_from_json(o.get("segments")),
                    debit: parse_dec(o.get("debit").unwrap_or(&J::Null), "debit")?,
                    credit: parse_dec(o.get("credit").unwrap_or(&J::Null), "credit")?,
                    txn_ccy: str_field(o, "txn_ccy")?,
                    memo: opt_str(o, "memo"),
                    source_locator: opt_str(o, "source_locator"),
                });
            }
        }

        let mut fx_rates = vec![];
        if let Some(arr) = do_.get("fx_rates").and_then(|v| v.as_array()) {
            for item in arr {
                let o = item.as_object().ok_or_else(|| Error::new(Code::Parse, "fx row must be object"))?;
                fx_rates.push(FxRateRow {
                    base: str_field(o, "base")?,
                    quote: str_field(o, "quote")?,
                    rate_type: str_field(o, "rate_type")?,
                    valid_from: str_field(o, "valid_from")?,
                    valid_to: str_field(o, "valid_to")?,
                    price: parse_dec(o.get("price").unwrap_or(&J::Null), "price")?,
                });
            }
        }

        let mut control_totals = vec![];
        if let Some(arr) = do_.get("control_totals").and_then(|v| v.as_array()) {
            for item in arr {
                let o = item.as_object().ok_or_else(|| Error::new(Code::Parse, "control_total row must be object"))?;
                control_totals.push(ControlTotalRow {
                    entity: str_field(o, "entity")?,
                    period_key: str_field(o, "period_key")?,
                    source_account: str_field(o, "source_account")?,
                    debit: parse_dec(o.get("debit").unwrap_or(&J::Null), "debit")?,
                    credit: parse_dec(o.get("credit").unwrap_or(&J::Null), "credit")?,
                    currency: str_field(o, "currency")?,
                    basis: opt_str(o, "basis").unwrap_or_else(|| "activity".into()),
                });
            }
        }

        let expected_hash = manifest.content_sha256.clone();
        let mut snap = Snapshot {
            manifest,
            accounts,
            members,
            trial_balance,
            journals,
            fx_rates,
            control_totals,
        };
        if expected_hash.is_empty() {
            return Err(Error::new(Code::Tamper, format!("snapshot {} has no content_sha256", dir.display())));
        }
        snap.seal();
        if snap.manifest.content_sha256 != expected_hash {
            return Err(Error::new(
                Code::Tamper,
                format!(
                    "snapshot {} content hash mismatch (expected {}, got {})",
                    dir.display(),
                    expected_hash,
                    snap.manifest.content_sha256
                ),
            ));
        }
        Ok(snap)
    }
}
