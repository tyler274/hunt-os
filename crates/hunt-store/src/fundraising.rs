#![forbid(unsafe_code)]

//! Private Dabney.moe fundraising workspace: researched firms, sourced professional contact
//! routes and unsent introduction drafts. Local SQLite only; never part of public exports.

use std::collections::{BTreeMap, BTreeSet};

use hunt_domain::{
    check_stage, validate_iso_date, ContactSuppression, FirmKey, FundraisingStage, OutreachChannel,
    OutreachReadiness,
};
use sea_orm::sea_query::OnConflict;
use sea_orm::{
    ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder, Set, TransactionTrait,
};
use serde::{Deserialize, Serialize};

use crate::entities::{fundraising_contact, fundraising_draft, fundraising_firm};
use crate::fundraising_brief::ResearchBrief;
use crate::sqlite::{now_iso_utc, SqliteStore};
use crate::StoreError;

pub const FUNDRAISING_IMPORT_SCHEMA_VERSION: u32 = 1;

/// Public page that supports a research claim.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceLink {
    pub label: String,
    pub url: String,
}

/// Published professional contact route for a named investment professional.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InvestorContact {
    pub name: String,
    #[serde(default)]
    pub title: String,
    pub channel: OutreachChannel,
    pub route: String,
    pub source_url: String,
    pub verified_on: String,
}

/// Unsent introduction for one channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftInput {
    pub channel: OutreachChannel,
    #[serde(default)]
    pub subject: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntroDraft {
    pub channel: OutreachChannel,
    pub subject: String,
    pub body: String,
    pub updated_at: String,
}

/// One researched firm with its contacts and drafts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FundraisingFirm {
    pub id: FirmKey,
    pub name: String,
    pub website: String,
    pub location: String,
    pub stage_focus: String,
    pub thesis: String,
    pub fit: String,
    pub caveat: String,
    pub stage: FundraisingStage,
    pub preferred_channel: Option<OutreachChannel>,
    pub next_action: String,
    pub follow_up_on: Option<String>,
    pub suppression: ContactSuppression,
    pub verified_on: Option<String>,
    pub notes: String,
    pub sources: Vec<SourceLink>,
    pub contacts: Vec<InvestorContact>,
    pub drafts: Vec<IntroDraft>,
    pub created_at: String,
    pub updated_at: String,
}

impl FundraisingFirm {
    fn ensure_valid(&self) -> Result<(), StoreError> {
        let available: Vec<_> = self.contacts.iter().map(|c| c.channel).collect();
        let drafted: Vec<_> = self.drafts.iter().map(|d| d.channel).collect();
        check_stage(
            self.stage,
            &OutreachReadiness {
                suppression: &self.suppression,
                preferred: self.preferred_channel,
                available: &available,
                drafted: &drafted,
            },
        )
        .map_err(|v| StoreError::InvalidFundraising(format!("{}: {v}", self.id.as_str())))
    }

    fn put_draft(&mut self, input: DraftInput, now: &str) -> Result<(), StoreError> {
        if self.suppression.is_suppressed() {
            return Err(StoreError::InvalidFundraising(format!(
                "{}: cannot draft outreach to a do-not-contact firm",
                self.id.as_str()
            )));
        }
        let body = input.body.trim();
        if body.is_empty() {
            return Err(StoreError::InvalidFundraising(format!(
                "{}: {} draft body must not be empty",
                self.id.as_str(),
                input.channel
            )));
        }
        let draft = IntroDraft {
            channel: input.channel,
            subject: input.subject.trim().to_owned(),
            body: body.to_owned(),
            updated_at: now.to_owned(),
        };
        match self.drafts.iter_mut().find(|d| d.channel == input.channel) {
            Some(slot) => *slot = draft,
            None => self.drafts.push(draft),
        }
        Ok(())
    }
}

/// Counters for the Fundraising view. `follow_ups_due` counts contactable firms whose
/// follow-up date is on or before the caller-supplied day.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FundraisingSummary {
    pub total: usize,
    pub research: usize,
    pub shortlisted: usize,
    pub draft_ready: usize,
    pub contacted: usize,
    pub in_conversation: usize,
    pub passed: usize,
    pub do_not_contact: usize,
    pub follow_ups_due: usize,
    pub missing_channel: usize,
}

