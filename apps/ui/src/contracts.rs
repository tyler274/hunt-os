//! Contracts and B2B view model.
//!
//! The tab has two halves. The Dabney.moe lead list comes from
//! `GET /api/b2b-leads` and is local-only: a static snapshot publishes none of
//! it, so the tab shows the local-only notice and renders no lead. Tracked
//! contract engagements come from the ledger rows whose kind is `contract_b2b`.
//!
//! Stage changes and lead edits become `B2bLeadUpdate` bodies. A pitch draft is
//! staged and is never a send: the server marks every draft `requires_human_send`,
//! and a response that drops that flag is refused here. A lead whose
//! organization matches an active recruiter lock or rolling cap is blocked with
//! `RECRUITER_LOCK` or `POLICY_CAP_EXCEEDED` and is neither edited nor drafted.

use hunt_api::{B2bLead, B2bLeadSummary, B2bLeadUpdate, B2bStage, B2bVertical, DraftPitchResponse};
use hunt_domain::{slugify_company, CompanySlug, EngagementModel, OpportunityKind, SowStage};

use crate::ledger::PolicyBlock;

/// Shown when the host is a static snapshot or is missing. Lead contacts,
/// rates, and drafts live in local SQLite and are not part of a public export.
pub const LOCAL_ONLY_NOTE: &str = "B2B Contracting CRM Is Strictly Local-Only: lead contacts, \
     retainers, and outreach drafts stay in local SQLite and are never part of a public snapshot. \
     Run the local host to manage leads and stage pitches.";

/// Shown on every staged pitch. Drafting never sends.
pub const HUMAN_SEND_NOTE: &str =
    "Human-gated: review and send this pitch yourself. Nothing is sent.";

const SUBJECT_PREFIX: &str = "Subject:";

/// One rendered consulting lead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeadCard {
    pub id: String,
    pub organization: String,
    pub vertical: B2bVertical,
    pub vertical_label: String,
    pub location: String,
    pub contact_name: String,
    pub contact_channel: String,
    /// `Some` only when the channel is an `http` or `https` URL.
    pub contact_url: Option<String>,
    pub rate_or_retainer: String,
    pub stage: B2bStage,
    pub stage_label: String,
    pub pitch_angle: String,
    /// Subject and body parsed back out of the stored `last_draft`.
    pub draft_subject: String,
    pub draft_body: String,
    pub updated_at: String,
    /// Set when the organization is under a recruiter lock or rolling cap.
    pub block: Option<PolicyBlock>,
}

impl LeadCard {
    pub fn has_draft(&self) -> bool {
        !self.draft_body.trim().is_empty()
    }

    pub fn blocked(&self) -> bool {
        self.block.is_some()
    }
}

/// The three counters the CRM strip shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeadStats {
    pub total: usize,
    pub active_pipeline: usize,
    pub retainers_or_won: usize,
}

/// One tracked contract engagement from the ledger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractCard {
    pub company: String,
    pub role: String,
    pub billing_entity: String,
    pub rate: String,
    pub engagement: String,
    pub sow_stage: String,
    pub detail: String,
    /// `Some` only when the opportunity URL is `http` or `https`.
    pub url: Option<String>,
}

/// W-2 and contract counts for the engagements strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContractStats {
    pub w2: usize,
    pub contracts: usize,
}

/// Everything the tab renders from one load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractsPage {
    pub leads: Vec<LeadCard>,
    pub stats: LeadStats,
    pub contracts: Vec<ContractCard>,
    pub contract_stats: ContractStats,
}

/// Why a stage change, edit, or pitch draft did not go out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContractWriteBlock {
    /// The organization matches an active recruiter lock or rolling cap.
    Policy(PolicyBlock),
    /// A static snapshot or a missing host cannot change local-only leads.
    ReadOnly,
    /// The draft response did not keep the human-send gate.
    NotHumanGated,
    /// The host rejected the write for its own reason.
    Host(String),
}

