//! Fundraising view state.
//!
//! Firms arrive through `GET /api/fundraising`. This module decides what a
//! loaded workspace means: which firms the stage and search filters keep,
//! whether a follow-up is due, and whether a draft may be staged or approved.
//! Staging a draft stores text through `POST /api/fundraising/firms/{id}/drafts`
//! and never sends it. Approval is a separate operator step, and a firm whose
//! name matches a recruiter lock or a rolling cap shows `RECRUITER_LOCK` or
//! `POLICY_CAP_EXCEEDED` and cannot be approved. A static snapshot publishes
//! no fundraising export, so the tab stays read-only.

use hunt_domain::{slugify_company, CompanySlug, FundraisingStage, OutreachChannel};
use serde_json::{json, Value};

use crate::contracts::http_url;
use crate::ledger::PolicyBlock;

/// Shown when the host is a static snapshot or is missing. Investor research
/// and drafts stay in local SQLite and are not part of a public export.
pub const LOCAL_ONLY_NOTE: &str = "Investor research and drafts stay in local SQLite and are \
    never exported. Run hunt serve to open this workspace. A published snapshot shows only \
    the firms that export includes, read-only.";

/// Shown on every staged draft. Saving never sends.
pub const UNSENT_NOTE: &str =
    "Draft saved locally. Nothing was sent. Review, copy, and send it yourself outside HuntOS.";

/// Shown after the operator approves a draft for sending outside HuntOS.
pub const APPROVED_NOTE: &str =
    "Approved for you to send outside HuntOS. HuntOS did not send this draft.";

/// One published source link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceLinkCard {
    pub label: String,
    pub url: String,
    /// `Some` only when the URL is `http` or `https`.
    pub href: Option<String>,
}

/// One sourced professional contact route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvestorContactCard {
    pub name: String,
    pub title: String,
    pub channel: OutreachChannel,
    pub channel_label: String,
    pub route: String,
    /// `Some` only when the route is an `http` or `https` URL.
    pub route_url: Option<String>,
    pub verified_on: String,
    pub source_url: String,
    pub source_href: Option<String>,
}

/// Approval state of one unsent introduction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftApproval {
    /// Staged text. Not approved, and not sent.
    Staged,
    /// The operator approved sending it outside HuntOS. Still not sent.
    Approved,
}

/// One unsent introduction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntroDraftCard {
    pub channel: OutreachChannel,
    pub channel_label: String,
    pub subject: String,
    pub body: String,
    pub updated_at: String,
    pub approval: DraftApproval,
}

/// One researched firm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FundraisingFirmCard {
    pub id: String,
    pub name: String,
    pub website: String,
    pub website_url: Option<String>,
    pub location: String,
    pub stage_focus: String,
    pub thesis: String,
    pub fit: String,
    pub caveat: String,
    pub stage: FundraisingStage,
    pub stage_label: String,
    pub preferred_channel: Option<OutreachChannel>,
    pub channel_label: String,
    pub next_action: String,
    pub follow_up_on: Option<String>,
    /// Last recorded contact: the follow-up date when outreach has started,
    /// otherwise the firm's last update.
    pub last_contact: String,
    pub notes: String,
    pub suppressed: bool,
    pub suppression_reason: String,
    pub verified_on: Option<String>,
    pub follow_up_due: bool,
    pub missing_channel: bool,
    pub contacts: Vec<InvestorContactCard>,
    pub sources: Vec<SourceLinkCard>,
    pub drafts: Vec<IntroDraftCard>,
    /// Set when the firm name matches a recruiter lock or a rolling cap.
    pub block: Option<PolicyBlock>,
}

impl FundraisingFirmCard {
    pub fn blocked(&self) -> bool {
        self.block.is_some()
    }
}

/// Counters the summary strip shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FundraisingSummaryCard {
    pub total: usize,
    pub shortlisted: usize,
    pub draft_ready: usize,
    pub contacted: usize,
    pub follow_ups_due: usize,
    pub missing_channel: usize,
    pub do_not_contact: usize,
}

/// Decoded `GET /api/fundraising` body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FundraisingPage {
    pub firms: Vec<FundraisingFirmCard>,
    pub summary: FundraisingSummaryCard,
    pub today: String,
    pub storage_notice: String,
}

/// Stage filter, including the two derived filters the legacy tab offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FundraisingFilter {
    #[default]
    All,
    Stage(FundraisingStage),
    FollowUpDue,
    DoNotContact,
}

