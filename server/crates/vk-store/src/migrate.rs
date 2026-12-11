//! Schema migrations.
//!
//! Migrations are SQL files compiled into the server. Each is applied once, in its own
//! transaction, and recorded with a SHA-256 checksum. On every start the checksums of
//! applied migrations are compared, so an edited migration is caught instead of silently
//! producing two different schemas in the field. A database made by a newer version is
//! refused rather than opened by older code.

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::{Error, Result, clock::now_ms};

pub struct Migration {
    pub version: i64,
    pub name: &'static str,
    pub sql: &'static str,
}

pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "foundation",
        sql: include_str!("../migrations/0001_foundation.sql"),
    },
    Migration {
        version: 2,
        name: "tally",
        sql: include_str!("../migrations/0002_tally.sql"),
    },
    Migration {
        version: 3,
        name: "tally_speed",
        sql: include_str!("../migrations/0003_tally_speed.sql"),
    },
    Migration {
        version: 4,
        name: "tally_push",
        sql: include_str!("../migrations/0004_tally_push.sql"),
    },
    Migration {
        version: 5,
        name: "browser_devices",
        sql: include_str!("../migrations/0005_browser_devices.sql"),
    },
    Migration {
        version: 6,
        name: "parties",
        sql: include_str!("../migrations/0006_parties.sql"),
    },
    Migration {
        version: 7,
        name: "money",
        sql: include_str!("../migrations/0007_money.sql"),
    },
    Migration {
        version: 8,
        name: "products",
        sql: include_str!("../migrations/0008_products.sql"),
    },
    Migration {
        version: 9,
        name: "prices",
        sql: include_str!("../migrations/0009_prices.sql"),
    },
    Migration {
        version: 10,
        name: "companies",
        sql: include_str!("../migrations/0010_companies.sql"),
    },
    Migration {
        version: 11,
        name: "party codes",
        sql: include_str!("../migrations/0011_party_codes.sql"),
    },
    Migration {
        version: 12,
        name: "share choice",
        sql: include_str!("../migrations/0012_share_choice.sql"),
    },
    Migration {
        version: 13,
        name: "tally join and ledger aliases",
        sql: include_str!("../migrations/0013_tally_join.sql"),
    },
    Migration {
        version: 14,
        name: "one pc link",
        sql: include_str!("../migrations/0014_one_pc_link.sql"),
    },
    Migration {
        version: 15,
        name: "merge pc links",
        sql: include_str!("../migrations/0015_merge_pc_links.sql"),
    },
    Migration {
        version: 16,
        name: "companies view",
        sql: include_str!("../migrations/0016_companies_view.sql"),
    },
    Migration {
        version: 17,
        name: "sales",
        sql: include_str!("../migrations/0017_sales.sql"),
    },
    Migration {
        version: 18,
        name: "dispatch",
        sql: include_str!("../migrations/0018_dispatch.sql"),
    },
    Migration {
        version: 19,
        name: "routes",
        sql: include_str!("../migrations/0019_routes.sql"),
    },
    Migration {
        version: 20,
        name: "hide removed devices and people",
        sql: include_str!("../migrations/0020_hide_removed.sql"),
    },
    Migration {
        version: 21,
        name: "attachments",
        sql: include_str!("../migrations/0021_attachments.sql"),
    },
];

pub fn latest_version() -> i64 {
    MIGRATIONS.last().map(|m| m.version).unwrap_or(0)
}

fn checksum(sql: &str) -> String {
    hex::encode(Sha256::digest(sql.as_bytes()))
}

/// Bring the schema up to date. Returns the versions that were applied now.
pub fn run(conn: &mut Connection) -> Result<Vec<i64>> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_version (
            version     INTEGER PRIMARY KEY,
            name        TEXT NOT NULL,
            checksum    TEXT NOT NULL,
            applied_at  INTEGER NOT NULL
        );",
    )?;

    let found: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_version",
        [],
        |r| r.get(0),
    )?;
    let known = latest_version();
    if found > known {
        return Err(Error::SchemaTooNew { found, known });
    }

    let mut applied = Vec::new();
    for m in MIGRATIONS {
        let sum = checksum(m.sql);
        let existing: Option<String> = conn
            .query_row(
                "SELECT checksum FROM schema_version WHERE version = ?1",
                [m.version],
                |r| r.get(0),
            )
            .optional()?;
        match existing {
            Some(s) if s == sum => continue,
            Some(_) => {
                return Err(Error::MigrationChanged {
                    version: m.version,
                    name: m.name.to_string(),
                });
            }
            None => {
                let tx =
                    conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                tx.execute_batch(m.sql)?;
                tx.execute(
                    "INSERT INTO schema_version (version, name, checksum, applied_at) VALUES (?1, ?2, ?3, ?4)",
                    params![m.version, m.name, sum, now_ms()],
                )?;
                tx.commit()?;
                applied.push(m.version);
            }
        }
    }
    Ok(applied)
}

/// The upgrade step that merges links of the same PC into one (also run by tests on fixtures).
pub const MERGE_PC_LINKS_SQL: &str = include_str!("../migrations/0015_merge_pc_links.sql");
