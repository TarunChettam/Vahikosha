//! The only way Vahikosha writes to Tally: "Push to Tally".
//!
//! Entries are stored in Vahikosha first. Only when the Owner or an Accountant presses
//! "Push to Tally" does the server build an import request here, and the Tally connector send it.
//! Every voucher carries a REMOTEID unique to the entry, so if the answer is lost after Tally
//! saved the voucher, the connector finds it by REMOTEID instead of sending it a second time.

use serde::{Deserialize, Serialize};

use crate::xml::{Node, escape};

/// One ledger line. `amount` in paise with Tally's sign: negative = debit, positive = credit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DraftLine {
    pub ledger: String,
    pub amount: i64,
}

/// An accounting voucher to create in Tally (Journal, Receipt, Payment, Contra...).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoucherDraft {
    /// "YYYY-MM-DD"
    pub date: String,
    pub voucher_type: String,
    pub number: Option<String>,
    pub narration: Option<String>,
    pub party: Option<String>,
    pub lines: Vec<DraftLine>,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum DraftError {
    #[error("a voucher needs at least two lines")]
    TooFewLines,
    #[error("debits and credits must be equal (they differ by {0} paise)")]
    NotBalanced(i64),
    #[error("every line needs a ledger and an amount")]
    EmptyLine,
    #[error("the date must be YYYY-MM-DD")]
    BadDate,
}

impl VoucherDraft {
    pub fn check(&self) -> Result<(), DraftError> {
        if self.lines.len() < 2 {
            return Err(DraftError::TooFewLines);
        }
        if self
            .lines
            .iter()
            .any(|l| l.ledger.trim().is_empty() || l.amount == 0)
        {
            return Err(DraftError::EmptyLine);
        }
        let sum: i64 = self.lines.iter().map(|l| l.amount).sum();
        if sum != 0 {
            return Err(DraftError::NotBalanced(sum));
        }
        let b = self.date.as_bytes();
        if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
            return Err(DraftError::BadDate);
        }
        Ok(())
    }
}

fn rupees(paise: i64) -> String {
    let sign = if paise < 0 { "-" } else { "" };
    let p = paise.unsigned_abs();
    format!("{sign}{}.{:02}", p / 100, p % 100)
}

/// The import request for one voucher.
pub fn voucher_import(
    company: &str,
    d: &VoucherDraft,
    remote_id: &str,
) -> Result<String, DraftError> {
    d.check()?;
    // Tally's import wants YYYYMMDD.
    let date = iso_compact(&d.date).ok_or(DraftError::BadDate)?;
    let mut v = format!(
        "<VOUCHER REMOTEID=\"{}\" VCHTYPE=\"{}\" ACTION=\"Create\" OBJVIEW=\"Accounting Voucher View\">\
<DATE>{date}</DATE><VOUCHERTYPENAME>{}</VOUCHERTYPENAME>",
        escape(remote_id),
        escape(&d.voucher_type),
        escape(&d.voucher_type)
    );
    if let Some(n) = &d.number {
        v.push_str(&format!("<VOUCHERNUMBER>{}</VOUCHERNUMBER>", escape(n)));
    }
    if let Some(p) = &d.party {
        v.push_str(&format!("<PARTYLEDGERNAME>{}</PARTYLEDGERNAME>", escape(p)));
    }
    if let Some(n) = &d.narration {
        v.push_str(&format!("<NARRATION>{}</NARRATION>", escape(n)));
    }
    for l in &d.lines {
        v.push_str(&format!(
            "<ALLLEDGERENTRIES.LIST><LEDGERNAME>{}</LEDGERNAME><ISDEEMEDPOSITIVE>{}</ISDEEMEDPOSITIVE><AMOUNT>{}</AMOUNT></ALLLEDGERENTRIES.LIST>",
            escape(&l.ledger),
            if l.amount < 0 { "Yes" } else { "No" },
            rupees(l.amount)
        ));
    }
    v.push_str("</VOUCHER>");
    Ok(format!(
        "<ENVELOPE><HEADER><VERSION>1</VERSION><TALLYREQUEST>Import</TALLYREQUEST><TYPE>Data</TYPE><ID>Vouchers</ID></HEADER>\
<BODY><DESC><STATICVARIABLES><SVCURRENTCOMPANY>{}</SVCURRENTCOMPANY></STATICVARIABLES></DESC>\
<DATA><TALLYMESSAGE xmlns:UDF=\"TallyUDF\">{v}</TALLYMESSAGE></DATA></BODY></ENVELOPE>",
        escape(company)
    ))
}