impl FundraisingSummary {
    pub fn compute(firms: &[FundraisingFirm], today: &str) -> Self {
        let mut s = Self {
            total: firms.len(),
            ..Self::default()
        };
        for firm in firms {
            *match firm.stage {
                FundraisingStage::Research => &mut s.research,
                FundraisingStage::Shortlisted => &mut s.shortlisted,
                FundraisingStage::DraftReady => &mut s.draft_ready,
                FundraisingStage::Contacted => &mut s.contacted,
                FundraisingStage::InConversation => &mut s.in_conversation,
                FundraisingStage::Passed => &mut s.passed,
            } += 1;
            let suppressed = firm.suppression.is_suppressed();
            s.do_not_contact += usize::from(suppressed);
            s.missing_channel += usize::from(firm.contacts.is_empty());
            let due = firm.follow_up_on.as_deref().is_some_and(|d| d <= today);
            s.follow_ups_due +=
                usize::from(due && !suppressed && firm.stage != FundraisingStage::Passed);
        }
        s
    }
}

/// Researched firm JSON accepted by `import_fundraising_json`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FirmImportFile {
    pub schema_version: u32,
    pub firms: Vec<FirmImport>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FirmImport {
    pub name: String,
    #[serde(default)]
    pub website: String,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub stage_focus: String,
    #[serde(default)]
    pub thesis: String,
    #[serde(default)]
    pub fit: String,
    #[serde(default)]
    pub caveat: String,
    #[serde(default)]
    pub verified_on: Option<String>,
    #[serde(default)]
    pub sources: Vec<SourceLink>,
    #[serde(default)]
    pub contacts: Vec<InvestorContact>,
    #[serde(default)]
    pub preferred_channel: Option<OutreachChannel>,
    #[serde(default)]
    pub drafts: Vec<DraftInput>,
    #[serde(default)]
    pub stage: Option<FundraisingStage>,
    #[serde(default)]
    pub next_action: String,
    #[serde(default)]
    pub follow_up_on: Option<String>,
    #[serde(default)]
    pub do_not_contact: Option<String>,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FundraisingImportReport {
    pub firms_in_file: usize,
    pub inserted: usize,
    pub updated: usize,
    /// Firms whose stored state already matched the import; nothing was written.
    pub unchanged: usize,
    pub contacts_added: usize,
    pub drafts_added: usize,
    pub drafts_kept: usize,
}

/// Operator edits to a firm. `None` leaves a field unchanged; `Some(None)` clears it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FundraisingFirmPatch {
    pub stage: Option<FundraisingStage>,
    pub preferred_channel: Option<Option<OutreachChannel>>,
    pub next_action: Option<String>,
    pub follow_up_on: Option<Option<String>>,
    pub do_not_contact: Option<Option<String>>,
    pub notes: Option<String>,
}

fn invalid(msg: impl Into<String>) -> StoreError {
    StoreError::InvalidFundraising(msg.into())
}

fn require_http_url(field: &str, raw: &str) -> Result<String, StoreError> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"));
    match rest {
        Some(host) if !host.is_empty() && !trimmed.contains(char::is_whitespace) => {
            Ok(trimmed.to_owned())
        }
        _ => Err(invalid(format!(
            "{field} must be an http(s) URL, got '{trimmed}'"
        ))),
    }
}

fn require_date(field: &str, raw: &str) -> Result<String, StoreError> {
    validate_iso_date(raw.trim()).map_err(|e| invalid(format!("{field}: {e}")))
}

fn optional_date(field: &str, raw: Option<&str>) -> Result<Option<String>, StoreError> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| require_date(field, s))
        .transpose()
}