impl ContractWriteBlock {
    pub fn message(&self) -> String {
        match self {
            Self::Policy(block) => block.message().to_owned(),
            Self::ReadOnly => LOCAL_ONLY_NOTE.to_owned(),
            Self::NotHumanGated => {
                "The pitch draft was not staged: it must stay human-gated and is never sent."
                    .to_owned()
            }
            Self::Host(reason) => reason.clone(),
        }
    }
}

/// A pitch the server staged. It is a draft, never a sent message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedPitch {
    pub subject: String,
    pub body: String,
}

/// Fields the create form collects. Empty strings are stored as empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewLead {
    pub organization: String,
    pub vertical: B2bVertical,
    pub stage: B2bStage,
    pub location: String,
    pub rate_or_retainer: String,
    pub contact_name: String,
    pub contact_channel: String,
    pub pitch_angle: String,
}

/// Fields the inline editor collects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeadEdits {
    pub location: String,
    pub rate_or_retainer: String,
    pub contact_name: String,
    pub contact_channel: String,
    pub pitch_angle: String,
}

/// Builds the page from a lead list, the policy companies, and the ledger.
///
/// `locked` and `capped` are company names from the demo state. A lead is
/// blocked when its organization slug matches one of them. Contract rows are
/// the applications whose kind is `contract_b2b`; every other row counts as W-2.
pub fn contracts_page(
    leads: &[B2bLead],
    summary: Option<&B2bLeadSummary>,
    locked: &[String],
    capped: &[String],
    applications: &[LedgerRow],
) -> ContractsPage {
    let locked = slugs(locked);
    let capped = slugs(capped);
    let cards = leads
        .iter()
        .map(|lead| lead_card(lead, &locked, &capped))
        .collect::<Vec<_>>();
    ContractsPage {
        stats: lead_stats(&cards, summary),
        leads: cards,
        contract_stats: contract_stats(applications),
        contracts: contract_cards(applications),
    }
}

/// A ledger row reduced to what the contract list needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerRow {
    pub company: String,
    pub role: String,
    pub location: String,
    pub compensation: String,
    pub notes: String,
    pub url: String,
    pub kind: Option<OpportunityKind>,
}

/// The card for one lead, including the policy block when one applies.
pub fn lead_card(lead: &B2bLead, locked: &[CompanySlug], capped: &[CompanySlug]) -> LeadCard {
    let (draft_subject, draft_body) = split_draft(&lead.last_draft);
    LeadCard {
        id: lead.id.clone(),
        organization: lead.organization.clone(),
        vertical: lead.vertical,
        vertical_label: vertical_label(lead.vertical).to_owned(),
        location: lead.location.clone(),
        contact_name: lead.contact_name.clone(),
        contact_url: http_url(&lead.contact_channel),
        contact_channel: lead.contact_channel.clone(),
        rate_or_retainer: lead.rate_or_retainer.clone(),
        stage: lead.stage,
        stage_label: stage_label(lead.stage).to_owned(),
        pitch_angle: lead.pitch_angle.clone(),
        draft_subject,
        draft_body,
        updated_at: lead.updated_at.clone(),
        block: organization_block(&lead.organization, locked, capped),
    }
}

/// `RECRUITER_LOCK` beats `POLICY_CAP_EXCEEDED` when a company is on both lists.
pub fn organization_block(
    organization: &str,
    locked: &[CompanySlug],
    capped: &[CompanySlug],
) -> Option<PolicyBlock> {
    let Ok(slug) = slugify_company(organization) else {
        return None;
    };
    if locked.iter().any(|locked| locked == &slug) {
        Some(PolicyBlock::RecruiterLock)
    } else if capped.iter().any(|capped| capped == &slug) {
        Some(PolicyBlock::CapExceeded)
    } else {
        None
    }
}

/// Leads matching the search text and the vertical and stage filters.
///
/// `vertical` and `stage` of `None` keep every lead. The search matches the
/// organization, location, contact, rate, and pitch angle.
pub fn filter_leads<'a>(
    leads: &'a [LeadCard],
    query: &str,
    vertical: Option<B2bVertical>,
    stage: Option<B2bStage>,
) -> Vec<&'a LeadCard> {
    let query = query.trim().to_lowercase();
    leads
        .iter()
        .filter(|lead| vertical.is_none_or(|vertical| lead.vertical == vertical))
        .filter(|lead| stage.is_none_or(|stage| lead.stage == stage))
        .filter(|lead| query.is_empty() || lead_blob(lead).contains(&query))
        .collect()
}