fn iso_compact(iso: &str) -> Option<String> {
    let b = iso.as_bytes();
    (b.len() == 10 && b[4] == b'-' && b[7] == b'-')
        .then(|| format!("{}{}{}", &iso[0..4], &iso[5..7], &iso[8..10]))
}

/// What Tally said about an import.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ImportResult {
    pub created: i64,
    pub altered: i64,
    pub errors: i64,
    pub last_voucher_id: Option<i64>,
    pub error_text: Option<String>,
}

pub fn import_result(root: &Node) -> ImportResult {
    let num = |tag: &str| {
        root.find(tag)
            .and_then(|n| n.text.trim().parse::<i64>().ok())
            .unwrap_or(0)
    };
    let error_text = root
        .find("LINEERROR")
        .map(|n| n.text.trim().to_string())
        .filter(|s| !s.is_empty());
    ImportResult {
        created: num("CREATED"),
        altered: num("ALTERED"),
        errors: num("ERRORS") + num("EXCEPTIONS"),
        last_voucher_id: root
            .find("LASTVCHID")
            .and_then(|n| n.text.trim().parse().ok())
            .filter(|v: &i64| *v > 0),
        error_text,
    }
}

/// Look for a voucher by its REMOTEID (did an earlier push already reach Tally?).
pub fn find_by_remote_id(company: &str, remote_id: &str) -> String {
    format!(
        "<ENVELOPE><HEADER><VERSION>1</VERSION><TALLYREQUEST>Export</TALLYREQUEST><TYPE>Collection</TYPE><ID>VkByRemoteId</ID></HEADER>\
<BODY><DESC><STATICVARIABLES><SVEXPORTFORMAT>$$SysName:XML</SVEXPORTFORMAT><SVCURRENTCOMPANY>{}</SVCURRENTCOMPANY></STATICVARIABLES>\
<TDL><TDLMESSAGE><COLLECTION NAME=\"VkByRemoteId\" ISMODIFY=\"No\"><TYPE>Voucher</TYPE><FETCH>MASTERID, VOUCHERNUMBER, REMOTEID</FETCH>\
<FILTER>VkRemote</FILTER></COLLECTION><SYSTEM TYPE=\"Formulae\" NAME=\"VkRemote\">$RemoteID = \"{}\"</SYSTEM></TDLMESSAGE></TDL></DESC></BODY></ENVELOPE>",
        escape(company),
        escape(&remote_id.replace('"', ""))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft() -> VoucherDraft {
        VoucherDraft {
            date: "2026-12-01".into(),
            voucher_type: "Receipt".into(),
            number: None,
            narration: Some("Cash from A & B".into()),
            party: Some("A & B Traders".into()),
            lines: vec![
                DraftLine {
                    ledger: "Cash".into(),
                    amount: -150_050,
                },
                DraftLine {
                    ledger: "A & B Traders".into(),
                    amount: 150_050,
                },
            ],
        }
    }

    #[test]
    fn builds_a_balanced_voucher_with_its_remote_id() {
        let x = voucher_import("My Co", &draft(), "vk-123").unwrap();
        assert!(x.contains("<TALLYREQUEST>Import</TALLYREQUEST>"));
        assert!(x.contains("REMOTEID=\"vk-123\""));
        assert!(x.contains("<DATE>20261201</DATE>"));
        assert!(x.contains("<AMOUNT>-1500.50</AMOUNT>"));
        assert!(x.contains("<ISDEEMEDPOSITIVE>Yes</ISDEEMEDPOSITIVE>"));
        assert!(x.contains("A &amp; B Traders"));
    }

    #[test]
    fn refuses_unbalanced_or_thin_vouchers() {
        let mut d = draft();
        d.lines[1].amount = 100;
        assert!(matches!(d.check(), Err(DraftError::NotBalanced(_))));
        d.lines.pop();
        assert_eq!(d.check(), Err(DraftError::TooFewLines));
    }

    #[test]
    fn reads_tallys_answer() {
        let root = crate::xml::parse_str(
            "<RESPONSE><CREATED>1</CREATED><ALTERED>0</ALTERED><ERRORS>0</ERRORS><LASTVCHID>812</LASTVCHID></RESPONSE>",
        )
        .unwrap();
        let r = import_result(&root);
        assert_eq!((r.created, r.errors, r.last_voucher_id), (1, 0, Some(812)));
        let root = crate::xml::parse_str(
            "<RESPONSE><CREATED>0</CREATED><ERRORS>1</ERRORS><LINEERROR>Ledger 'X' does not exist!</LINEERROR></RESPONSE>",
        )
        .unwrap();
        let r = import_result(&root);
        assert_eq!(r.errors, 1);
        assert_eq!(r.error_text.as_deref(), Some("Ledger 'X' does not exist!"));
    }
}