impl FundraisingFilter {
    pub fn parse(raw: &str) -> Self {
        match raw.trim() {
            "follow_up_due" => Self::FollowUpDue,
            "do_not_contact" => Self::DoNotContact,
            other => FundraisingStage::parse(other)
                .map(Self::Stage)
                .unwrap_or(Self::All),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Stage(stage) => stage.as_str(),
            Self::FollowUpDue => "follow_up_due",
            Self::DoNotContact => "do_not_contact",
        }
    }
}

/// Why a firm edit, draft save, or draft approval did not go ahead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FundraisingWriteBlock {
    /// The firm matches an active recruiter lock or rolling cap.
    Policy(PolicyBlock),
    /// A static snapshot or a missing host cannot change local-only firms.
    ReadOnly,
    /// The firm is marked do-not-contact.
    Suppressed,
    /// The draft body is empty.
    EmptyDraft,
    /// The host rejected the write for its own reason.
    Host(String),
}

impl FundraisingWriteBlock {
    pub fn message(&self) -> String {
        match self {
            Self::Policy(block) => block.message().to_owned(),
            Self::ReadOnly => LOCAL_ONLY_NOTE.to_owned(),
            Self::Suppressed => {
                "This firm is marked do-not-contact, so the draft stays unsent.".to_owned()
            }
            Self::EmptyDraft => "A draft needs a body before it can be staged.".to_owned(),
            Self::Host(reason) => reason.clone(),
        }
    }
}

/// Fields the firm editor collects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirmPatchInput {
    pub stage: FundraisingStage,
    pub preferred_channel: Option<OutreachChannel>,
    pub follow_up_on: Option<String>,
    pub next_action: String,
    pub do_not_contact: Option<String>,
    pub notes: String,
}

pub fn stage_label(stage: FundraisingStage) -> &'static str {
    match stage {
        FundraisingStage::Research => "Research",
        FundraisingStage::Shortlisted => "Shortlisted",
        FundraisingStage::DraftReady => "Draft Ready",
        FundraisingStage::Contacted => "Contacted",
        FundraisingStage::InConversation => "In Conversation",
        FundraisingStage::Passed => "Passed",
    }
}

pub fn channel_label(channel: OutreachChannel) -> &'static str {
    match channel {
        OutreachChannel::Email => "Email",
        OutreachChannel::LinkedIn => "LinkedIn",
        OutreachChannel::FirmForm => "Firm form",
    }
}

/// `RECRUITER_LOCK` beats `POLICY_CAP_EXCEEDED` when a firm is on both lists.
pub fn firm_block(
    name: &str,
    locked: &[CompanySlug],
    capped: &[CompanySlug],
) -> Option<PolicyBlock> {
    let Ok(slug) = slugify_company(name) else {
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

/// Decode a `GET /api/fundraising` body into cards.
///
/// `include_drafts` is false for a public snapshot so private draft text never
/// appears in a published view. A live host keeps drafts, still unsent.
pub fn page_from_json(
    value: &Value,
    locked: &[CompanySlug],
    capped: &[CompanySlug],
    include_drafts: bool,
) -> Result<FundraisingPage, String> {
    let firms = value
        .get("firms")
        .and_then(Value::as_array)
        .ok_or_else(|| "fundraising response is missing firms".to_owned())?;
    let today = value
        .get("today")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let mut cards = Vec::with_capacity(firms.len());
    for firm in firms {
        cards.push(firm_from_json(
            firm,
            &today,
            locked,
            capped,
            include_drafts,
        )?);
    }
    let summary = summary_from_json(value.get("summary"), &cards, &today);
    Ok(FundraisingPage {
        firms: cards,
        summary,
        today,
        storage_notice: value
            .get("storage_notice")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
    })
}

/// An empty read-only page used when the snapshot or host has no export.
pub fn empty_page() -> FundraisingPage {
    FundraisingPage {
        firms: Vec::new(),
        summary: FundraisingSummaryCard::default(),
        today: String::new(),
        storage_notice: LOCAL_ONLY_NOTE.to_owned(),
    }
}

pub fn filter_firms<'a>(
    firms: &'a [FundraisingFirmCard],
    query: &str,
    filter: FundraisingFilter,
) -> Vec<&'a FundraisingFirmCard> {
    let query = query.trim().to_lowercase();
    firms
        .iter()
        .filter(|firm| match filter {
            FundraisingFilter::All => true,
            FundraisingFilter::Stage(stage) => firm.stage == stage,
            FundraisingFilter::FollowUpDue => firm.follow_up_due,
            FundraisingFilter::DoNotContact => firm.suppressed,
        })
        .filter(|firm| {
            if query.is_empty() {
                return true;
            }
            let mut hay = format!(
                "{} {} {} {} {}",
                firm.name, firm.location, firm.thesis, firm.fit, firm.stage_focus
            );
            for contact in &firm.contacts {
                hay.push(' ');
                hay.push_str(&contact.name);
                hay.push(' ');
                hay.push_str(&contact.title);
            }
            hay.to_lowercase().contains(&query)
        })
        .collect()
}