/// The stage-change body, or the block that stops it.
pub fn stage_change(
    card: &LeadCard,
    stage: B2bStage,
    read_only: bool,
) -> Result<B2bLeadUpdate, ContractWriteBlock> {
    if let Some(block) = card.block {
        return Err(ContractWriteBlock::Policy(block));
    }
    if read_only {
        return Err(ContractWriteBlock::ReadOnly);
    }
    Ok(B2bLeadUpdate {
        stage: Some(stage),
        ..B2bLeadUpdate::default()
    })
}

/// The create body, or the reason it cannot be saved.
pub fn create_lead(lead: &NewLead, read_only: bool) -> Result<B2bLeadUpdate, ContractWriteBlock> {
    if read_only {
        return Err(ContractWriteBlock::ReadOnly);
    }
    let organization = lead.organization.trim();
    if organization.is_empty() {
        return Err(ContractWriteBlock::Host(
            "Organization name is required.".to_owned(),
        ));
    }
    Ok(B2bLeadUpdate {
        organization: Some(organization.to_owned()),
        vertical: Some(lead.vertical),
        stage: Some(lead.stage),
        location: Some(lead.location.trim().to_owned()),
        rate_or_retainer: Some(lead.rate_or_retainer.trim().to_owned()),
        contact_name: Some(lead.contact_name.trim().to_owned()),
        contact_channel: Some(lead.contact_channel.trim().to_owned()),
        pitch_angle: Some(lead.pitch_angle.trim().to_owned()),
        ..B2bLeadUpdate::default()
    })
}

/// The inline-edit body, or the block that stops it.
pub fn lead_edits(
    card: &LeadCard,
    edits: &LeadEdits,
    read_only: bool,
) -> Result<B2bLeadUpdate, ContractWriteBlock> {
    if let Some(block) = card.block {
        return Err(ContractWriteBlock::Policy(block));
    }
    if read_only {
        return Err(ContractWriteBlock::ReadOnly);
    }
    Ok(B2bLeadUpdate {
        location: Some(edits.location.trim().to_owned()),
        rate_or_retainer: Some(edits.rate_or_retainer.trim().to_owned()),
        contact_name: Some(edits.contact_name.trim().to_owned()),
        contact_channel: Some(edits.contact_channel.trim().to_owned()),
        pitch_angle: Some(edits.pitch_angle.trim().to_owned()),
        ..B2bLeadUpdate::default()
    })
}

/// Whether a pitch may be staged for this lead.
///
/// Drafting is refused for a blocked organization and on a read-only host. The
/// draft itself is produced by the server and checked with [`staged_pitch`].
pub fn can_draft(card: &LeadCard, read_only: bool) -> Result<(), ContractWriteBlock> {
    if let Some(block) = card.block {
        return Err(ContractWriteBlock::Policy(block));
    }
    if read_only {
        return Err(ContractWriteBlock::ReadOnly);
    }
    Ok(())
}

/// Accepts a draft response only when the server kept the human-send gate.
///
/// A draft is staged text. It is never sent, so a response with
/// `requires_human_send: false` is rejected outright.
pub fn staged_pitch(response: &DraftPitchResponse) -> Result<StagedPitch, ContractWriteBlock> {
    if !response.requires_human_send {
        return Err(ContractWriteBlock::NotHumanGated);
    }
    Ok(StagedPitch {
        subject: response.subject.clone(),
        body: response.body.clone(),
    })
}

/// Stores an edited draft back into the `last_draft` field.
///
/// A subject is kept on its own line so [`split_draft`] can read it back. The
/// stored text is still a draft: saving it sends nothing.
pub fn stored_draft(subject: &str, body: &str) -> String {
    let subject = subject.trim();
    let body = body.trim();
    if subject.is_empty() {
        body.to_owned()
    } else {
        format!("{SUBJECT_PREFIX} {subject}\n\n{body}")
    }
}

