//! ftern operators (spec 08–12): ledger, statements and cash, currency, consolidation and
//! planning. Every operator returns a `RunResult` and either satisfies its identity or fails.

// Reviewed lint allowances:
// - needless_range_loop: loops over period indexes use the index as a calendar position.
// - too_many_arguments: operator signatures mirror the spec's argument lists.
// - type_complexity: row tuples are local to one operator and read clearer inline.
#![allow(clippy::needless_range_loop, clippy::too_many_arguments, clippy::type_complexity)]

pub mod common;
pub mod consol;
pub mod fxops;
pub mod ledger;
pub mod planning;
pub mod schedules;
pub mod statements;

pub use common::{LineageRow, RunResult, SVal, Status};
pub use ledger::{Account, AccountType, Book, CcyMode, Entity, Entry, EntryType, Ledger, Line, PeriodStatus};

#[cfg(test)]
mod tests;
