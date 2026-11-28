//! Vahikosha office database.
//!
//! Only the Vahikosha Server opens this database. It is SQLite, encrypted with SQLCipher,
//! in WAL mode with foreign keys enforced. All writes go through one writer connection
//! inside an immediate transaction; reads use a small pool of separate connections.

pub mod audit;
pub mod clock;
pub mod error;
pub mod ids;
pub mod migrate;
pub mod store;

pub use error::{Error, Result};
pub use store::{DbKey, FileReport, Store, StoreOptions, verify_file};