/// Whether a draft may be staged for this firm. Staging never sends.
pub fn can_stage_draft(
    firm: &FundraisingFirmCard,
    body: &str,
    read_only: bool,
) -> Result<(), FundraisingWriteBlock> {
    write_gate(firm, read_only)?;
    if body.trim().is_empty() {
        return Err(FundraisingWriteBlock::EmptyDraft);
    }
    Ok(())
}

/// Whether the operator may approve a staged draft.
///
/// Approval is not a send. A locked, capped, suppressed, or read-only firm
/// cannot be approved, and an empty draft cannot be approved.
pub fn can_approve_draft(
    firm: &FundraisingFirmCard,
    draft: &IntroDraftCard,
    read_only: bool,
) -> Result<(), FundraisingWriteBlock> {
    write_gate(firm, read_only)?;
    if draft.body.trim().is_empty() {
        return Err(FundraisingWriteBlock::EmptyDraft);
    }
    Ok(())
}

/// JSON body for `POST /api/fundraising/firms/{id}/drafts`.
pub fn save_draft_payload(
    channel: OutreachChannel,
    subject: &str,
    body: &str,
    firm: &FundraisingFirmCard,
    read_only: bool,
) -> Result<Value, FundraisingWriteBlock> {
    can_stage_draft(firm, body, read_only)?;
    Ok(json!({
        "channel": channel.as_str(),
        "subject": subject.trim(),
        "body": body.trim(),
    }))
}

/// JSON body for `PATCH /api/fundraising/firms/{id}`.
pub fn firm_patch_payload(
    patch: &FirmPatchInput,
    firm: &FundraisingFirmCard,
    read_only: bool,
) -> Result<Value, FundraisingWriteBlock> {
    write_gate(firm, read_only)?;
    Ok(json!({
        "stage": patch.stage.as_str(),
        "preferred_channel": patch.preferred_channel.map(OutreachChannel::as_str),
        "follow_up_on": patch.follow_up_on,
        "next_action": patch.next_action,
        "do_not_contact": patch.do_not_contact,
        "notes": patch.notes,
    }))
}

/// Clipboard text for a staged draft. Copying does not send it.
pub fn draft_clipboard(subject: &str, body: &str) -> String {
    let subject = subject.trim();
    if subject.is_empty() {
        body.to_owned()
    } else {
        format!("Subject: {subject}\n\n{body}")
    }
}

fn write_gate(firm: &FundraisingFirmCard, read_only: bool) -> Result<(), FundraisingWriteBlock> {
    if let Some(block) = firm.block {
        return Err(FundraisingWriteBlock::Policy(block));
    }
    if read_only {
        return Err(FundraisingWriteBlock::ReadOnly);
    }
    if firm.suppressed {
        return Err(FundraisingWriteBlock::Suppressed);
    }
    Ok(())
}