/// The body that saves an edited draft, or the block that stops it.
pub fn save_draft(
    card: &LeadCard,
    subject: &str,
    body: &str,
    read_only: bool,
) -> Result<B2bLeadUpdate, ContractWriteBlock> {
    if let Some(block) = card.block {
        return Err(ContractWriteBlock::Policy(block));
    }
    if read_only {
        return Err(ContractWriteBlock::ReadOnly);
    }
    Ok(B2bLeadUpdate {
        last_draft: Some(stored_draft(subject, body)),
        ..B2bLeadUpdate::default()
    })
}

/// Reads a stored draft back into a subject and a body.
pub fn split_draft(raw: &str) -> (String, String) {
    let trimmed = raw.trim();
    let Some(rest) = trimmed.strip_prefix(SUBJECT_PREFIX) else {
        return (String::new(), trimmed.to_owned());
    };
    let rest = rest.trim_start();
    match rest.split_once("\n\n") {
        Some((subject, body)) => (subject.trim().to_owned(), body.trim().to_owned()),
        None => (rest.trim().to_owned(), String::new()),
    }
}

/// Plain text for the clipboard: the subject line, a blank line, then the body.
pub fn draft_clipboard(subject: &str, body: &str) -> String {
    let subject = subject.trim();
    if subject.is_empty() {
        body.trim().to_owned()
    } else {
        format!("{SUBJECT_PREFIX} {subject}\n\n{}", body.trim())
    }
}

/// Display label for a consulting vertical.
pub fn vertical_label(vertical: B2bVertical) -> &'static str {
    match vertical {
        B2bVertical::LegalAi => "Legal AI",
        B2bVertical::BoutiqueLaw => "Boutique Law",
        B2bVertical::GpuCompute => "GPU / Compute",
        B2bVertical::HealthcareCompliance => "Healthcare Compliance",
        B2bVertical::RustSystems => "Rust Systems",
        B2bVertical::Other => "Other",
    }
}

/// Display label for a pipeline stage.
pub fn stage_label(stage: B2bStage) -> &'static str {
    match stage {
        B2bStage::Prospect => "Prospect",
        B2bStage::Pitched => "Pitched",
        B2bStage::Discovery => "Discovery",
        B2bStage::Proposal => "Proposal",
        B2bStage::ActiveRetainer => "Active Retainer",
        B2bStage::Won => "Won",
        B2bStage::Passed => "Passed",
    }
}

/// Every vertical, in the order the filter offers them.
pub fn verticals() -> [B2bVertical; 6] {
    [
        B2bVertical::LegalAi,
        B2bVertical::BoutiqueLaw,
        B2bVertical::GpuCompute,
        B2bVertical::HealthcareCompliance,
        B2bVertical::RustSystems,
        B2bVertical::Other,
    ]
}

/// Every stage, in pipeline order.
pub fn stages() -> [B2bStage; 7] {
    [
        B2bStage::Prospect,
        B2bStage::Pitched,
        B2bStage::Discovery,
        B2bStage::Proposal,
        B2bStage::ActiveRetainer,
        B2bStage::Won,
        B2bStage::Passed,
    ]
}

/// `Some` when `raw` is an `http` or `https` URL, so a channel or opportunity
/// link never becomes a `javascript:` target.
pub fn http_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

pub fn lead_stats(cards: &[LeadCard], summary: Option<&B2bLeadSummary>) -> LeadStats {
    match summary {
        Some(summary) => LeadStats {
            total: summary.total,
            active_pipeline: summary.active_pipeline,
            retainers_or_won: summary.active_retainer + summary.won,
        },
        None => LeadStats {
            total: cards.len(),
            active_pipeline: cards
                .iter()
                .filter(|card| card.stage.is_active_pipeline())
                .count(),
            retainers_or_won: cards
                .iter()
                .filter(|card| matches!(card.stage, B2bStage::ActiveRetainer | B2bStage::Won))
                .count(),
        },
    }
}

