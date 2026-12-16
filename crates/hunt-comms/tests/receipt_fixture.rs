//! Synthetic Gmail MCP export + tracker ledger shared with the CLI and MCP end-to-end tests.

use hunt_comms::{parse_gmail_messages, reconcile_receipts, GmailAccount};
use hunt_domain::{CalendarDate, CampaignTimeZone};
use hunt_store::TrackerLedgerFile;

const LEDGER: &str = include_str!("fixtures/receipt-ledger.json");
const GMAIL: &str = include_str!("fixtures/receipt-gmail-mcp.json");

#[test]
fn synthetic_fixture_reports_one_match_one_missing_one_orphan() {
    let account = GmailAccount::parse("candidate@example.test").expect("account");
    let messages = parse_gmail_messages(GMAIL, Some(&account)).expect("gmail");
    assert_eq!(messages.len(), 3);
    assert!(messages
        .iter()
        .all(|m| m.message_id.starts_with("gmail:candidate@example.test:")));

    let ledger: TrackerLedgerFile = serde_json::from_str(LEDGER).expect("ledger");
    let opps = ledger.into_opportunities().expect("opportunities");
    let day = CalendarDate::parse("2026-12-15").expect("day");
    let report = reconcile_receipts(&opps, &messages, &day, CampaignTimeZone::AmericaPhoenix);

    let c = report.counts;
    assert_eq!((c.records, c.receipts, c.matched), (2, 2, 1));
    assert_eq!(
        report.matched[0].record.opportunity_id.as_str(),
        "acme-robotics-1001"
    );
    assert_eq!(report.missing_receipt.len(), 1);
    assert_eq!(
        report.missing_receipt[0].opportunity_id.as_str(),
        "globex-2002"
    );
    assert_eq!(report.orphan_receipts.len(), 1);
    assert_eq!(
        report.orphan_receipts[0].message_id,
        "gmail:candidate@example.test:msg-umbrella"
    );
    assert!(report.ambiguous.is_empty() && report.matched_by_count.is_empty());
}
