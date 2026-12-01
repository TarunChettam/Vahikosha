//! Reads TallyPrime (and Tally.ERP 9) through Tally's XML interface, by default on port 9000.
//!
//! It builds export requests, sends them, and turns Tally's replies into plain Rust values.
//! The one write path is `push`: entries reach Tally only when the Owner or an Accountant
//! presses "Push to Tally" in Vahikosha, never automatically.
//!
//! The two Tally products reply in slightly different shapes (for example GSTIN sits in
//! `LEDGSTREGDETAILS.LIST` on TallyPrime 3+ and in `PARTYGSTIN` on Tally.ERP 9). The parsers
//! accept both, so the same code reads either product.

pub mod client;
pub mod error;
pub mod model;
pub mod parse;
pub mod push;
pub mod request;
pub mod value;
pub mod wire;
pub mod xml;

pub use client::{Product, TallyClient};
pub use error::{Result, TallyError};
pub use model::*;
