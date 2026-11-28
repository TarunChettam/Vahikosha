//! SQLite load test for the office database (Phase 1 exit check).
//!
//! Builds an encrypted WAL database with the real migrations plus bench tables shaped like the
//! coming party and voucher tables, loads 50,000 parties and 1,000,000 voucher lines, then runs
//! 10 simulated users reading at the same time as a writer saves new vouchers, and reports
//! latencies. Run with:  cargo run -p vk-store --release --example load_test
//! Optional: LOAD_PARTIES, LOAD_LINES, LOAD_SECONDS environment variables.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rand::{Rng, SeedableRng};
use rusqlite::params;
use vk_store::{DbKey, Store, StoreOptions};

fn env(name: &str, default: i64) -> i64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

const BENCH_SCHEMA: &str = "
CREATE TABLE bench_party (
  id INTEGER PRIMARY KEY, name TEXT NOT NULL COLLATE NOCASE, gstin TEXT, city TEXT, branch INTEGER NOT NULL,
  owner_user INTEGER NOT NULL, version INTEGER NOT NULL DEFAULT 1);
CREATE INDEX bench_party_name ON bench_party(name);
CREATE INDEX bench_party_owner ON bench_party(owner_user);
CREATE TABLE bench_voucher (
  id INTEGER PRIMARY KEY, party_id INTEGER NOT NULL REFERENCES bench_party(id), vtype TEXT NOT NULL,
  number TEXT NOT NULL, date INTEGER NOT NULL, amount_paise INTEGER NOT NULL);
CREATE INDEX bench_voucher_party_date ON bench_voucher(party_id, date);
CREATE INDEX bench_voucher_date ON bench_voucher(date);
CREATE TABLE bench_line (
  id INTEGER PRIMARY KEY, voucher_id INTEGER NOT NULL REFERENCES bench_voucher(id), item TEXT NOT NULL,
  qty REAL NOT NULL, rate_paise INTEGER NOT NULL, amount_paise INTEGER NOT NULL);
CREATE INDEX bench_line_voucher ON bench_line(voucher_id);
CREATE INDEX bench_line_item ON bench_line(item, voucher_id);
";

