//! Writing Tally data into the local copy. All functions run inside one write transaction
//! supplied by the caller, so a sync step lands completely or not at all.
//!
//! When Tally renames a master, its vouchers keep their alter ID (Tally does not count that as
//! a voucher change), so the old name is replaced in the local voucher lines here.

use std::collections::HashSet;

use rusqlite::{OptionalExtension, Transaction, params};
use vk_tally::model::*;
use vk_tally::request::MasterKind;

pub type R<T> = rusqlite::Result<T>;

/// Rename references to a master everywhere the local copy stores it by name.
fn propagate_rename(
    tx: &Transaction<'_>,
    ws: &str,
    kind: MasterKind,
    old: &str,
    new: &str,
) -> R<()> {
    let stmts: &[&str] = match kind {
        MasterKind::Ledger => &[
            "UPDATE tally_voucher_ledger SET ledger = ?3 WHERE workspace_id = ?1 AND ledger = ?2",
            "UPDATE tally_voucher SET party = ?3 WHERE workspace_id = ?1 AND party = ?2",
            "UPDATE tally_bill SET ledger = ?3 WHERE workspace_id = ?1 AND ledger = ?2",
        ],
        MasterKind::Group => &[
            "UPDATE tally_ledger SET parent = ?3 WHERE workspace_id = ?1 AND parent = ?2",
            "UPDATE tally_group SET parent = ?3 WHERE workspace_id = ?1 AND parent = ?2",
        ],
        MasterKind::StockItem => {
            &["UPDATE tally_voucher_item SET item = ?3 WHERE workspace_id = ?1 AND item = ?2"]
        }
        MasterKind::StockGroup => &[
            "UPDATE tally_stock_item SET parent = ?3 WHERE workspace_id = ?1 AND parent = ?2",
            "UPDATE tally_master SET parent = ?3 WHERE workspace_id = ?1 AND kind = 'stock_group' AND parent = ?2",
        ],
        MasterKind::Godown => {
            &["UPDATE tally_voucher_item SET godown = ?3 WHERE workspace_id = ?1 AND godown = ?2"]
        }
        MasterKind::VoucherType => &[
            "UPDATE tally_voucher SET voucher_type = ?3 WHERE workspace_id = ?1 AND voucher_type = ?2",
            "UPDATE tally_master SET parent = ?3 WHERE workspace_id = ?1 AND kind = 'voucher_type' AND parent = ?2",
        ],
        MasterKind::Unit => {
            &["UPDATE tally_stock_item SET unit = ?3 WHERE workspace_id = ?1 AND unit = ?2"]
        }
    };
    for s in stmts {
        tx.execute(s, params![ws, old, new])?;
    }
    Ok(())
}

fn table(kind: MasterKind) -> &'static str {
    match kind {
        MasterKind::Group => "tally_group",
        MasterKind::Ledger => "tally_ledger",
        MasterKind::Unit => "tally_unit",
        MasterKind::StockItem => "tally_stock_item",
        MasterKind::StockGroup | MasterKind::Godown | MasterKind::VoucherType => "tally_master",
    }
}

fn master_kind_code(kind: MasterKind) -> &'static str {
    match kind {
        MasterKind::StockGroup => "stock_group",
        MasterKind::Godown => "godown",
        MasterKind::VoucherType => "voucher_type",
        _ => "",
    }
}

/// Check for a rename before writing a master; returns nothing, updates references.
fn before_upsert(tx: &Transaction<'_>, ws: &str, kind: MasterKind, h: &MasterHead) -> R<()> {
    let sql = format!(
        "SELECT name FROM {} WHERE workspace_id = ?1 AND guid = ?2",
        table(kind)
    );
    let old: Option<String> = tx
        .query_row(&sql, params![ws, h.guid], |r| r.get(0))
        .optional()?;
    if let Some(old) = old
        && old != h.name
    {
        propagate_rename(tx, ws, kind, &old, &h.name)?;
    }
    Ok(())
}