pub fn contract_cards(rows: &[LedgerRow]) -> Vec<ContractCard> {
    rows.iter()
        .filter_map(|row| {
            let OpportunityKind::ContractB2B {
                billing_entity,
                rate_range,
                engagement_model,
                sow_stage,
            } = row.kind.as_ref()?
            else {
                return None;
            };
            Some(ContractCard {
                company: row.company.clone(),
                role: row.role.clone(),
                billing_entity: billing_entity.clone(),
                rate: rate_range
                    .clone()
                    .filter(|rate| !rate.trim().is_empty())
                    .unwrap_or_else(|| fallback(&row.compensation, "Unlisted")),
                engagement: engagement_label(*engagement_model).to_owned(),
                sow_stage: sow_label(*sow_stage).to_owned(),
                detail: if row.notes.trim().is_empty() {
                    row.location.clone()
                } else {
                    row.notes.clone()
                },
                url: http_url(&row.url),
            })
        })
        .collect()
}

pub fn contract_stats(rows: &[LedgerRow]) -> ContractStats {
    let contracts = rows
        .iter()
        .filter(|row| {
            row.kind
                .as_ref()
                .is_some_and(OpportunityKind::is_contract_b2b)
        })
        .count();
    ContractStats {
        w2: rows.len().saturating_sub(contracts),
        contracts,
    }
}

fn engagement_label(model: EngagementModel) -> &'static str {
    match model {
        EngagementModel::Hourly => "Hourly",
        EngagementModel::Retainer => "Retainer",
        EngagementModel::FixedScope => "Fixed scope",
        EngagementModel::Fractional => "Fractional",
    }
}

fn sow_label(stage: SowStage) -> &'static str {
    match stage {
        SowStage::Lead => "Lead",
        SowStage::DiscoveryCall => "Discovery call",
        SowStage::ProposalSent => "Proposal sent",
        SowStage::SowNegotiation => "SOW negotiation",
        SowStage::Active => "Active",
        SowStage::Closed => "Closed",
    }
}