fn firm_from_json(
    value: &Value,
    today: &str,
    locked: &[CompanySlug],
    capped: &[CompanySlug],
    include_drafts: bool,
) -> Result<FundraisingFirmCard, String> {
    let id = required_str(value, "id")?;
    let name = required_str(value, "name")?;
    let stage =
        FundraisingStage::parse(&required_str(value, "stage")?).map_err(|err| err.to_string())?;
    let preferred_channel = optional_channel(value.get("preferred_channel"))?;
    let suppression = value.get("suppression").cloned().unwrap_or(Value::Null);
    let suppressed = suppression.get("state").and_then(Value::as_str) == Some("do_not_contact");
    let suppression_reason = suppression
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let follow_up_on = optional_str(value.get("follow_up_on"));
    let contacts = contacts_from_json(value.get("contacts"))?;
    let drafts = if include_drafts {
        drafts_from_json(value.get("drafts"))?
    } else {
        Vec::new()
    };
    let follow_up_due = follow_up_on
        .as_deref()
        .is_some_and(|day| !today.is_empty() && day <= today)
        && !suppressed
        && stage != FundraisingStage::Passed;
    let updated_at = optional_str(value.get("updated_at")).unwrap_or_default();
    let last_contact = last_contact_label(stage, follow_up_on.as_deref(), &updated_at);
    let website = optional_str(value.get("website")).unwrap_or_default();
    Ok(FundraisingFirmCard {
        id,
        name: name.clone(),
        website_url: http_url(&website),
        website,
        location: optional_str(value.get("location")).unwrap_or_default(),
        stage_focus: optional_str(value.get("stage_focus")).unwrap_or_default(),
        thesis: optional_str(value.get("thesis")).unwrap_or_default(),
        fit: optional_str(value.get("fit")).unwrap_or_default(),
        caveat: optional_str(value.get("caveat")).unwrap_or_default(),
        stage,
        stage_label: stage_label(stage).to_owned(),
        channel_label: preferred_channel
            .map(channel_label)
            .unwrap_or("None")
            .to_owned(),
        preferred_channel,
        next_action: optional_str(value.get("next_action")).unwrap_or_default(),
        follow_up_on,
        last_contact,
        notes: optional_str(value.get("notes")).unwrap_or_default(),
        suppressed,
        suppression_reason,
        verified_on: optional_str(value.get("verified_on")),
        follow_up_due,
        missing_channel: contacts.is_empty(),
        contacts,
        sources: sources_from_json(value.get("sources"))?,
        drafts,
        block: firm_block(&name, locked, capped),
    })
}

fn last_contact_label(
    stage: FundraisingStage,
    follow_up_on: Option<&str>,
    updated_at: &str,
) -> String {
    if matches!(
        stage,
        FundraisingStage::Contacted | FundraisingStage::InConversation
    ) {
        if let Some(day) = follow_up_on.filter(|day| !day.is_empty()) {
            return day.to_owned();
        }
        if !updated_at.is_empty() {
            return updated_at.to_owned();
        }
    }
    if let Some(day) = follow_up_on.filter(|day| !day.is_empty()) {
        return day.to_owned();
    }
    if updated_at.is_empty() {
        "—".to_owned()
    } else {
        updated_at.to_owned()
    }
}

fn contacts_from_json(value: Option<&Value>) -> Result<Vec<InvestorContactCard>, String> {
    let Some(rows) = value.and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut contacts = Vec::with_capacity(rows.len());
    for row in rows {
        let channel = OutreachChannel::parse(&required_str(row, "channel")?)
            .map_err(|err| err.to_string())?;
        let route = optional_str(row.get("route")).unwrap_or_default();
        let source_url = optional_str(row.get("source_url")).unwrap_or_default();
        contacts.push(InvestorContactCard {
            name: optional_str(row.get("name")).unwrap_or_default(),
            title: optional_str(row.get("title")).unwrap_or_default(),
            channel,
            channel_label: channel_label(channel).to_owned(),
            route_url: http_url(&route),
            route,
            verified_on: optional_str(row.get("verified_on")).unwrap_or_default(),
            source_href: http_url(&source_url),
            source_url,
        });
    }
    Ok(contacts)
}

fn drafts_from_json(value: Option<&Value>) -> Result<Vec<IntroDraftCard>, String> {
    let Some(rows) = value.and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut drafts = Vec::with_capacity(rows.len());
    for row in rows {
        let channel = OutreachChannel::parse(&required_str(row, "channel")?)
            .map_err(|err| err.to_string())?;
        drafts.push(IntroDraftCard {
            channel,
            channel_label: channel_label(channel).to_owned(),
            subject: optional_str(row.get("subject")).unwrap_or_default(),
            body: optional_str(row.get("body")).unwrap_or_default(),
            updated_at: optional_str(row.get("updated_at")).unwrap_or_default(),
            approval: DraftApproval::Staged,
        });
    }
    Ok(drafts)
}

fn sources_from_json(value: Option<&Value>) -> Result<Vec<SourceLinkCard>, String> {
    let Some(rows) = value.and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut sources = Vec::with_capacity(rows.len());
    for row in rows {
        let url = optional_str(row.get("url")).unwrap_or_default();
        sources.push(SourceLinkCard {
            label: optional_str(row.get("label")).unwrap_or_else(|| url.clone()),
            href: http_url(&url),
            url,
        });
    }
    Ok(sources)
}