pub fn upsert_groups(tx: &Transaction<'_>, ws: &str, list: &[Group], now: i64) -> R<usize> {
    let mut st = tx.prepare_cached(
        "INSERT INTO tally_group (workspace_id, guid, name, parent, master_id, alter_id, reserved_name, is_revenue, is_deemed_positive, synced_at, deleted_in_tally)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0)
         ON CONFLICT (workspace_id, guid) DO UPDATE SET name = excluded.name, parent = excluded.parent,
           master_id = excluded.master_id, alter_id = excluded.alter_id, reserved_name = excluded.reserved_name,
           is_revenue = excluded.is_revenue, is_deemed_positive = excluded.is_deemed_positive,
           synced_at = excluded.synced_at, deleted_in_tally = 0",
    )?;
    for g in list {
        before_upsert(tx, ws, MasterKind::Group, &g.head)?;
        st.execute(params![
            ws,
            g.head.guid,
            g.head.name,
            g.head.parent,
            g.head.master_id,
            g.head.alter_id,
            g.reserved_name,
            g.is_revenue,
            g.is_deemed_positive,
            now
        ])?;
    }
    Ok(list.len())
}

pub fn upsert_ledgers(tx: &Transaction<'_>, ws: &str, list: &[Ledger], now: i64) -> R<usize> {
    let mut st = tx.prepare_cached(
        "INSERT INTO tally_ledger (workspace_id, guid, name, parent, master_id, alter_id, gstin, state, address, pincode,
            phone, mobile, email, opening_paise, closing_paise, is_billwise, credit_period, synced_at, deleted_in_tally, alias, aliases)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, 0, ?19, ?20)
         ON CONFLICT (workspace_id, guid) DO UPDATE SET name = excluded.name, parent = excluded.parent,
           master_id = excluded.master_id, alter_id = excluded.alter_id, gstin = excluded.gstin, state = excluded.state,
           address = excluded.address, pincode = excluded.pincode, phone = excluded.phone, mobile = excluded.mobile,
           email = excluded.email, opening_paise = excluded.opening_paise, closing_paise = excluded.closing_paise,
           is_billwise = excluded.is_billwise, credit_period = excluded.credit_period, synced_at = excluded.synced_at,
           deleted_in_tally = 0, alias = excluded.alias, aliases = excluded.aliases",
    )?;
    let mut del_bills = tx.prepare_cached(
        "DELETE FROM tally_bill WHERE workspace_id = ?1 AND source = 'opening' AND source_guid = ?2",
    )?;
    let mut ins_bill = tx.prepare_cached(
        "INSERT INTO tally_bill (workspace_id, source, source_guid, line_no, ledger, bill_name, bill_type, amount_paise, bill_date, credit_period)
         VALUES (?1, 'opening', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?;
    for l in list {
        before_upsert(tx, ws, MasterKind::Ledger, &l.head)?;
        st.execute(params![
            ws,
            l.head.guid,
            l.head.name,
            l.head.parent,
            l.head.master_id,
            l.head.alter_id,
            l.gstin,
            l.state,
            l.address,
            l.pincode,
            l.phone,
            l.mobile,
            l.email,
            l.opening,
            l.closing,
            l.is_billwise,
            l.credit_period,
            now,
            l.alias,
            serde_json::to_string(&l.aliases).unwrap_or_else(|_| "[]".into())
        ])?;
        del_bills.execute(params![ws, l.head.guid])?;
        for (i, b) in l.opening_bills.iter().enumerate() {
            ins_bill.execute(params![
                ws,
                l.head.guid,
                i as i64,
                l.head.name,
                b.name,
                b.kind,
                b.amount,
                b.date,
                b.credit_period
            ])?;
        }
    }
    Ok(list.len())
}

pub fn upsert_units(tx: &Transaction<'_>, ws: &str, list: &[Unit], now: i64) -> R<usize> {
    let mut st = tx.prepare_cached(
        "INSERT INTO tally_unit (workspace_id, guid, name, parent, master_id, alter_id, is_simple, decimal_places, synced_at, deleted_in_tally)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0)
         ON CONFLICT (workspace_id, guid) DO UPDATE SET name = excluded.name, parent = excluded.parent,
           master_id = excluded.master_id, alter_id = excluded.alter_id, is_simple = excluded.is_simple,
           decimal_places = excluded.decimal_places, synced_at = excluded.synced_at, deleted_in_tally = 0",
    )?;
    for u in list {
        before_upsert(tx, ws, MasterKind::Unit, &u.head)?;
        st.execute(params![
            ws,
            u.head.guid,
            u.head.name,
            u.head.parent,
            u.head.master_id,
            u.head.alter_id,
            u.is_simple,
            u.decimal_places,
            now
        ])?;
    }
    Ok(list.len())
}

pub fn upsert_stock_items(
    tx: &Transaction<'_>,
    ws: &str,
    list: &[StockItem],
    now: i64,
) -> R<usize> {
    let mut st = tx.prepare_cached(
        "INSERT INTO tally_stock_item (workspace_id, guid, name, parent, master_id, alter_id, unit, hsn, gst_rate_bp,
            opening_qty, opening_paise, closing_qty, closing_paise, synced_at, deleted_in_tally)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 0)
         ON CONFLICT (workspace_id, guid) DO UPDATE SET name = excluded.name, parent = excluded.parent,
           master_id = excluded.master_id, alter_id = excluded.alter_id, unit = excluded.unit, hsn = excluded.hsn,
           gst_rate_bp = excluded.gst_rate_bp, opening_qty = excluded.opening_qty, opening_paise = excluded.opening_paise,
           closing_qty = excluded.closing_qty, closing_paise = excluded.closing_paise, synced_at = excluded.synced_at,
           deleted_in_tally = 0",
    )?;
    for s in list {
        before_upsert(tx, ws, MasterKind::StockItem, &s.head)?;
        st.execute(params![
            ws,
            s.head.guid,
            s.head.name,
            s.head.parent,
            s.head.master_id,
            s.head.alter_id,
            s.unit,
            s.hsn,
            s.gst_rate_bp,
            s.opening_qty,
            s.opening_value,
            s.closing_qty,
            s.closing_value,
            now
        ])?;
        // Tally's own prices for this item, as read now.
        tx.execute("DELETE FROM tally_item_price WHERE workspace_id = ?1 AND item_guid = ?2", params![ws, s.head.guid])?;
        for p in &s.prices {
            tx.execute(
                "INSERT OR REPLACE INTO tally_item_price (workspace_id, item_guid, level, starts_on, from_qty, rate_paise, unit, discount_bp, synced_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    ws,
                    s.head.guid,
                    p.level.clone().unwrap_or_default(),
                    p.date.clone().unwrap_or_else(|| "1900-01-01".into()),
                    p.from_qty,
                    p.rate,
                    Some(p.unit.as_str()).filter(|u| !u.is_empty()),
                    p.discount_bp,
                    now
                ],
            )?;
        }
    }
    Ok(list.len())
}

