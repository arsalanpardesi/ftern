//! ftern values (spec 03): exact decimal, rounding, largest remainder, currencies, units,
//! dates, fiscal calendars, day counts and the reference transcendental functions.
//! No I/O and no database: every numeric rule is testable here.

pub mod calendar;
pub mod currency;
pub mod date;
pub mod daycount;
pub mod dec;
pub mod distribute;
pub mod error;
pub mod transcendental;
pub mod unit;

pub use calendar::{Calendar, Period, Scheme, YearEnd};
pub use date::{Date, MAX_TIMESTAMP_US, format_timestamp_us, parse_timestamp_us};
pub use daycount::{DayCount, yearfrac};
pub use dec::{Dec, Rounding};
pub use distribute::{distribute, round_preserving};
pub use error::{At, Code, Error, Result, err};
pub use unit::UnitSig;

/// The spec version this implementation conforms to (spec 17 §4).
pub const SPEC_VERSION: &str = "0.3.0";
