# Vahikosha

Your books. Your data. Your control.

Vahikosha runs a business's day-to-day operations (parties, collections, orders, stock, dispatch,
service) alongside TallyPrime, which stays the accounting system of record.

## Layout

| Folder | What it is |
| --- | --- |
| `server/crates/vk-server` | Vahikosha server (`vahikosha-server`). Online at app.vahikosha.in: owns the encrypted SQLite database, the API, the web app, backups and the connector's side of Tally sync. Rust. |
| `server/crates/vk-connector` | The Tally connector (`vahikosha-connector`) for the PC where Tally runs. Reads Tally, sends the data to the server, and pushes an entry to Tally only when the Owner or an Accountant presses "Push to Tally". Runs as a Windows service and updates itself (signed releases only). |
| `server/crates/vk-tally` | Talks to TallyPrime and Tally.ERP 9 (XML over HTTP), plus the connector's wire format. |
| `server/crates/vk-store` | The encrypted database (SQLCipher), migrations and the hash-chained audit log. |
| `web-app/` | The web app (React + TypeScript), for any browser, laptop or phone. |
| `deploy/oracle/` | Setup kit for the Oracle Cloud server: install script, systemd units, Caddy, off-site backup copies. |
| `shared/vk-protect/` | Protects keys on disk with Windows DPAPI (the connector's link secret). |
| `android-app/` | Phase 1 Android app, paused while the web app covers phones. |
| `design-tokens/` | One source for colours, type, spacing and icons, generated into CSS, TypeScript and a Compose theme. |
| `docs/` | Architecture notes, decisions and the load-test results. |

## Rules

- Only the Vahikosha Server opens the database file. Never over a network share.
- Permissions are checked on the server for every call, not only hidden in the screens.
- Records are never physically deleted; the audit log is append-only and hash-chained.

## Build and test

Server, connector and shared Rust code:

```
cargo test
```

Web app:

```
cd web-app
npm install
npm test
npm run build
```

## Run it on this PC

```
cargo run -p vk-server --bin vahikosha-server -- make-key --out ./vk.key
VK_DB_KEY_FILE=./vk.key cargo run -p vk-server --bin vahikosha-server -- online --dev --data-dir ./vkdata --web web-app/dist
cd web-app && npm run dev          # http://localhost:1420, API calls go to 127.0.0.1:8480
cargo run -p vk-server --example fake_tally      # a stand-in Tally on port 9000
cargo run -p vk-connector -- run --dev --data ./vkconn   # the connector, page at http://127.0.0.1:8475
```

The server prints a one-time setup code in its log for the first-run setup screen.
`--dev` is for development only.

Putting it online: see `deploy/oracle/README.md`.

## Restore a backup

Backups are made every day into `<data-dir>/backups/`, and on demand from Data management.
To restore onto a clean server, stop the server and run:

```
vahikosha-server restore --from <backup-folder> --data-dir <data-dir> [--out <key file>]
```

On the online server the key lives in a systemd credential, so `--out` writes the restored key
to a file for you to seal (see `deploy/oracle/README.md`).

It asks for the recovery code shown at setup (or reads `VK_RECOVERY_CODE`). It checks
every file and the database before replacing anything, and moves any existing data aside
instead of deleting it.