/// Stock by godown and batch from one run. Rows for the same item, godown and batch in the same
/// run are added together; a row from an older run is replaced.
pub fn upsert_godown_stock(
    tx: &Transaction<'_>,
    ws: &str,
    run_id: &str,
    list: &[GodownStock],
    now: i64,
) -> R<usize> {
    let mut st = tx.prepare_cached(
        "INSERT INTO tally_godown_stock (workspace_id, item, godown, batch, closing_qty, closing_paise, expiry, made_on, run_id, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT (workspace_id, item, godown, batch) DO UPDATE SET
           closing_qty = CASE WHEN run_id = excluded.run_id THEN closing_qty + excluded.closing_qty ELSE excluded.closing_qty END,
           closing_paise = CASE WHEN run_id = excluded.run_id THEN closing_paise + excluded.closing_paise ELSE excluded.closing_paise END,
           expiry = excluded.expiry, made_on = excluded.made_on, run_id = excluded.run_id, synced_at = excluded.synced_at",
    )?;
    for g in list {
        st.execute(params![
            ws,
            g.item,
            g.godown,
            g.batch.clone().unwrap_or_default(),
            g.closing_qty,
            // Kept with the sign of the quantity (Tally writes stock value as a debit).
            crate::api::products::stock_value(g.closing_qty, g.closing_value),
            g.expiry,
            g.made_on,
            run_id,
            now
        ])?;
    }
    Ok(list.len())
}

