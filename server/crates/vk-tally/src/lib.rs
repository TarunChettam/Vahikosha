//! Reads TallyPrime (and Tally.ERP 9) through Tally's XML interface, by default on port 9000.
//!
//! This crate is read only. It builds export requests, sends them, and turns Tally's replies
//! into plain Rust values. Vahikosha never writes to Tally from here: entries reach Tally only
//! when the Owner or an Accountant presses "Push to Tally", which lives elsewhere.
//!
//! The two Tally products reply in slightly different shapes (for example GSTIN sits in
//! `LEDGSTREGDETAILS.LIST` on TallyPrime 3+ and in `PARTYGSTIN` on Tally.ERP 9). The parsers
//! accept both, so the same code reads either product.

pub mod client;
pub mod error;
pub mod model;
pub mod parse;
pub mod request;
pub mod value;
pub mod xml;

pub use client::{Product, TallyClient};
pub use error::{Result, TallyError};
pub use model::*;
