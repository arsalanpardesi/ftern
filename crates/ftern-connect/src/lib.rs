//! Host-only ERP and accounting connectors for `ftern` (connectors_spec).
//!
//! Architecture:
//! `ERP API ──extract──▶ immutable Snapshot ──map & tie-out──▶ existing ledger loaders`
//!
//! Security:
//! - Host-only: `ftern-agent` does not depend on this crate, and no agent verb reaches it.
//! - Live network extraction requires `Workspace::allow_remote_sources == true` (`FTERN_GUARD`
//!   otherwise), which agents can never enable.
//! - Credentials come only from environment variables or `FTERN_CONNECT_CREDENTIALS` and are
//!   never stored in the workspace or echoed in errors.

pub mod config;
pub mod creds;
pub mod http;
pub mod qbo;
pub mod snapshot;
pub mod sync;
pub mod xero;

pub use config::{ConnectorConfig, ConnectorKind, Environment, Grain, SegmentRule};
pub use qbo::QuickBooks;
pub use snapshot::{AccountRow, ControlTotalRow, FxRateRow, JournalRow, MemberRow, Snapshot, SnapshotManifest, TbRow};
pub use sync::{PeriodSyncReport, Proposal, SyncOpts, SyncReport, propose, status, sync_snapshot};
pub use xero::Xero;

use ftern::Workspace;
use ftern_types::{Code, Error, Result};

/// Trait implemented by each vendor connector (QuickBooks Online, Xero, …).
pub trait Connector {
    fn kind(&self) -> ConnectorKind;

    /// Authenticate and read one reference object without writing anything.
    fn test_connection(&self, cfg: &ConnectorConfig) -> Result<serde_json::Value>;

    /// Extract raw data into an immutable [`Snapshot`] conforming to the staging contract.
    fn extract(&self, cfg: &ConnectorConfig, periods: Option<&(String, String)>) -> Result<Snapshot>;
}

/// Enforce the `allow_remote_sources` network gate before opening any socket (connectors_spec §8).
pub fn require_remote_allowed(ws: &Workspace) -> Result<()> {
    if !ws.allow_remote_sources {
        return Err(Error::new(
            Code::Guard,
            "remote connector sync is disabled: workspace setting allow_remote_sources is false",
        )
        .fix("Enable it as the host with `ftern allow-remote-sources true` (agents cannot enable it)."));
    }
    Ok(())
}