/// A godown read finished: rows it did not send are figures from an older read, and go.
/// With an error, the older figures stay and the error is kept to show.
pub fn finish_godown_stock(
    tx: &Transaction<'_>,
    ws: &str,
    run_id: &str,
    error: Option<&str>,
    now: i64,
) -> R<usize> {
    match error {
        None => {
            let n = tx.execute(
                "DELETE FROM tally_godown_stock WHERE workspace_id = ?1 AND run_id <> ?2",
                params![ws, run_id],
            )?;
            tx.execute(
                "UPDATE tally_link SET godown_read_at = ?2, godown_error = NULL, godown_error_at = NULL WHERE workspace_id = ?1",
                params![ws, now],
            )?;
            Ok(n)
        }
        Some(e) => {
            let e: String = e.chars().take(500).collect();
            tx.execute(
                "UPDATE tally_link SET godown_error = ?2, godown_error_at = ?3 WHERE workspace_id = ?1",
                params![ws, e, now],
            )?;
            Ok(0)
        }
    }
}

pub fn upsert_plain(
    tx: &Transaction<'_>,
    ws: &str,
    kind: MasterKind,
    list: &[MasterHead],
    now: i64,
) -> R<usize> {
    let code = master_kind_code(kind);
    let mut st = tx.prepare_cached(
        "INSERT INTO tally_master (workspace_id, kind, guid, name, parent, master_id, alter_id, synced_at, deleted_in_tally)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0)
         ON CONFLICT (workspace_id, guid) DO UPDATE SET name = excluded.name, parent = excluded.parent,
           master_id = excluded.master_id, alter_id = excluded.alter_id, synced_at = excluded.synced_at, deleted_in_tally = 0",
    )?;
    for h in list {
        before_upsert(tx, ws, kind, h)?;
        st.execute(params![
            ws,
            code,
            h.guid,
            h.name,
            h.parent,
            h.master_id,
            h.alter_id,
            now
        ])?;
    }
    Ok(list.len())
}

