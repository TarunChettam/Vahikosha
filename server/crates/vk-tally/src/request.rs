//! Export requests. Every request asks Tally for a collection with an explicit list of
//! fields, never everything (`*`), so replies stay small and quick on large companies.
//!
//! These are plain "Export Collection" requests that both TallyPrime and Tally.ERP 9 answer.
//! Fields that only exist in one product are asked for only from that product.

use crate::client::Product;
use crate::value::tally_date;
use crate::xml::escape;

/// Kinds of master Vahikosha reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MasterKind {
    Group,
    Ledger,
    StockGroup,
    StockItem,
    Unit,
    Godown,
    VoucherType,
}

impl MasterKind {
    pub const ALL: [MasterKind; 7] = [
        MasterKind::Group,
        MasterKind::Ledger,
        MasterKind::Unit,
        MasterKind::StockGroup,
        MasterKind::StockItem,
        MasterKind::Godown,
        MasterKind::VoucherType,
    ];

    /// Tally's object type, also the tag each record arrives in (upper-cased).
    pub fn tally_type(self) -> &'static str {
        match self {
            MasterKind::Group => "Group",
            MasterKind::Ledger => "Ledger",
            MasterKind::StockGroup => "StockGroup",
            MasterKind::StockItem => "StockItem",
            MasterKind::Unit => "Unit",
            MasterKind::Godown => "Godown",
            MasterKind::VoucherType => "VoucherType",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            MasterKind::Group => "groups",
            MasterKind::Ledger => "ledgers",
            MasterKind::StockGroup => "stock_groups",
            MasterKind::StockItem => "stock_items",
            MasterKind::Unit => "units",
            MasterKind::Godown => "godowns",
            MasterKind::VoucherType => "voucher_types",
        }
    }

    fn fetch(self, product: Product) -> Vec<&'static str> {
        let mut f = vec!["NAME", "GUID", "MASTERID", "ALTERID", "PARENT"];
        match self {
            MasterKind::Group => {
                f.extend(["RESERVEDNAME", "ISREVENUE", "ISDEEMEDPOSITIVE"]);
            }
            MasterKind::Ledger => {
                f.extend([
                    "OPENINGBALANCE",
                    "CLOSINGBALANCE",
                    "ISBILLWISEON",
                    "BILLCREDITPERIOD",
                    "LEDGERPHONE",
                    "LEDGERMOBILE",
                    "EMAIL",
                    "BILLALLOCATIONS",
                    "LANGUAGENAME",
                ]);
                match product {
                    Product::TallyPrime => {
                        f.extend(["LEDGSTREGDETAILS", "LEDMAILINGDETAILS", "PARTYGSTIN"])
                    }
                    Product::TallyErp9 | Product::Unknown => {
                        f.extend(["PARTYGSTIN", "LEDSTATENAME", "ADDRESS", "PINCODE"])
                    }
                }
            }
            MasterKind::StockItem => {
                f.extend([
                    "BASEUNITS",
                    "OPENINGBALANCE",
                    "OPENINGVALUE",
                    "CLOSINGBALANCE",
                    "CLOSINGVALUE",
                    "GSTDETAILS",
                    "STANDARDPRICELIST",
                    "FULLPRICELIST",
                ]);
                if product == Product::TallyPrime {
                    f.push("HSNDETAILS");
                }
            }
            MasterKind::Unit => f.extend(["ISSIMPLEUNIT", "DECIMALPLACES"]),
            MasterKind::StockGroup | MasterKind::Godown | MasterKind::VoucherType => {}
        }
        f
    }
}

/// The list of companies open in Tally right now.
pub fn companies() -> String {
    envelope(
        "VkCompanies",
        "Company",
        &[
            "NAME",
            "GUID",
            "STARTINGFROM",
            "BOOKSFROM",
            "ALTMSTID",
            "ALTVCHID",
            "LASTVOUCHERDATE",
        ],
        None,
        None,
        None,
    )
}

/// Masters of one kind, optionally only those changed after `after_alter_id`.
pub fn masters(
    kind: MasterKind,
    product: Product,
    company: &str,
    after_alter_id: Option<i64>,
) -> String {
    envelope(
        &format!("Vk{}", kind.tally_type()),
        kind.tally_type(),
        &kind.fetch(product),
        Some(company),
        None,
        after_alter_id.map(|a| format!("$ALTERID &gt; {a}")),
    )
}

pub const VOUCHER_FETCH: &[&str] = &[
    "GUID",
    "MASTERID",
    "ALTERID",
    "DATE",
    "VOUCHERTYPENAME",
    "VOUCHERNUMBER",
    "PARTYLEDGERNAME",
    "NARRATION",
    "REFERENCE",
    "ISCANCELLED",
    "ISOPTIONAL",
    "ALLLEDGERENTRIES",
    "LEDGERENTRIES",
    "ALLINVENTORYENTRIES",
    "INVENTORYENTRIES",
];

/// Vouchers dated `from..=to` (ISO dates), optionally only those changed after an alter ID.
pub fn vouchers(company: &str, from: &str, to: &str, after_alter_id: Option<i64>) -> String {
    envelope(
        "VkVouchers",
        "Voucher",
        VOUCHER_FETCH,
        Some(company),
        Some((from, to)),
        after_alter_id.map(|a| format!("$ALTERID &gt; {a}")),
    )
}

