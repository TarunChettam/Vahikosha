# Vahikosha

Your books. Your data. Your control.

Vahikosha runs a business's day-to-day operations (parties, collections, orders, stock, dispatch,
service) alongside TallyPrime, which stays the accounting system of record.

## Layout

| Folder | What it is |
| --- | --- |
| `server/` | Vahikosha Server: runs on the office PC as a Windows Service. Owns the SQLite database, the Local API, the Tally connector, sync and backups. Rust. |
| `windows-app/` | Windows app (Tauri 2 + React + TypeScript). Talks only to the Local API. |
| `shared/vk-protect/` | Protects keys on disk with Windows DPAPI (used by the server and the Windows app). |
| `android-app/` | Android app (Kotlin, Jetpack Compose). Shared `core` module plus the `app`. See its README. |
| `design-tokens/` | One source for colours, type, spacing and icons, generated into CSS, TypeScript and a Compose theme. |
| `docs/` | Architecture notes, decisions and the load-test results. |

## Rules

- Only the Vahikosha Server opens the database file. Never over a network share.
- Permissions are checked on the server for every call, not only hidden in the screens.
- Records are never physically deleted; the audit log is append-only and hash-chained.

## Build and test

Server, shared Rust code and the Windows client core:

```
cargo test
```

(`cargo test` skips the Tauri desktop crate; build that with `npm run tauri build` in `windows-app/`.)

Windows app screens:

```
cd windows-app
npm install
npm test
npm run tauri dev      # desktop app, needs a server running
```

Android: see `android-app/README.md`.

## Run the office server

```
cargo run -p vk-server -- run --dev --data-dir ./vkdata
```

`--dev` is for development only. It allows keys to be stored without Windows protection
on non-Windows machines.

## Restore a backup

Backups are made every day into `<data-dir>/backups/`, and on demand from Data management.
To restore onto a clean PC, stop the server and run:

```
vahikosha-server restore --from <backup-folder> --data-dir <data-dir>
```

It asks for the recovery code shown at setup (or reads `VK_RECOVERY_CODE`). It checks
every file and the database before replacing anything, and moves any existing data aside
instead of deleting it.
