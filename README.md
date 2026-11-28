# Vahikosha

Your books. Your data. Your control.

Vahikosha runs a business's day-to-day operations (parties, collections, orders, stock, dispatch,
service) alongside TallyPrime, which stays the accounting system of record.

## Layout

| Folder | What it is |
| --- | --- |
| `server/` | Vahikosha Server: runs on the office PC as a Windows Service. Owns the SQLite database, the Local API, the Tally connector, sync and backups. Rust. |
| `windows-app/` | Windows app (Tauri 2 + React + TypeScript). Talks only to the Local API. |
| `android-app/` | Android app (Kotlin, Jetpack Compose, Room). Own encrypted copy, offline outbox. |
| `design-tokens/` | One source for colours, type and spacing, generated into CSS and a Compose theme. |
| `api-contract/` | OpenAPI description of the Local API; clients are generated from it. |
| `docs/` | Architecture notes and decisions. |

## Rules

- Only the Vahikosha Server opens the database file. Never over a network share.
- Permissions are checked on the server for every call, not only hidden in the screens.
- Records are never physically deleted; the audit log is append-only and hash-chained.

## Build and test (server)

```
cargo test --workspace
```
