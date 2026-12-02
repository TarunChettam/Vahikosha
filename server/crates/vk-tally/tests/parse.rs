//! Replies shaped like TallyPrime 7 and Tally.ERP 9 both parse into the same values.

use vk_tally::{parse, xml};

fn load(name: &str) -> xml::Node {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    xml::parse(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn tallyprime_ledger_takes_the_latest_gstin_and_address() {
    let l = parse::ledgers(&load("prime_ledgers.xml"));
    assert_eq!(l.len(), 2);
    let g = &l[0];
    assert_eq!(g.head.name, "Sri Ganesh Agencies");
    assert_eq!(g.head.parent.as_deref(), Some("Sundry Debtors"));
    assert_eq!((g.head.master_id, g.head.alter_id), (42, 1207));
    assert_eq!(g.gstin.as_deref(), Some("29ABCDE1234F1Z5"));
    assert_eq!(g.state.as_deref(), Some("Karnataka"));
    assert_eq!(g.address.as_deref(), Some("No 12, 4th Cross, Gandhinagar"));
    assert_eq!(g.pincode.as_deref(), Some("560009"));
    assert_eq!(g.opening, -2_500_000);
    assert_eq!(g.closing, -11_845_050);
    assert!(g.is_billwise);
    assert_eq!(g.opening_bills.len(), 1);
    assert_eq!(g.opening_bills[0].name, "INV/23-24/0981");
    assert_eq!(g.opening_bills[0].date.as_deref(), Some("2024-03-15"));
    assert_eq!(g.opening_bills[0].amount, -2_500_000);
    let cash = &l[1];
    assert_eq!(cash.opening, 0);
    assert!(!cash.is_billwise && cash.gstin.is_none());
}

#[test]
fn erp9_ledger_reads_the_older_fields() {
    let l = parse::ledgers(&load("erp9_ledgers.xml"));
    let x = &l[0];
    assert_eq!(x.head.name, "M/s. Lakshmi & Sons");
    assert_eq!(x.gstin.as_deref(), Some("29LMNOP6789Q1Z2"));
    assert_eq!(x.state.as_deref(), Some("Karnataka"));
    assert_eq!(x.address.as_deref(), Some("Main Road, Tumakuru"));
    assert_eq!(x.closing, -5_600_000);
}

#[test]
fn stock_items_get_hsn_and_the_integrated_gst_rate() {
    let s = parse::stock_items(&load("prime_stock_items.xml"));
    assert_eq!(s[0].hsn.as_deref(), Some("84145110"));
    assert_eq!(s[0].gst_rate_bp, Some(1800));
    assert_eq!(s[0].unit.as_deref(), Some("Nos"));
    assert_eq!((s[0].opening_qty, s[0].closing_qty), (40_000, 12_000));
    assert_eq!(s[0].closing_value, -2_040_000);
    // ERP 9 style: HSN inside GST details, and only CGST + SGST given.
    assert_eq!(s[1].hsn.as_deref(), Some("8539"));
    assert_eq!(s[1].gst_rate_bp, Some(1200));
    assert_eq!(s[1].closing_qty, 250_500);
    assert!(s[1].prices.is_empty());
}

#[test]
fn stock_item_prices_standard_and_price_levels() {
    let s = parse::stock_items(&load("prime_stock_items.xml"));
    let p = &s[0].prices;
    assert_eq!(p.len(), 4);
    assert_eq!((p[0].level.as_deref(), p[0].date.as_deref(), p[0].rate, p[0].unit.as_str()), (None, Some("2025-04-01"), 260_000, "Nos"));
    assert_eq!((p[1].date.as_deref(), p[1].rate), (Some("2026-04-01"), 285_000));
    assert_eq!((p[2].level.as_deref(), p[2].rate, p[2].from_qty, p[2].discount_bp), (Some("Dealer"), 245_000, 0, None));
    assert_eq!((p[3].rate, p[3].from_qty, p[3].discount_bp), (240_000, 10_000, Some(200)));
}

#[test]
fn invoice_voucher_from_tallyprime() {
    let v = parse::vouchers(&load("prime_vouchers.xml"));
    let s = &v[0];
    assert_eq!(s.guid, "vv-0001");
    assert_eq!(s.date, "2024-11-05");
    assert_eq!(s.voucher_type, "Sales");
    assert_eq!(s.number.as_deref(), Some("SI/24-25/0456"));
    assert_eq!(s.party.as_deref(), Some("Sri Ganesh Agencies"));
    assert_eq!(s.ledger_lines.len(), 4);
    assert_eq!(
        s.ledger_lines.iter().map(|l| l.amount).sum::<i64>(),
        0,
        "a voucher balances"
    );
    assert_eq!(s.ledger_lines[0].bills[0].kind, "New Ref");
    let i = &s.item_lines[0];
    assert_eq!(
        (i.qty, i.unit.as_str(), i.rate, i.amount),
        (16_000, "Nos", Some(187_500), 3_000_000)
    );
    assert_eq!(i.discount_bp, Some(400));
    assert_eq!(i.godown.as_deref(), Some("Main Location"));
}

#[test]
fn erp9_invoice_view_collects_sales_ledger_from_item_allocations() {
    let v = parse::vouchers(&load("erp9_vouchers.xml"));
    assert_eq!(v.len(), 2);
    let s = &v[0];
    let names: Vec<&str> = s.ledger_lines.iter().map(|l| l.ledger.as_str()).collect();
    assert_eq!(
        names,
        ["M/s. Lakshmi & Sons", "Output IGST", "Sales Interstate"]
    );
    assert_eq!(s.ledger_lines.iter().map(|l| l.amount).sum::<i64>(), 0);
    assert_eq!(s.item_lines[0].qty, 100_000);
    let r = &v[1];
    assert_eq!(r.voucher_type, "Receipt");
    assert_eq!(r.party, None);
    assert_eq!(r.ledger_lines[0].bills[0].kind, "Agst Ref");
}

#[test]
fn line_errors_are_reported() {
    let root = load("company_not_loaded.xml");
    assert!(
        parse::reply_error(&root)
            .unwrap()
            .contains("SVCurrentCompany")
    );
}