fn normalize_contact(c: &InvestorContact) -> Result<InvestorContact, StoreError> {
    let name = c.name.trim();
    if name.is_empty() {
        return Err(invalid("contact name must not be empty"));
    }
    let route = c.route.trim();
    let route = match c.channel {
        OutreachChannel::Email => {
            let valid = route.split_once('@').is_some_and(|(local, domain)| {
                !local.is_empty() && domain.contains('.') && !domain.contains('@')
            }) && !route.contains(char::is_whitespace);
            if !valid {
                return Err(invalid(format!("{name}: invalid email route '{route}'")));
            }
            route.to_ascii_lowercase()
        }
        OutreachChannel::LinkedIn => {
            let url = require_http_url("linkedin route", route)?;
            let host = url
                .split_once("://")
                .map_or("", |(_, r)| r.split('/').next().unwrap_or_default())
                .to_ascii_lowercase();
            if host != "linkedin.com" && !host.ends_with(".linkedin.com") {
                return Err(invalid(format!(
                    "{name}: linkedin route must be a linkedin.com URL"
                )));
            }
            url
        }
        OutreachChannel::FirmForm => require_http_url("firm_form route", route)?,
    };
    Ok(InvestorContact {
        name: name.to_owned(),
        title: c.title.trim().to_owned(),
        channel: c.channel,
        route,
        source_url: require_http_url("contact source_url", &c.source_url)?,
        verified_on: require_date("contact verified_on", &c.verified_on)?,
    })
}