fn summary_from_json(
    value: Option<&Value>,
    firms: &[FundraisingFirmCard],
    today: &str,
) -> FundraisingSummaryCard {
    if let Some(summary) = value {
        return FundraisingSummaryCard {
            total: usize_field(summary, "total").unwrap_or(firms.len()),
            shortlisted: usize_field(summary, "shortlisted").unwrap_or(0),
            draft_ready: usize_field(summary, "draft_ready").unwrap_or(0),
            contacted: usize_field(summary, "contacted").unwrap_or(0)
                + usize_field(summary, "in_conversation").unwrap_or(0),
            follow_ups_due: usize_field(summary, "follow_ups_due").unwrap_or(0),
            missing_channel: usize_field(summary, "missing_channel").unwrap_or(0),
            do_not_contact: usize_field(summary, "do_not_contact").unwrap_or(0),
        };
    }
    let mut summary = FundraisingSummaryCard {
        total: firms.len(),
        ..FundraisingSummaryCard::default()
    };
    for firm in firms {
        summary.shortlisted += usize::from(firm.stage == FundraisingStage::Shortlisted);
        summary.draft_ready += usize::from(firm.stage == FundraisingStage::DraftReady);
        summary.contacted += usize::from(matches!(
            firm.stage,
            FundraisingStage::Contacted | FundraisingStage::InConversation
        ));
        summary.follow_ups_due += usize::from(firm.follow_up_due);
        summary.missing_channel += usize::from(firm.missing_channel);
        summary.do_not_contact += usize::from(firm.suppressed);
        let _ = today;
    }
    summary
}

fn required_str(value: &Value, key: &str) -> Result<String, String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("fundraising firm is missing {key}"))
}

fn optional_str(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) => Some(text.clone()),
        _ => None,
    }
}

fn optional_channel(value: Option<&Value>) -> Result<Option<OutreachChannel>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) if raw.trim().is_empty() => Ok(None),
        Some(Value::String(raw)) => OutreachChannel::parse(raw)
            .map(Some)
            .map_err(|err| err.to_string()),
        Some(_) => Err("preferred_channel must be a string or null".to_owned()),
    }
}