fn fallback(value: &str, default: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        default.to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn lead_blob(lead: &LeadCard) -> String {
    [
        lead.organization.as_str(),
        lead.vertical_label.as_str(),
        lead.location.as_str(),
        lead.contact_name.as_str(),
        lead.contact_channel.as_str(),
        lead.rate_or_retainer.as_str(),
        lead.pitch_angle.as_str(),
    ]
    .join(" ")
    .to_lowercase()
}

fn slugs(names: &[String]) -> Vec<CompanySlug> {
    names
        .iter()
        .filter_map(|name| slugify_company(name).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hunt_domain::{EngagementModel, SowStage};

    fn lead(organization: &str, stage: B2bStage) -> B2bLead {
        B2bLead {
            id: format!(
                "lead-{}",
                organization.to_ascii_lowercase().replace(' ', "-")
            ),
            organization: organization.to_owned(),
            vertical: B2bVertical::RustSystems,
            location: "Remote".to_owned(),
            contact_name: String::new(),
            contact_channel: "https://example.com/contact".to_owned(),
            rate_or_retainer: "retainer".to_owned(),
            stage,
            pitch_angle: "local-first document pipeline".to_owned(),
            last_draft: "Subject: Intro\n\nA short pitch.".to_owned(),
            updated_at: "2026-12-18T00:00:00Z".to_owned(),
        }
    }

    fn contract_row(company: &str) -> LedgerRow {
        LedgerRow {
            company: company.to_owned(),
            role: "Consulting".to_owned(),
            location: "Remote".to_owned(),
            compensation: String::new(),
            notes: "discovery scheduled".to_owned(),
            url: "https://example.com/opportunity".to_owned(),
            kind: Some(OpportunityKind::ContractB2B {
                billing_entity: "Dabney.moe".to_owned(),
                rate_range: Some("retainer".to_owned()),
                engagement_model: EngagementModel::Retainer,
                sow_stage: SowStage::DiscoveryCall,
            }),
        }
    }

    fn w2_row(company: &str) -> LedgerRow {
        LedgerRow {
            company: company.to_owned(),
            role: "Engineer".to_owned(),
            location: "Remote".to_owned(),
            compensation: String::new(),
            notes: String::new(),
            url: String::new(),
            kind: None,
        }
    }

    #[test]
    fn leads_render_organization_vertical_stage_rate_and_next_step() {
        let leads = [lead("Northwind Systems", B2bStage::Discovery)];
        let page = contracts_page(&leads, None, &[], &[], &[]);
        let card = &page.leads[0];
        assert_eq!(card.organization, "Northwind Systems");
        assert_eq!(card.vertical_label, "Rust Systems");
        assert_eq!(card.stage_label, "Discovery");
        assert_eq!(card.rate_or_retainer, "retainer");
        assert_eq!(card.draft_subject, "Intro");
        assert_eq!(card.draft_body, "A short pitch.");
        assert!(card.contact_url.is_some());
        assert_eq!(page.stats.total, 1);
        assert_eq!(page.stats.active_pipeline, 1);
    }

    #[test]
    fn summary_counters_drive_the_strip() {
        let summary = B2bLeadSummary {
            total: 4,
            active_pipeline: 2,
            pitched: 1,
            discovery: 1,
            active_retainer: 1,
            won: 1,
        };
        let page = contracts_page(&[], Some(&summary), &[], &[], &[]);
        assert_eq!(page.stats.retainers_or_won, 2);
    }

    #[test]
    fn stage_change_and_edits_become_update_bodies() {
        let card = lead_card(&lead("Northwind Systems", B2bStage::Prospect), &[], &[]);
        let update = stage_change(&card, B2bStage::Pitched, false).unwrap();
        assert_eq!(update.stage, Some(B2bStage::Pitched));
        assert!(update.organization.is_none());

        let edits = LeadEdits {
            location: " Phoenix ".to_owned(),
            rate_or_retainer: " hourly ".to_owned(),
            contact_name: String::new(),
            contact_channel: "referral".to_owned(),
            pitch_angle: "wasm pipeline".to_owned(),
        };
        let update = lead_edits(&card, &edits, false).unwrap();
        assert_eq!(update.location.as_deref(), Some("Phoenix"));
        assert_eq!(update.pitch_angle.as_deref(), Some("wasm pipeline"));
    }

    #[test]
    fn a_pitch_draft_is_staged_and_never_sent() {
        let card = lead_card(&lead("Northwind Systems", B2bStage::Prospect), &[], &[]);
        assert!(can_draft(&card, false).is_ok());

        let staged = staged_pitch(&DraftPitchResponse {
            subject: "Intro".to_owned(),
            body: "A short pitch.".to_owned(),
            requires_human_send: true,
            lead: lead("Northwind Systems", B2bStage::Prospect),
        })
        .unwrap();
        assert_eq!(staged.subject, "Intro");

        // A draft that claims it can send itself is refused.
        let refused = staged_pitch(&DraftPitchResponse {
            subject: "Intro".to_owned(),
            body: "A short pitch.".to_owned(),
            requires_human_send: false,
            lead: lead("Northwind Systems", B2bStage::Prospect),
        });
        assert!(matches!(refused, Err(ContractWriteBlock::NotHumanGated)));

        // Saving an edited draft stores text and sends nothing.
        let saved = save_draft(&card, "Hello", "Body text", false).unwrap();
        assert_eq!(
            saved.last_draft.as_deref(),
            Some("Subject: Hello\n\nBody text")
        );
    }

    #[test]
    fn a_locked_or_capped_lead_is_neither_edited_nor_drafted() {
        let leads = [
            lead("Fabrikam", B2bStage::Prospect),
            lead("Contoso", B2bStage::Proposal),
        ];
        let page = contracts_page(
            &leads,
            None,
            &["Fabrikam".to_owned()],
            &["Contoso".to_owned()],
            &[],
        );
        assert_eq!(page.leads[0].block, Some(PolicyBlock::RecruiterLock));
        assert_eq!(page.leads[0].block.unwrap().code(), "RECRUITER_LOCK");
        assert_eq!(page.leads[1].block, Some(PolicyBlock::CapExceeded));
        assert_eq!(page.leads[1].block.unwrap().code(), "POLICY_CAP_EXCEEDED");

        for card in &page.leads {
            assert!(matches!(
                stage_change(card, B2bStage::Won, false),
                Err(ContractWriteBlock::Policy(_))
            ));
            assert!(matches!(
                can_draft(card, false),
                Err(ContractWriteBlock::Policy(_))
            ));
            assert!(matches!(
                lead_edits(card, &blank_edits(), false),
                Err(ContractWriteBlock::Policy(_))
            ));
        }
    }

    #[test]
    fn a_read_only_snapshot_blocks_every_write_and_keeps_contracts() {
        let card = lead_card(&lead("Northwind Systems", B2bStage::Prospect), &[], &[]);
        assert!(matches!(
            stage_change(&card, B2bStage::Pitched, true),
            Err(ContractWriteBlock::ReadOnly)
        ));
        assert!(matches!(
            can_draft(&card, true),
            Err(ContractWriteBlock::ReadOnly)
        ));
        assert!(matches!(
            create_lead(&blank_new_lead(), true),
            Err(ContractWriteBlock::ReadOnly)
        ));

        let rows = [
            contract_row("Northwind"),
            w2_row("Fabrikam"),
            w2_row("Contoso"),
        ];
        let page = contracts_page(&[], None, &[], &[], &rows);
        assert_eq!(
            page.contract_stats,
            ContractStats {
                w2: 2,
                contracts: 1
            }
        );
        assert_eq!(page.contracts.len(), 1);
        assert_eq!(page.contracts[0].billing_entity, "Dabney.moe");
        assert_eq!(page.contracts[0].engagement, "Retainer");
        assert_eq!(page.contracts[0].sow_stage, "Discovery call");
        assert!(page.contracts[0].url.is_some());
    }

    #[test]
    fn filtering_matches_text_vertical_and_stage() {
        let mut gpu = lead("Northwind Systems", B2bStage::Pitched);
        gpu.vertical = B2bVertical::GpuCompute;
        let leads = [lead("Fabrikam Law", B2bStage::Prospect), gpu];
        let page = contracts_page(&leads, None, &[], &[], &[]);

        let pitched = filter_leads(&page.leads, "", None, Some(B2bStage::Pitched));
        assert_eq!(pitched.len(), 1);
        assert_eq!(pitched[0].organization, "Northwind Systems");

        let found = filter_leads(&page.leads, "fabrikam", None, None);
        assert_eq!(found.len(), 1);

        let none = filter_leads(&page.leads, "", Some(B2bVertical::LegalAi), None);
        assert!(none.is_empty());
    }

    #[test]
    fn drafts_round_trip_and_links_stay_http() {
        assert_eq!(
            split_draft("Subject: Hello\n\nBody"),
            ("Hello".to_owned(), "Body".to_owned())
        );
        assert_eq!(
            split_draft("just a body"),
            (String::new(), "just a body".to_owned())
        );
        assert_eq!(stored_draft("Hello", "Body"), "Subject: Hello\n\nBody");
        assert_eq!(draft_clipboard("", "Body"), "Body");

        assert!(http_url("https://example.com").is_some());
        assert!(http_url("javascript:alert(1)").is_none());
        assert!(http_url("referral note").is_none());
    }

    #[test]
    fn creating_a_lead_requires_an_organization() {
        let missing = create_lead(&blank_new_lead(), false);
        assert!(matches!(missing, Err(ContractWriteBlock::Host(_))));

        let mut lead = blank_new_lead();
        lead.organization = "  Northwind  ".to_owned();
        lead.pitch_angle = "wasm".to_owned();
        let created = create_lead(&lead, false).unwrap();
        assert_eq!(created.organization.as_deref(), Some("Northwind"));
        assert_eq!(created.vertical, Some(B2bVertical::RustSystems));
    }

    fn blank_edits() -> LeadEdits {
        LeadEdits {
            location: String::new(),
            rate_or_retainer: String::new(),
            contact_name: String::new(),
            contact_channel: String::new(),
            pitch_angle: String::new(),
        }
    }

    fn blank_new_lead() -> NewLead {
        NewLead {
            organization: String::new(),
            vertical: B2bVertical::RustSystems,
            stage: B2bStage::Prospect,
            location: String::new(),
            rate_or_retainer: String::new(),
            contact_name: String::new(),
            contact_channel: String::new(),
            pitch_angle: String::new(),
        }
    }
}
