//! What Vahikosha reads from Tally. Money in paise (Tally signs: negative = debit),
//! quantities in thousandths, dates as "YYYY-MM-DD".

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Company {
    pub name: String,
    pub guid: String,
    /// First day of the financial year the company was created with.
    pub starting_from: Option<String>,
    /// First day with entries.
    pub books_from: Option<String>,
    /// Highest alter ID of any master. Rises on every master change.
    pub alter_master_id: i64,
    /// Highest alter ID of any voucher. Rises on every voucher change.
    pub alter_voucher_id: i64,
    pub last_voucher_date: Option<String>,
}

/// Fields every master has.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MasterHead {
    pub guid: String,
    pub name: String,
    pub parent: Option<String>,
    pub master_id: i64,
    pub alter_id: i64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Group {
    pub head: MasterHead,
    /// Tally's own reserved name for the 28 built-in groups ("Sundry Debtors"...).
    pub reserved_name: Option<String>,
    pub is_revenue: bool,
    pub is_deemed_positive: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BillRef {
    pub name: String,
    /// "New Ref", "Agst Ref", "Advance" or "On Account".
    pub kind: String,
    pub amount: i64,
    pub credit_period: Option<String>,
    /// Bill date, for opening bills in the ledger master.
    pub date: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Ledger {
    pub head: MasterHead,
    pub gstin: Option<String>,
    pub state: Option<String>,
    pub address: Option<String>,
    pub pincode: Option<String>,
    pub phone: Option<String>,
    pub mobile: Option<String>,
    pub email: Option<String>,
    pub opening: i64,
    pub closing: i64,
    pub is_billwise: bool,
    pub credit_period: Option<String>,
    pub opening_bills: Vec<BillRef>,
    /// The ledger's alias (its second name in Tally), where it has one. Vahikosha writes the
    /// party code here, on a press of Push to Tally only.
    #[serde(default)]
    pub alias: Option<String>,
    /// Every alias the ledger has in Tally, first one first. An alias change keeps the others.
    #[serde(default)]
    pub aliases: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Unit {
    pub head: MasterHead,
    pub is_simple: bool,
    pub decimal_places: i64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct StockItem {
    pub head: MasterHead,
    pub unit: Option<String>,
    pub hsn: Option<String>,
    /// Integrated GST rate in basis points (18% = 1800).
    pub gst_rate_bp: Option<i32>,
    pub opening_qty: i64,
    pub opening_value: i64,
    pub closing_qty: i64,
    pub closing_value: i64,
    /// Tally's own selling prices: the standard selling price and each price level. Read so the
    /// business can bring them into Vahikosha's price lists once; never written back.
    #[serde(default)]
    pub prices: Vec<ItemPrice>,
}

/// One dated price of a stock item in Tally.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ItemPrice {
    /// The price level ("Wholesale"), or None for the standard selling price.
    pub level: Option<String>,
    /// The date the price applies from (YYYY-MM-DD), when Tally gives one.
    pub date: Option<String>,
    /// Paise per unit, before any discount. Tally's price lists are before GST.
    pub rate: i64,
    pub unit: String,
    /// Quantity slab start in thousandths of the unit (0 = from the first piece).
    pub from_qty: i64,
    /// Discount on this slab in basis points, when Tally has one.
    pub discount_bp: Option<i32>,
}

/// Stock of one item (and batch, when the company keeps batches) in one godown, as Tally works
/// it out. Read per godown from Tally's own batch figures, never recomputed from vouchers.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct GodownStock {
    pub item: String,
    pub godown: String,
    /// The batch name, or None for Tally's "Primary Batch" (batches not kept for this item).
    pub batch: Option<String>,
    /// Thousandths of the item's unit.
    pub closing_qty: i64,
    /// Paise.
    pub closing_value: i64,
    /// ISO date the batch expires, when Tally has one.
    pub expiry: Option<String>,
    /// ISO date the batch was made, when Tally has one.
    pub made_on: Option<String>,
}

/// Groups of stock items, godowns and voucher types are plain named masters with a parent.
pub type StockGroup = MasterHead;
pub type Godown = MasterHead;
pub type VoucherType = MasterHead;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct LedgerLine {
    pub ledger: String,
    pub amount: i64,
    pub bills: Vec<BillRef>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ItemLine {
    pub item: String,
    pub qty: i64,
    pub unit: String,
    pub rate: Option<i64>,
    pub amount: i64,
    pub discount_bp: Option<i32>,
    pub godown: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Voucher {
    pub guid: String,
    pub master_id: i64,
    pub alter_id: i64,
    pub date: String,
    pub voucher_type: String,
    pub number: Option<String>,
    pub party: Option<String>,
    pub narration: Option<String>,
    pub reference: Option<String>,
    pub is_cancelled: bool,
    pub is_optional: bool,
    pub ledger_lines: Vec<LedgerLine>,
    pub item_lines: Vec<ItemLine>,
}

/// Only the identity of a voucher: used by the nightly check to find deleted vouchers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoucherId {
    pub guid: String,
    pub alter_id: i64,
}