fn usize_field(value: &Value, key: &str) -> Option<usize> {
    value.get(key).and_then(Value::as_u64).map(|n| n as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hunt_domain::slugify_company;

    fn slug(name: &str) -> CompanySlug {
        slugify_company(name).expect("slug")
    }

    fn sample_payload() -> Value {
        json!({
            "today": "2026-12-19",
            "storage_notice": "Private local SQLite only.",
            "summary": {
                "total": 2,
                "shortlisted": 1,
                "draft_ready": 1,
                "contacted": 0,
                "in_conversation": 0,
                "follow_ups_due": 1,
                "missing_channel": 0,
                "do_not_contact": 0
            },
            "firms": [
                {
                    "id": "example.com",
                    "name": "Example Seed Partners",
                    "website": "https://example.com",
                    "location": "Remote",
                    "stage_focus": "Seed",
                    "thesis": "Systems tools",
                    "fit": "Local-first",
                    "caveat": "",
                    "stage": "draft_ready",
                    "preferred_channel": "firm_form",
                    "next_action": "Review the staged intro",
                    "follow_up_on": "2026-12-01",
                    "suppression": { "state": "contactable" },
                    "verified_on": "2026-12-15",
                    "notes": "",
                    "sources": [{ "label": "Team", "url": "https://example.com/team" }],
                    "contacts": [{
                        "name": "Avery Example",
                        "title": "Partner",
                        "channel": "firm_form",
                        "route": "https://example.com/contact",
                        "source_url": "https://example.com/team",
                        "verified_on": "2026-12-15"
                    }],
                    "drafts": [{
                        "channel": "firm_form",
                        "subject": "Intro",
                        "body": "Hello from the sample workspace.",
                        "updated_at": "2026-12-16T00:00:00Z"
                    }],
                    "updated_at": "2026-12-16T00:00:00Z"
                },
                {
                    "id": "northwind.example",
                    "name": "Northwind Capital",
                    "website": "https://northwind.example",
                    "location": "Remote",
                    "stage_focus": "Seed",
                    "thesis": "Infrastructure",
                    "fit": "",
                    "caveat": "",
                    "stage": "shortlisted",
                    "preferred_channel": null,
                    "next_action": "",
                    "follow_up_on": null,
                    "suppression": { "state": "contactable" },
                    "verified_on": null,
                    "notes": "",
                    "sources": [],
                    "contacts": [{
                        "name": "Avery Example",
                        "title": "Principal",
                        "channel": "linkedin",
                        "route": "https://example.com/in/avery-example",
                        "source_url": "https://northwind.example/team",
                        "verified_on": "2026-12-15"
                    }],
                    "drafts": [],
                    "updated_at": "2026-12-15T00:00:00Z"
                }
            ]
        })
    }

    #[test]
    fn firms_render_name_stage_channel_and_last_contact() {
        let page = page_from_json(&sample_payload(), &[], &[], true).unwrap();
        let firm = &page.firms[0];
        assert_eq!(firm.name, "Example Seed Partners");
        assert_eq!(firm.stage_label, "Draft Ready");
        assert_eq!(firm.channel_label, "Firm form");
        assert_eq!(firm.last_contact, "2026-12-01");
        assert!(firm.follow_up_due);
        assert_eq!(page.summary.draft_ready, 1);
        assert_eq!(page.summary.follow_ups_due, 1);
    }

    #[test]
    fn a_staged_draft_stays_unsent_until_the_operator_approves_it() {
        let page = page_from_json(&sample_payload(), &[], &[], true).unwrap();
        let firm = &page.firms[0];
        let draft = &firm.drafts[0];
        assert_eq!(draft.approval, DraftApproval::Staged);
        let payload = save_draft_payload(
            OutreachChannel::FirmForm,
            "Intro",
            "Hello from the sample workspace.",
            firm,
            false,
        )
        .unwrap();
        assert_eq!(payload["channel"], "firm_form");
        assert_eq!(payload["body"], "Hello from the sample workspace.");
        assert!(payload.get("send").is_none());
        assert!(can_approve_draft(firm, draft, false).is_ok());
        assert_eq!(
            draft_clipboard(&draft.subject, &draft.body),
            "Subject: Intro\n\nHello from the sample workspace."
        );
        assert!(UNSENT_NOTE.contains("Nothing was sent"));
        assert!(APPROVED_NOTE.contains("did not send"));
    }

    #[test]
    fn a_locked_or_capped_firm_shows_the_policy_code_and_cannot_approve() {
        let locked = [slug("Example Seed Partners")];
        let capped = [slug("Northwind Capital")];
        let page = page_from_json(&sample_payload(), &locked, &capped, true).unwrap();
        assert_eq!(page.firms[0].block, Some(PolicyBlock::RecruiterLock));
        assert_eq!(page.firms[0].block.unwrap().code(), "RECRUITER_LOCK");
        assert_eq!(page.firms[1].block, Some(PolicyBlock::CapExceeded));
        assert_eq!(page.firms[1].block.unwrap().code(), "POLICY_CAP_EXCEEDED");

        let draft = &page.firms[0].drafts[0];
        assert!(matches!(
            can_approve_draft(&page.firms[0], draft, false),
            Err(FundraisingWriteBlock::Policy(PolicyBlock::RecruiterLock))
        ));
        assert!(matches!(
            save_draft_payload(
                OutreachChannel::FirmForm,
                "Intro",
                "Hello from the sample workspace.",
                &page.firms[0],
                false,
            ),
            Err(FundraisingWriteBlock::Policy(PolicyBlock::RecruiterLock))
        ));
    }

    #[test]
    fn a_snapshot_page_drops_private_drafts_and_blocks_writes() {
        let page = page_from_json(&sample_payload(), &[], &[], false).unwrap();
        assert!(page.firms[0].drafts.is_empty());
        assert_eq!(page.firms[0].name, "Example Seed Partners");
        let firm = &page.firms[0];
        assert!(matches!(
            can_stage_draft(firm, "Hello", true),
            Err(FundraisingWriteBlock::ReadOnly)
        ));
        let empty = empty_page();
        assert!(empty.firms.is_empty());
        assert!(!LOCAL_ONLY_NOTE.contains("style="));
    }

    #[test]
    fn filters_keep_follow_ups_and_search_text() {
        let page = page_from_json(&sample_payload(), &[], &[], true).unwrap();
        let due = filter_firms(&page.firms, "", FundraisingFilter::FollowUpDue);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, "example.com");
        let found = filter_firms(&page.firms, "northwind", FundraisingFilter::All);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Northwind Capital");
    }
}