fn pct(v: &mut [u64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_unstable();
    let i = ((v.len() as f64 - 1.0) * p).round() as usize;
    v[i] as f64 / 1000.0
}

fn main() {
    let parties = env("LOAD_PARTIES", 50_000);
    let lines = env("LOAD_LINES", 1_000_000);
    let secs = env("LOAD_SECONDS", 20);
    let users = 10usize;
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("load.vkdb");
    let key = DbKey::from_bytes([42; 32]);
    let store = Arc::new(
        Store::open(
            &path,
            &key,
            StoreOptions {
                readers: users,
                ..Default::default()
            },
        )
        .expect("open"),
    );
    store
        .write(|tx| {
            tx.execute_batch(BENCH_SCHEMA)
                .map_err(vk_store::Error::from)
        })
        .unwrap();

    // ---- bulk load ----
    let t = Instant::now();
    let mut rng = rand::rngs::StdRng::seed_from_u64(7);
    let cities = [
        "Bengaluru",
        "Mysuru",
        "Hubballi",
        "Mangaluru",
        "Belagavi",
        "Pune",
        "Chennai",
        "Hyderabad",
    ];
    store
        .write(|tx| {
            let mut st = tx.prepare("INSERT INTO bench_party (id, name, gstin, city, branch, owner_user) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?;
            for i in 1..=parties {
                st.execute(params![i, format!("Party {:05} {}", i, cities[(i % 8) as usize]), format!("29AAAAA{:04}A1Z{}", i % 10000, i % 10), cities[(i % 8) as usize], i % 3, i % users as i64])?;
            }
            Ok::<_, vk_store::Error>(())
        })
        .unwrap();
    let per_voucher = 4i64;
    let vouchers = lines / per_voucher;
    let day0 = 1_700_000_000_000i64;
    let batch = 20_000i64;
    let mut v = 1i64;
    while v <= vouchers {
        let end = (v + batch - 1).min(vouchers);
        store
            .write(|tx| {
                let mut sv = tx.prepare("INSERT INTO bench_voucher (id, party_id, vtype, number, date, amount_paise) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?;
                let mut sl = tx.prepare("INSERT INTO bench_line (voucher_id, item, qty, rate_paise, amount_paise) VALUES (?1, ?2, ?3, ?4, ?5)")?;
                for id in v..=end {
                    let party = rng.gen_range(1..=parties);
                    let mut total = 0i64;
                    let mut ls = Vec::with_capacity(per_voucher as usize);
                    for l in 0..per_voucher {
                        let qty = rng.gen_range(1..50) as f64;
                        let rate = rng.gen_range(1_000..500_000i64);
                        total += (qty as i64) * rate;
                        ls.push((format!("ITEM-{:04}", (id * 7 + l) % 3000), qty, rate));
                    }
                    sv.execute(params![id, party, if id % 5 == 0 { "Receipt" } else { "Sales" }, format!("S/{id}"), day0 + (id % 730) * 86_400_000, total])?;
                    for (item, qty, rate) in ls {
                        sl.execute(params![id, item, qty, rate, (qty as i64) * rate])?;
                    }
                }
                Ok::<_, vk_store::Error>(())
            })
            .unwrap();
        v = end + 1;
    }
    let load_secs = t.elapsed().as_secs_f64();
    store
        .write(|tx| tx.execute_batch("ANALYZE;").map_err(vk_store::Error::from))
        .unwrap();
    let size_mb = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) as f64 / 1e6;
    println!(
        "Loaded {parties} parties, {vouchers} vouchers, {lines} lines in {load_secs:.1}s ({size_mb:.0} MB encrypted)"
    );

    // ---- mixed workload: 10 readers + 1 writer ----
    let stop = Arc::new(AtomicBool::new(false));
    let writes = Arc::new(AtomicU64::new(0));
    let next_id = Arc::new(AtomicU64::new(vouchers as u64 + 1));
    let mut handles = Vec::new();
    for u in 0..users {
        let (store, stop) = (store.clone(), stop.clone());
        handles.push(std::thread::spawn(move || {
            let mut rng = rand::rngs::StdRng::seed_from_u64(100 + u as u64);
            let (mut search, mut ledger, mut outstanding, mut item) = (vec![], vec![], vec![], vec![]);
            while !stop.load(Ordering::Relaxed) {
                let party = rng.gen_range(1..=parties);
                let t = Instant::now();
                store.read(|c| {
                    let mut s = c.prepare_cached("SELECT id, name, city FROM bench_party WHERE name >= ?1 AND name < ?2 ORDER BY name LIMIT 20")?;
                    let prefix = format!("Party {:03}", party / 100);
                    let n = s.query_map(params![prefix, format!("{prefix}\u{10FFFF}")], |r| r.get::<_, i64>(0))?.count();
                    Ok::<_, rusqlite::Error>(n)
                }).unwrap();
                search.push(t.elapsed().as_micros() as u64);
                let t = Instant::now();
                store.read(|c| {
                    let mut s = c.prepare_cached("SELECT id, vtype, number, date, amount_paise FROM bench_voucher WHERE party_id = ?1 ORDER BY date DESC LIMIT 50")?;
                    Ok::<_, rusqlite::Error>(s.query_map([party], |r| r.get::<_, i64>(0))?.count())
                }).unwrap();
                ledger.push(t.elapsed().as_micros() as u64);
                let t = Instant::now();
                store.read(|c| c.query_row(
                    "SELECT COALESCE(SUM(CASE vtype WHEN 'Sales' THEN amount_paise ELSE -amount_paise END), 0) FROM bench_voucher WHERE party_id = ?1",
                    [party], |r| r.get::<_, i64>(0))).unwrap();
                outstanding.push(t.elapsed().as_micros() as u64);
                let t = Instant::now();
                store.read(|c| {
                    // Previous billed price of an item to this party (Phase 4 feature).
                    c.query_row(
                        "SELECT l.rate_paise FROM bench_line l JOIN bench_voucher v ON v.id = l.voucher_id
                         WHERE l.item = ?1 AND v.party_id = ?2 ORDER BY v.date DESC LIMIT 1",
                        params![format!("ITEM-{:04}", rng.gen_range(0..3000)), party], |r| r.get::<_, i64>(0)).ok();
                    Ok::<_, rusqlite::Error>(())
                }).unwrap();
                item.push(t.elapsed().as_micros() as u64);
            }
            (search, ledger, outstanding, item)
        }));
    }
    let writer = {
        let (store, stop, writes, next_id) =
            (store.clone(), stop.clone(), writes.clone(), next_id.clone());
        std::thread::spawn(move || {
            let mut rng = rand::rngs::StdRng::seed_from_u64(999);
            let mut lat = vec![];
            while !stop.load(Ordering::Relaxed) {
                let id = next_id.fetch_add(1, Ordering::Relaxed) as i64;
                let party = rng.gen_range(1..=parties);
                let t = Instant::now();
                store.write(|tx| {
                    tx.execute("INSERT INTO bench_voucher (id, party_id, vtype, number, date, amount_paise) VALUES (?1, ?2, 'Sales', ?3, ?4, 100000)", params![id, party, format!("S/{id}"), day0])?;
                    for l in 0..per_voucher {
                        tx.execute("INSERT INTO bench_line (voucher_id, item, qty, rate_paise, amount_paise) VALUES (?1, ?2, 1, 25000, 25000)", params![id, format!("ITEM-{l:04}")])?;
                    }
                    vk_store::audit::append(tx, &vk_store::audit::AuditEntry { action: "bench.voucher", entity_type: "voucher", detail: serde_json::json!({}), ..Default::default() })?;
                    Ok::<_, vk_store::Error>(())
                }).unwrap();
                lat.push(t.elapsed().as_micros() as u64);
                writes.fetch_add(1, Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(5));
            }
            lat
        })
    };
    std::thread::sleep(Duration::from_secs(secs as u64));
    stop.store(true, Ordering::Relaxed);
    let (mut s, mut l, mut o, mut i) = (vec![], vec![], vec![], vec![]);
    for h in handles {
        let (a, b, c, d) = h.join().unwrap();
        s.extend(a);
        l.extend(b);
        o.extend(c);
        i.extend(d);
    }
    let mut w = writer.join().unwrap();
    let reads = s.len() + l.len() + o.len() + i.len();
    println!(
        "\n{users} users reading + 1 writer for {secs}s: {reads} reads ({:.0}/s), {} voucher saves ({:.0}/s)",
        reads as f64 / secs as f64,
        w.len(),
        w.len() as f64 / secs as f64
    );
    println!(
        "{:<34} {:>9} {:>9} {:>9}",
        "operation (ms)", "p50", "p95", "p99"
    );
    for (name, v) in [
        ("party search (prefix, 20 rows)", &mut s),
        ("party ledger (last 50 vouchers)", &mut l),
        ("party outstanding (sum)", &mut o),
        ("previous billed price", &mut i),
        ("save voucher + 4 lines + audit", &mut w),
    ] {
        println!(
            "{:<34} {:>9.2} {:>9.2} {:>9.2}",
            name,
            pct(v, 0.50),
            pct(v, 0.95),
            pct(v, 0.99)
        );
    }
    let t = Instant::now();
    store.integrity_check().unwrap();
    println!(
        "\nIntegrity check on the full database: ok in {:.1}s",
        t.elapsed().as_secs_f64()
    );
    let t = Instant::now();
    let dest = dir.path().join("backup.vkdb");
    store.backup_to(&dest, &key).unwrap();
    let rep = vk_store::verify_file(&dest, &key).unwrap();
    println!(
        "Backup copy + full check: ok in {:.1}s ({} audit entries verified)",
        t.elapsed().as_secs_f64(),
        rep.audit_entries
    );
}
