# Phase 1 SQLite load test

Run: `cargo run -p vk-store --release --example load_test`
(source: `server/crates/vk-store/examples/load_test.rs`)

The office database as the server opens it: SQLCipher-encrypted SQLite, WAL, foreign keys on,
synchronous FULL, one writer plus a pool of readers. Bench tables are shaped like the party and
voucher tables coming in Phases 3 to 5, with their planned indexes.

## Result (28 Nov 2026, cloud build machine, release build)

Loaded 50,000 parties, 250,000 vouchers and 1,000,000 voucher lines in 44 s.
Encrypted file: 103 MB.

10 users reading continuously while one writer saved a voucher (4 lines + audit entry) every
~5 ms, for 20 s: 693,824 reads (about 34,700 a second) and 2,990 saves (150 a second).

| Operation | p50 ms | p95 ms | p99 ms |
|---|---:|---:|---:|
| Party search (name prefix, 20 rows) | 0.25 | 1.44 | 2.29 |
| Party ledger (last 50 vouchers) | 0.33 | 1.51 | 2.39 |
| Party outstanding (sum over all vouchers) | 0.02 | 0.12 | 0.77 |
| Previous billed price of an item to a party | 0.07 | 0.47 | 1.05 |
| Save voucher + 4 lines + audit entry | 1.36 | 2.67 | 4.68 |

Full integrity check of the database: 21.8 s. Backup copy plus full check of the copy: 23.4 s.
Both run on a snapshot, so people keep working during a backup.

## Reading it

Every interactive query stays under 2.5 ms at p99 with 10 people working at once, and saves stay
under 5 ms, far inside what a person notices. SQLite with WAL is comfortably sized for the
target (10 users, 50k parties, 1M lines). Re-run this on the office PC before go-live; a desktop
SSD is usually faster than this machine.