/// Only GUID and alter ID of every voucher in the range: the nightly deleted-voucher check.
pub fn voucher_ids(company: &str, from: &str, to: &str) -> String {
    envelope(
        "VkVoucherIds",
        "Voucher",
        &["GUID", "ALTERID"],
        Some(company),
        Some((from, to)),
        None,
    )
}

/// Only GUIDs of every master of a kind: the nightly deleted-master check.
pub fn master_ids(kind: MasterKind, company: &str) -> String {
    envelope(
        &format!("Vk{}Ids", kind.tally_type()),
        kind.tally_type(),
        &["GUID", "NAME"],
        Some(company),
        None,
        None,
    )
}

/// Fields asked for on each batch row of a godown.
pub const BATCH_FETCH: &[&str] = &[
    "NAME",
    "PARENT",
    "STOCKITEMNAME",
    "GODOWNNAME",
    "CLOSINGBALANCE",
    "CLOSINGVALUE",
    "EXPIRYPERIOD",
    "MFDON",
];

/// The batches held in one godown, with Tally's own closing quantity and value for each
/// (Tally's "Batch : Godown" collection, a child of that godown). Without batches switched on,
/// Tally still keeps one "Primary Batch" per item and godown, so this gives godown-wise stock
/// for every company.
pub fn godown_batches(company: &str, godown: &str) -> String {
    let id = "VkGodownBatches";
    format!(
        "<ENVELOPE><HEADER><VERSION>1</VERSION><TALLYREQUEST>Export</TALLYREQUEST><TYPE>Collection</TYPE><ID>{id}</ID></HEADER>\
<BODY><DESC><STATICVARIABLES><SVEXPORTFORMAT>$$SysName:XML</SVEXPORTFORMAT><SVCURRENTCOMPANY>{}</SVCURRENTCOMPANY></STATICVARIABLES>\
<TDL><TDLMESSAGE><COLLECTION NAME=\"{id}\" ISMODIFY=\"No\"><TYPE>Batch : Godown</TYPE><CHILDOF>{}</CHILDOF><FETCH>{}</FETCH></COLLECTION>\
</TDLMESSAGE></TDL></DESC></BODY></ENVELOPE>",
        escape(company),
        escape(godown),
        BATCH_FETCH.join(", ")
    )
}

fn envelope(
    id: &str,
    tally_type: &str,
    fetch: &[&str],
    company: Option<&str>,
    dates: Option<(&str, &str)>,
    filter: Option<String>,
) -> String {
    let mut vars = String::from("<SVEXPORTFORMAT>$$SysName:XML</SVEXPORTFORMAT>");
    if let Some(c) = company {
        vars.push_str(&format!(
            "<SVCURRENTCOMPANY>{}</SVCURRENTCOMPANY>",
            escape(c)
        ));
    }
    if let Some((from, to)) = dates {
        vars.push_str(&format!(
            "<SVFROMDATE TYPE=\"Date\">{}</SVFROMDATE><SVTODATE TYPE=\"Date\">{}</SVTODATE>",
            tally_date(from),
            tally_date(to)
        ));
    }
    let (filter_tag, formula) = match &filter {
        Some(f) => (
            "<FILTER>VkChanged</FILTER>".to_string(),
            format!("<SYSTEM TYPE=\"Formulae\" NAME=\"VkChanged\">{f}</SYSTEM>"),
        ),
        None => (String::new(), String::new()),
    };
    format!(
        "<ENVELOPE><HEADER><VERSION>1</VERSION><TALLYREQUEST>Export</TALLYREQUEST><TYPE>Collection</TYPE><ID>{id}</ID></HEADER>\
<BODY><DESC><STATICVARIABLES>{vars}</STATICVARIABLES><TDL><TDLMESSAGE>\
<COLLECTION NAME=\"{id}\" ISMODIFY=\"No\"><TYPE>{tally_type}</TYPE><FETCH>{}</FETCH>{filter_tag}</COLLECTION>{formula}\
</TDLMESSAGE></TDL></DESC></BODY></ENVELOPE>",
        fetch.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_since_requests_carry_the_filter_and_escaped_company() {
        let r = masters(
            MasterKind::Ledger,
            Product::TallyPrime,
            "A & B Traders",
            Some(41),
        );
        assert!(r.contains("<SVCURRENTCOMPANY>A &amp; B Traders</SVCURRENTCOMPANY>"));
        assert!(r.contains("<FILTER>VkChanged</FILTER>"));
        assert!(r.contains("$ALTERID &gt; 41"));
        assert!(r.contains("LEDGSTREGDETAILS"));
        let r = masters(MasterKind::Ledger, Product::TallyErp9, "X", None);
        assert!(!r.contains("LEDGSTREGDETAILS") && r.contains("PARTYGSTIN"));
        assert!(!r.contains("FILTER"));
        let v = vouchers("X", "2024-04-01", "2025-03-31", None);
        let b = godown_batches("A & B", "Main <Store>");
        assert!(b.contains("<TYPE>Batch : Godown</TYPE><CHILDOF>Main &lt;Store&gt;</CHILDOF>"));
        assert!(b.contains("CLOSINGBALANCE") && b.contains("EXPIRYPERIOD"));
        assert!(v.contains("<SVFROMDATE TYPE=\"Date\">1-Apr-2024</SVFROMDATE>"));
    }
}