fn decode_firm(
    row: fundraising_firm::Model,
    contacts: Vec<InvestorContact>,
    drafts: Vec<IntroDraft>,
) -> Result<FundraisingFirm, StoreError> {
    Ok(FundraisingFirm {
        id: FirmKey::parse(&row.id)?,
        name: row.name,
        website: row.website,
        location: row.location,
        stage_focus: row.stage_focus,
        thesis: row.thesis,
        fit: row.fit,
        caveat: row.caveat,
        stage: FundraisingStage::parse(&row.stage)?,
        preferred_channel: row
            .preferred_channel
            .as_deref()
            .map(OutreachChannel::parse)
            .transpose()?,
        next_action: row.next_action,
        follow_up_on: row.follow_up_on,
        suppression: match row.do_not_contact_reason {
            Some(reason) => ContactSuppression::DoNotContact { reason },
            None => ContactSuppression::Contactable,
        },
        verified_on: row.verified_on,
        notes: row.notes,
        sources: serde_json::from_str(&row.sources_json)?,
        contacts,
        drafts,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

async fn load_firms<C: ConnectionTrait>(
    db: &C,
    only: Option<&FirmKey>,
) -> Result<Vec<FundraisingFirm>, StoreError> {
    let mut firms_q = fundraising_firm::Entity::find().order_by_asc(fundraising_firm::Column::Name);
    let mut contacts_q = fundraising_contact::Entity::find()
        .order_by_asc(fundraising_contact::Column::Name)
        .order_by_asc(fundraising_contact::Column::Channel);
    let mut drafts_q =
        fundraising_draft::Entity::find().order_by_asc(fundraising_draft::Column::Channel);
    if let Some(id) = only {
        firms_q = firms_q.filter(fundraising_firm::Column::Id.eq(id.as_str()));
        contacts_q = contacts_q.filter(fundraising_contact::Column::FirmId.eq(id.as_str()));
        drafts_q = drafts_q.filter(fundraising_draft::Column::FirmId.eq(id.as_str()));
    }

    let mut contacts: BTreeMap<String, Vec<InvestorContact>> = BTreeMap::new();
    for c in contacts_q.all(db).await? {
        contacts
            .entry(c.firm_id)
            .or_default()
            .push(InvestorContact {
                name: c.name,
                title: c.title,
                channel: OutreachChannel::parse(&c.channel)?,
                route: c.route,
                source_url: c.source_url,
                verified_on: c.verified_on,
            });
    }
    let mut drafts: BTreeMap<String, Vec<IntroDraft>> = BTreeMap::new();
    for d in drafts_q.all(db).await? {
        drafts.entry(d.firm_id).or_default().push(IntroDraft {
            channel: OutreachChannel::parse(&d.channel)?,
            subject: d.subject,
            body: d.body,
            updated_at: d.updated_at,
        });
    }

    firms_q
        .all(db)
        .await?
        .into_iter()
        .map(|row| {
            let c = contacts.remove(&row.id).unwrap_or_default();
            let d = drafts.remove(&row.id).unwrap_or_default();
            decode_firm(row, c, d)
        })
        .collect()
}

async fn write_firm<C: ConnectionTrait>(db: &C, firm: &FundraisingFirm) -> Result<(), StoreError> {
    let id = firm.id.as_str().to_owned();
    let row = fundraising_firm::ActiveModel {
        id: Set(id.clone()),
        name: Set(firm.name.clone()),
        website: Set(firm.website.clone()),
        location: Set(firm.location.clone()),
        stage_focus: Set(firm.stage_focus.clone()),
        thesis: Set(firm.thesis.clone()),
        fit: Set(firm.fit.clone()),
        caveat: Set(firm.caveat.clone()),
        stage: Set(firm.stage.as_str().to_owned()),
        preferred_channel: Set(firm.preferred_channel.map(|c| c.as_str().to_owned())),
        next_action: Set(firm.next_action.clone()),
        follow_up_on: Set(firm.follow_up_on.clone()),
        do_not_contact_reason: Set(match &firm.suppression {
            ContactSuppression::DoNotContact { reason } => Some(reason.clone()),
            ContactSuppression::Contactable => None,
        }),
        verified_on: Set(firm.verified_on.clone()),
        notes: Set(firm.notes.clone()),
        sources_json: Set(serde_json::to_string(&firm.sources)?),
        created_at: Set(firm.created_at.clone()),
        updated_at: Set(firm.updated_at.clone()),
    };
    fundraising_firm::Entity::insert(row)
        .on_conflict(
            OnConflict::column(fundraising_firm::Column::Id)
                .update_columns([
                    fundraising_firm::Column::Name,
                    fundraising_firm::Column::Website,
                    fundraising_firm::Column::Location,
                    fundraising_firm::Column::StageFocus,
                    fundraising_firm::Column::Thesis,
                    fundraising_firm::Column::Fit,
                    fundraising_firm::Column::Caveat,
                    fundraising_firm::Column::Stage,
                    fundraising_firm::Column::PreferredChannel,
                    fundraising_firm::Column::NextAction,
                    fundraising_firm::Column::FollowUpOn,
                    fundraising_firm::Column::DoNotContactReason,
                    fundraising_firm::Column::VerifiedOn,
                    fundraising_firm::Column::Notes,
                    fundraising_firm::Column::SourcesJson,
                    fundraising_firm::Column::UpdatedAt,
                ])
                .to_owned(),
        )
        .exec_without_returning(db)
        .await?;

    for c in &firm.contacts {
        fundraising_contact::Entity::insert(fundraising_contact::ActiveModel {
            firm_id: Set(id.clone()),
            channel: Set(c.channel.as_str().to_owned()),
            route: Set(c.route.clone()),
            name: Set(c.name.clone()),
            title: Set(c.title.clone()),
            source_url: Set(c.source_url.clone()),
            verified_on: Set(c.verified_on.clone()),
        })
        .on_conflict(
            OnConflict::columns([
                fundraising_contact::Column::FirmId,
                fundraising_contact::Column::Channel,
                fundraising_contact::Column::Route,
            ])
            .update_columns([
                fundraising_contact::Column::Name,
                fundraising_contact::Column::Title,
                fundraising_contact::Column::SourceUrl,
                fundraising_contact::Column::VerifiedOn,
            ])
            .to_owned(),
        )
        .exec_without_returning(db)
        .await?;
    }

    for d in &firm.drafts {
        fundraising_draft::Entity::insert(fundraising_draft::ActiveModel {
            firm_id: Set(id.clone()),
            channel: Set(d.channel.as_str().to_owned()),
            subject: Set(d.subject.clone()),
            body: Set(d.body.clone()),
            updated_at: Set(d.updated_at.clone()),
        })
        .on_conflict(
            OnConflict::columns([
                fundraising_draft::Column::FirmId,
                fundraising_draft::Column::Channel,
            ])
            .update_columns([
                fundraising_draft::Column::Subject,
                fundraising_draft::Column::Body,
                fundraising_draft::Column::UpdatedAt,
            ])
            .to_owned(),
        )
        .exec_without_returning(db)
        .await?;
    }
    Ok(())
}

/// Validated import entry before it meets stored state.
struct ParsedImport {
    key: FirmKey,
    entry: FirmImport,
    website: String,
    sources: Vec<SourceLink>,
    contacts: Vec<InvestorContact>,
    verified_on: Option<String>,
    follow_up_on: Option<String>,
}

fn parse_import_entry(entry: FirmImport) -> Result<ParsedImport, StoreError> {
    let name = entry.name.trim();
    if name.is_empty() {
        return Err(invalid("firm name must not be empty"));
    }
    let website = match entry.website.trim() {
        "" => String::new(),
        w => require_http_url("website", w)?,
    };
    let key = FirmKey::derive(name, &website)?;
    let sources = entry
        .sources
        .iter()
        .map(|s| {
            Ok(SourceLink {
                label: s.label.trim().to_owned(),
                url: require_http_url("source url", &s.url)?,
            })
        })
        .collect::<Result<Vec<_>, StoreError>>()?;
    let contacts = entry
        .contacts
        .iter()
        .map(normalize_contact)
        .collect::<Result<Vec<_>, _>>()?;
    let mut draft_channels = BTreeSet::new();
    if let Some(dup) = entry
        .drafts
        .iter()
        .find(|d| !draft_channels.insert(d.channel))
    {
        return Err(invalid(format!(
            "{}: more than one {} draft",
            key.as_str(),
            dup.channel
        )));
    }
    Ok(ParsedImport {
        verified_on: optional_date("verified_on", entry.verified_on.as_deref())?,
        follow_up_on: optional_date("follow_up_on", entry.follow_up_on.as_deref())?,
        key,
        website,
        sources,
        contacts,
        entry,
    })
}

/// Merges an import into stored state. Research fields refresh; operator-owned fields
/// (stage, next action, follow-up, notes, existing drafts) are kept; do-not-contact is sticky.
/// Returns `None` when the stored firm already matches, so a repeated import writes nothing.
fn merge_import(
    existing: Option<FundraisingFirm>,
    p: ParsedImport,
    now: &str,
    report: &mut FundraisingImportReport,
) -> Result<Option<FundraisingFirm>, StoreError> {
    let e = p.entry;
    let before = existing.clone();
    let mut firm = existing.unwrap_or_else(|| FundraisingFirm {
        id: p.key.clone(),
        name: String::new(),
        website: String::new(),
        location: String::new(),
        stage_focus: String::new(),
        thesis: String::new(),
        fit: String::new(),
        caveat: String::new(),
        stage: e.stage.unwrap_or(FundraisingStage::Research),
        preferred_channel: None,
        next_action: e.next_action.trim().to_owned(),
        follow_up_on: p.follow_up_on.clone(),
        suppression: ContactSuppression::Contactable,
        verified_on: None,
        notes: e.notes.trim().to_owned(),
        sources: Vec::new(),
        contacts: Vec::new(),
        drafts: Vec::new(),
        created_at: now.to_owned(),
        updated_at: now.to_owned(),
    });

    firm.name = e.name.trim().to_owned();
    firm.website = p.website;
    firm.location = e.location.trim().to_owned();
    firm.stage_focus = e.stage_focus.trim().to_owned();
    firm.thesis = e.thesis.trim().to_owned();
    firm.fit = e.fit.trim().to_owned();
    firm.caveat = e.caveat.trim().to_owned();
    firm.verified_on = p.verified_on.or(firm.verified_on);
    firm.updated_at = now.to_owned();

    let mut sources: BTreeSet<SourceLink> = firm.sources.drain(..).collect();
    sources.extend(p.sources);
    firm.sources = sources.into_iter().collect();

    for c in p.contacts {
        match firm
            .contacts
            .iter_mut()
            .find(|x| x.channel == c.channel && x.route == c.route)
        {
            Some(slot) => *slot = c,
            None => {
                firm.contacts.push(c);
                report.contacts_added += 1;
            }
        }
    }

    if let Some(reason) = e.do_not_contact.map(|r| r.trim().to_owned()) {
        firm.suppression = ContactSuppression::DoNotContact {
            reason: if reason.is_empty() {
                "do not contact".to_owned()
            } else {
                reason
            },
        };
    }
    if firm.preferred_channel.is_none() {
        firm.preferred_channel = e.preferred_channel;
    }
    for d in e.drafts {
        if firm.drafts.iter().any(|x| x.channel == d.channel) {
            report.drafts_kept += 1;
        } else {
            firm.put_draft(d, now)?;
            report.drafts_added += 1;
        }
    }
    firm.ensure_valid()?;
    match before {
        None => report.inserted += 1,
        Some(prev) => {
            let refreshed = FundraisingFirm {
                updated_at: prev.updated_at.clone(),
                ..firm.clone()
            };
            if refreshed == prev {
                report.unchanged += 1;
                return Ok(None);
            }
            report.updated += 1;
        }
    }
    Ok(Some(firm))
}

impl SqliteStore {
    /// Lists every firm with contacts and drafts, ordered by name.
    pub fn list_fundraising_firms(&self) -> Result<Vec<FundraisingFirm>, StoreError> {
        self.run(load_firms(&self.db, None))
    }

    pub fn get_fundraising_firm(&self, id: &str) -> Result<FundraisingFirm, StoreError> {
        let key = FirmKey::parse(id)?;
        self.run(load_firms(&self.db, Some(&key)))?
            .pop()
            .ok_or_else(|| StoreError::FundraisingFirmNotFound(id.to_owned()))
    }

    /// Imports researched firm JSON atomically. Firms are deduplicated by `FirmKey`
    /// (website host, else slugified name); a file naming one firm twice is rejected.
    pub fn import_fundraising_json(
        &mut self,
        raw_json: &str,
    ) -> Result<FundraisingImportReport, StoreError> {
        self.import_fundraising_file(serde_json::from_str(raw_json)?)
    }

    /// Imports a researched investor brief by mapping it onto the firm import.
    pub fn import_fundraising_brief_json(
        &mut self,
        raw_json: &str,
    ) -> Result<FundraisingImportReport, StoreError> {
        let brief: ResearchBrief = serde_json::from_str(raw_json)?;
        self.import_fundraising_file(brief.into_import()?)
    }

    fn import_fundraising_file(
        &mut self,
        file: FirmImportFile,
    ) -> Result<FundraisingImportReport, StoreError> {
        if file.schema_version != FUNDRAISING_IMPORT_SCHEMA_VERSION {
            return Err(invalid(format!(
                "unsupported schema_version {}; expected {FUNDRAISING_IMPORT_SCHEMA_VERSION}",
                file.schema_version
            )));
        }
        let mut report = FundraisingImportReport {
            firms_in_file: file.firms.len(),
            ..FundraisingImportReport::default()
        };
        let mut seen = BTreeSet::new();
        let parsed = file
            .firms
            .into_iter()
            .map(parse_import_entry)
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(dup) = parsed.iter().find(|p| !seen.insert(p.key.clone())) {
            return Err(invalid(format!(
                "firm '{}' appears more than once in the import",
                dup.key.as_str()
            )));
        }

        let now = now_iso_utc();
        self.run(async {
            let txn = self.db.begin().await?;
            for p in parsed {
                let existing = load_firms(&txn, Some(&p.key)).await?.pop();
                if let Some(firm) = merge_import(existing, p, &now, &mut report)? {
                    write_firm(&txn, &firm).await?;
                }
            }
            txn.commit().await?;
            Ok::<_, StoreError>(())
        })?;
        Ok(report)
    }

    /// Applies operator edits. The result must satisfy `check_stage`.
    pub fn update_fundraising_firm(
        &mut self,
        id: &str,
        patch: &FundraisingFirmPatch,
    ) -> Result<FundraisingFirm, StoreError> {
        let mut firm = self.get_fundraising_firm(id)?;
        if let Some(stage) = patch.stage {
            firm.stage = stage;
        }
        if let Some(channel) = patch.preferred_channel {
            firm.preferred_channel = channel;
        }
        if let Some(next) = &patch.next_action {
            next.trim().clone_into(&mut firm.next_action);
        }
        if let Some(follow_up) = &patch.follow_up_on {
            firm.follow_up_on = optional_date("follow_up_on", follow_up.as_deref())?;
        }
        if let Some(dnc) = &patch.do_not_contact {
            firm.suppression = match dnc.as_deref().map(str::trim) {
                None => ContactSuppression::Contactable,
                Some("") => return Err(invalid("do-not-contact reason must not be empty")),
                Some(reason) => ContactSuppression::DoNotContact {
                    reason: reason.to_owned(),
                },
            };
        }
        if let Some(notes) = &patch.notes {
            notes.trim().clone_into(&mut firm.notes);
        }
        firm.updated_at = now_iso_utc();
        firm.ensure_valid()?;
        self.run(write_firm(&self.db, &firm))?;
        Ok(firm)
    }

    /// Saves or replaces the unsent draft for one channel.
    pub fn save_fundraising_draft(
        &mut self,
        id: &str,
        input: DraftInput,
    ) -> Result<FundraisingFirm, StoreError> {
        let mut firm = self.get_fundraising_firm(id)?;
        let now = now_iso_utc();
        firm.put_draft(input, &now)?;
        firm.updated_at = now;
        firm.ensure_valid()?;
        self.run(write_firm(&self.db, &firm))?;
        Ok(firm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> String {
        serde_json::json!({
            "schema_version": 1,
            "firms": [
                {
                    "name": "Example Seed Partners",
                    "website": "https://www.example.com/",
                    "location": "Remote, US",
                    "stage_focus": "Pre-seed, seed",
                    "thesis": "Developer tools",
                    "fit": "Backs local-first developer tools",
                    "caveat": "Synthetic fixture",
                    "verified_on": "2026-12-15",
                    "sources": [{"label": "Team", "url": "https://example.com/team"}],
                    "contacts": [
                        {"name": "Avery Example", "title": "Partner", "channel": "email",
                         "route": "Avery.Partner@example.com", "source_url": "https://example.com/team",
                         "verified_on": "2026-12-15"},
                        {"name": "Avery Example", "title": "Partner", "channel": "linkedin",
                         "route": "https://www.linkedin.com/in/avery-example",
                         "source_url": "https://example.com/team", "verified_on": "2026-12-15"}
                    ],
                    "preferred_channel": "email",
                    "drafts": [
                        {"channel": "email", "subject": "Dabney.moe intro", "body": "Hello Avery"},
                        {"channel": "linkedin", "body": "Hi Avery"}
                    ],
                    "stage": "draft_ready",
                    "follow_up_on": "2026-12-20"
                },
                {"name": "Sample Ventures", "website": "https://sample.example.org",
                 "do_not_contact": "Asked not to be contacted"}
            ]
        })
        .to_string()
    }

    #[test]
    fn migration_creates_tables_and_import_round_trips() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        let report = store.import_fundraising_json(&fixture()).unwrap();
        assert_eq!(report.inserted, 2);
        assert_eq!(report.contacts_added, 2);
        assert_eq!(report.drafts_added, 2);

        let firm = store.get_fundraising_firm("example.com").unwrap();
        assert_eq!(firm.stage, FundraisingStage::DraftReady);
        assert_eq!(firm.preferred_channel, Some(OutreachChannel::Email));
        assert_eq!(firm.contacts[0].route, "avery.partner@example.com");
        assert_eq!(firm.drafts.len(), 2);
        assert_eq!(firm.sources.len(), 1);

        let summary =
            FundraisingSummary::compute(&store.list_fundraising_firms().unwrap(), "2026-12-20");
        assert_eq!(summary.total, 2);
        assert_eq!(summary.draft_ready, 1);
        assert_eq!(summary.do_not_contact, 1);
        assert_eq!(summary.follow_ups_due, 1);
        assert_eq!(summary.missing_channel, 1);
    }

    #[test]
    fn reimport_deduplicates_and_keeps_operator_edits() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        store.import_fundraising_json(&fixture()).unwrap();
        store
            .save_fundraising_draft(
                "example.com",
                DraftInput {
                    channel: OutreachChannel::Email,
                    subject: "Edited".into(),
                    body: "Edited body".into(),
                },
            )
            .unwrap();

        let before = store.list_fundraising_firms().unwrap();
        let again = store.import_fundraising_json(&fixture()).unwrap();
        assert_eq!(again.inserted, 0);
        assert_eq!(again.updated, 0);
        assert_eq!(again.unchanged, 2);
        assert_eq!(store.list_fundraising_firms().unwrap(), before);
        assert_eq!(again.contacts_added, 0);
        assert_eq!(again.drafts_kept, 2);

        let firms = store.list_fundraising_firms().unwrap();
        assert_eq!(firms.len(), 2);
        let firm = store.get_fundraising_firm("example.com").unwrap();
        assert_eq!(firm.contacts.len(), 2);
        assert_eq!(
            firm.drafts
                .iter()
                .find(|d| d.channel == OutreachChannel::Email)
                .unwrap()
                .body,
            "Edited body"
        );
    }

    #[test]
    fn duplicate_firm_in_one_file_is_rejected_atomically() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        let raw = serde_json::json!({
            "schema_version": 1,
            "firms": [
                {"name": "Example Seed", "website": "https://example.com"},
                {"name": "Example Seed Partners", "website": "http://www.example.com/about"}
            ]
        })
        .to_string();
        let err = store.import_fundraising_json(&raw).unwrap_err();
        assert!(err.to_string().contains("more than once"), "{err}");
        assert!(store.list_fundraising_firms().unwrap().is_empty());
    }

    #[test]
    fn suppression_blocks_outreach_and_drafts() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        store.import_fundraising_json(&fixture()).unwrap();
        let id = "sample.example.org";

        let shortlist = FundraisingFirmPatch {
            stage: Some(FundraisingStage::Shortlisted),
            ..FundraisingFirmPatch::default()
        };
        assert!(store.update_fundraising_firm(id, &shortlist).is_err());
        let draft = DraftInput {
            channel: OutreachChannel::Email,
            subject: String::new(),
            body: "Hi".into(),
        };
        assert!(store.save_fundraising_draft(id, draft).is_err());

        let suppress_active = FundraisingFirmPatch {
            do_not_contact: Some(Some("Declined".into())),
            ..FundraisingFirmPatch::default()
        };
        assert!(store
            .update_fundraising_firm("example.com", &suppress_active)
            .is_err());
        let suppress_and_pass = FundraisingFirmPatch {
            stage: Some(FundraisingStage::Passed),
            ..suppress_active
        };
        let firm = store
            .update_fundraising_firm("example.com", &suppress_and_pass)
            .unwrap();
        assert!(firm.suppression.is_suppressed());

        let reimport = store.import_fundraising_json(&fixture());
        assert!(
            reimport.is_ok(),
            "re-import must keep suppression: {reimport:?}"
        );
        assert!(store
            .get_fundraising_firm("example.com")
            .unwrap()
            .suppression
            .is_suppressed());
    }

    #[test]
    fn rejects_unsourced_or_malformed_routes() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        for contact in [
            serde_json::json!({"name": "A", "channel": "email", "route": "not-an-email",
                "source_url": "https://example.com", "verified_on": "2026-12-15"}),
            serde_json::json!({"name": "A", "channel": "linkedin", "route": "https://example.com/in/a",
                "source_url": "https://example.com", "verified_on": "2026-12-15"}),
            serde_json::json!({"name": "A", "channel": "email", "route": "a@example.com",
                "source_url": "", "verified_on": "2026-12-15"}),
            serde_json::json!({"name": "A", "channel": "email", "route": "a@example.com",
                "source_url": "https://example.com", "verified_on": "yesterday"}),
        ] {
            let raw = serde_json::json!({
                "schema_version": 1,
                "firms": [{"name": "Example", "contacts": [contact]}]
            })
            .to_string();
            assert!(store.import_fundraising_json(&raw).is_err(), "{raw}");
        }
        assert!(store.list_fundraising_firms().unwrap().is_empty());
    }

    #[test]
    fn public_exports_exclude_fundraising_data() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        store.import_fundraising_json(&fixture()).unwrap();
        let dir = std::env::temp_dir().join(format!(
            "hunt-fundraising-export-{}-{}",
            std::process::id(),
            now_iso_utc().replace(':', "")
        ));
        store
            .export_public_snapshot(&dir, 100, "Synthetic", "2026-12-15T00:00:00Z")
            .unwrap();
        for name in ["applications.json", "stats.json"] {
            let text = std::fs::read_to_string(dir.join(name)).unwrap();
            for needle in [
                "Example Seed",
                "avery",
                "Dabney.moe intro",
                "Sample Ventures",
            ] {
                assert!(
                    !text.to_lowercase().contains(&needle.to_lowercase()),
                    "{name} leaked {needle}"
                );
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