/// Replace vouchers (and all their lines) with what Tally sent.
pub fn upsert_vouchers(tx: &Transaction<'_>, ws: &str, list: &[Voucher], now: i64) -> R<usize> {
    let mut st = tx.prepare_cached(
        "INSERT INTO tally_voucher (workspace_id, guid, master_id, alter_id, vdate, voucher_type, number, party, narration,
            reference, is_cancelled, is_optional, amount_paise, synced_at, deleted_in_tally)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 0)
         ON CONFLICT (workspace_id, guid) DO UPDATE SET master_id = excluded.master_id, alter_id = excluded.alter_id,
           vdate = excluded.vdate, voucher_type = excluded.voucher_type, number = excluded.number, party = excluded.party,
           narration = excluded.narration, reference = excluded.reference, is_cancelled = excluded.is_cancelled,
           is_optional = excluded.is_optional, amount_paise = excluded.amount_paise, synced_at = excluded.synced_at,
           deleted_in_tally = 0",
    )?;
    let mut del_l = tx.prepare_cached(
        "DELETE FROM tally_voucher_ledger WHERE workspace_id = ?1 AND voucher_guid = ?2",
    )?;
    let mut del_i = tx.prepare_cached(
        "DELETE FROM tally_voucher_item WHERE workspace_id = ?1 AND voucher_guid = ?2",
    )?;
    let mut del_b = tx.prepare_cached(
        "DELETE FROM tally_bill WHERE workspace_id = ?1 AND source = 'voucher' AND source_guid = ?2",
    )?;
    let mut ins_l = tx.prepare_cached(
        "INSERT INTO tally_voucher_ledger (workspace_id, voucher_guid, line_no, ledger, amount_paise) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    let mut ins_i = tx.prepare_cached(
        "INSERT INTO tally_voucher_item (workspace_id, voucher_guid, line_no, item, qty, unit, rate_paise, amount_paise, discount_bp, godown)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
    )?;
    let mut ins_b = tx.prepare_cached(
        "INSERT INTO tally_bill (workspace_id, source, source_guid, line_no, ledger, bill_name, bill_type, amount_paise, bill_date, credit_period)
         VALUES (?1, 'voucher', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?;
    for v in list {
        let debit: i64 = v
            .ledger_lines
            .iter()
            .filter(|l| l.amount < 0)
            .map(|l| -l.amount)
            .sum();
        let credit: i64 = v
            .ledger_lines
            .iter()
            .filter(|l| l.amount > 0)
            .map(|l| l.amount)
            .sum();
        st.execute(params![
            ws,
            v.guid,
            v.master_id,
            v.alter_id,
            v.date,
            v.voucher_type,
            v.number,
            v.party,
            v.narration,
            v.reference,
            v.is_cancelled,
            v.is_optional,
            debit.max(credit),
            now
        ])?;
        del_l.execute(params![ws, v.guid])?;
        del_i.execute(params![ws, v.guid])?;
        del_b.execute(params![ws, v.guid])?;
        let mut bill_no = 0i64;
        for (i, l) in v.ledger_lines.iter().enumerate() {
            ins_l.execute(params![ws, v.guid, i as i64, l.ledger, l.amount])?;
            for b in &l.bills {
                ins_b.execute(params![
                    ws,
                    v.guid,
                    bill_no,
                    l.ledger,
                    b.name,
                    b.kind,
                    b.amount,
                    v.date,
                    b.credit_period
                ])?;
                bill_no += 1;
            }
        }
        for (i, it) in v.item_lines.iter().enumerate() {
            ins_i.execute(params![
                ws,
                v.guid,
                i as i64,
                it.item,
                it.qty,
                it.unit,
                it.rate,
                it.amount,
                it.discount_bp,
                it.godown
            ])?;
        }
    }
    Ok(list.len())
}

/// Mark masters of a kind that Tally no longer has. Returns how many were newly marked.
pub fn mark_missing_masters(
    tx: &Transaction<'_>,
    ws: &str,
    kind: MasterKind,
    present: &HashSet<String>,
) -> R<usize> {
    let (sql_sel, sql_upd) = if table(kind) == "tally_master" {
        (
            format!(
                "SELECT guid FROM tally_master WHERE workspace_id = ?1 AND kind = '{}' AND deleted_in_tally = 0",
                master_kind_code(kind)
            ),
            "UPDATE tally_master SET deleted_in_tally = 1 WHERE workspace_id = ?1 AND guid = ?2"
                .to_string(),
        )
    } else {
        (
            format!(
                "SELECT guid FROM {} WHERE workspace_id = ?1 AND deleted_in_tally = 0",
                table(kind)
            ),
            format!(
                "UPDATE {} SET deleted_in_tally = 1 WHERE workspace_id = ?1 AND guid = ?2",
                table(kind)
            ),
        )
    };
    let known: Vec<String> = tx
        .prepare(&sql_sel)?
        .query_map([ws], |r| r.get(0))?
        .collect::<R<_>>()?;
    let mut n = 0;
    for g in known.iter().filter(|g| !present.contains(*g)) {
        n += tx.execute(&sql_upd, params![ws, g])?;
    }
    Ok(n)
}

/// Mark vouchers dated within `from..=to` that Tally no longer has.
pub fn mark_missing_vouchers(
    tx: &Transaction<'_>,
    ws: &str,
    from: &str,
    to: &str,
    present: &HashSet<String>,
) -> R<usize> {
    let known: Vec<String> = tx
        .prepare("SELECT guid FROM tally_voucher WHERE workspace_id = ?1 AND deleted_in_tally = 0 AND vdate BETWEEN ?2 AND ?3")?
        .query_map(params![ws, from, to], |r| r.get(0))?
        .collect::<R<_>>()?;
    let mut n = 0;
    for g in known.iter().filter(|g| !present.contains(*g)) {
        n += tx.execute(
            "UPDATE tally_voucher SET deleted_in_tally = 1 WHERE workspace_id = ?1 AND guid = ?2",
            params![ws, g],
        )?;
    }
    Ok(n)
}

/// Remove the whole local copy of a business's Tally data (used when the linked company changes).
pub fn clear(tx: &Transaction<'_>, ws: &str) -> R<()> {
    for t in [
        "tally_voucher_ledger",
        "tally_voucher_item",
        "tally_bill",
        "tally_voucher",
        "tally_ledger",
        "tally_group",
        "tally_unit",
        "tally_master",
        "tally_stock_item",
        "tally_godown_stock",
        "tally_item_price",
    ] {
        tx.execute(&format!("DELETE FROM {t} WHERE workspace_id = ?1"), [ws])?;
    }
    Ok(())
}
