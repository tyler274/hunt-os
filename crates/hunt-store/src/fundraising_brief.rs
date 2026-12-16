#![forbid(unsafe_code)]

//! Researched investor brief: one firm per entry, one preferred route and unsent drafts.
//! `ResearchBrief::into_import` maps it onto the `schema_version` 1 firm import so every
//! brief passes the same validation and merge rules as a direct import.

use hunt_domain::{FundraisingStage, OutreachChannel};
use serde::Deserialize;

use crate::fundraising::{
    DraftInput, FirmImport, FirmImportFile, InvestorContact, SourceLink,
    FUNDRAISING_IMPORT_SCHEMA_VERSION,
};
use crate::StoreError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BriefStatus {
    ResearchAndUnsentDrafts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BriefOutreachState {
    DraftUnsent,
}

/// Route the research names for a firm. `WarmIntro` has no direct route and no draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BriefChannel {
    Email,
    #[serde(rename = "linkedin")]
    LinkedIn,
    Form,
    WarmIntro,
}

impl BriefChannel {
    fn outreach(self) -> Option<OutreachChannel> {
        match self {
            Self::Email => Some(OutreachChannel::Email),
            Self::LinkedIn => Some(OutreachChannel::LinkedIn),
            Self::Form => Some(OutreachChannel::FirmForm),
            Self::WarmIntro => None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResearchBrief {
    pub campaign: String,
    pub company: String,
    pub product: String,
    pub verification_date: String,
    pub status: BriefStatus,
    pub sends: u32,
    pub rules: Vec<String>,
    pub sender_email: String,
    pub firms: Vec<BriefFirm>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BriefFirm {
    pub id: String,
    pub firm: String,
    pub official_url: String,
    pub hq: String,
    pub stage: String,
    pub thesis_fit: String,
    pub caveat: String,
    pub principal: BriefPrincipal,
    pub contact: BriefContact,
    pub missing_channel: Option<String>,
    pub sources: Vec<String>,
    pub verified_on: String,
    pub outreach_state: BriefOutreachState,
    pub do_not_contact: bool,
    pub suggested_follow_up_after_days: Option<u32>,
    pub drafts: BriefDrafts,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BriefPrincipal {
    pub name: String,
    pub title: String,
    pub profile_url: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BriefContact {
    pub preferred_channel: BriefChannel,
    pub route: String,
    pub route_source: String,
    pub kind: String,
    pub notes: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BriefDrafts {
    pub email: Option<BriefEmail>,
    pub linkedin_note: Option<String>,
    pub follow_up: Option<String>,
    pub founder_written_notes: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BriefEmail {
    pub subject: String,
    pub body: String,
}

fn invalid(msg: impl Into<String>) -> StoreError {
    StoreError::InvalidFundraising(msg.into())
}

/// A firm's website is its homepage. A deep link (a manual on a shared host, say) stays a
/// source so it cannot become the firm's deduplication key.
fn homepage(url: &str) -> Option<&str> {
    let rest = url.trim().split_once("://")?.1;
    let path = rest.split_once('/').map_or("", |(_, p)| p);
    path.is_empty().then_some(url.trim())
}

fn source(label: &str, url: &str) -> SourceLink {
    SourceLink {
        label: label.to_owned(),
        url: url.trim().to_owned(),
    }
}

impl ResearchBrief {
    /// Maps the brief onto the firm import. Only the preferred channel's draft is kept,
    /// so each firm carries exactly one route and one unsent introduction.
    pub fn into_import(self) -> Result<FirmImportFile, StoreError> {
        if self.sends != 0 {
            return Err(invalid(format!(
                "research brief records {} sends; only unsent briefs import",
                self.sends
            )));
        }
        let firms = self
            .firms
            .into_iter()
            .map(BriefFirm::into_import)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(FirmImportFile {
            schema_version: FUNDRAISING_IMPORT_SCHEMA_VERSION,
            firms,
        })
    }
}

impl BriefFirm {
    fn into_import(self) -> Result<FirmImport, StoreError> {
        let name = self.firm.trim().to_owned();
        let channel = if self.do_not_contact {
            None
        } else {
            self.contact.preferred_channel.outreach()
        };
        let website = homepage(&self.official_url).unwrap_or_default().to_owned();

        let mut sources = Vec::new();
        if website.is_empty() {
            sources.push(source("Official", &self.official_url));
        }
        sources.extend(self.sources.iter().map(|url| source("", url)));
        if !sources
            .iter()
            .any(|s| s.url == self.principal.profile_url.trim())
        {
            sources.push(source(
                &format!(
                    "{} ({})",
                    self.principal.name.trim(),
                    self.principal.title.trim()
                ),
                &self.principal.profile_url,
            ));
        }

        let contacts = channel
            .map(|channel| InvestorContact {
                name: self.principal.name.trim().to_owned(),
                title: self.principal.title.trim().to_owned(),
                channel,
                route: self.contact.route.trim().to_owned(),
                source_url: self.contact.route_source.trim().to_owned(),
                verified_on: self.verified_on.clone(),
            })
            .into_iter()
            .collect();

        let drafts = match channel {
            None => Vec::new(),
            Some(OutreachChannel::LinkedIn) => {
                let body = self.drafts.linkedin_note.clone().ok_or_else(|| {
                    invalid(format!(
                        "{name}: linkedin is preferred but has no linkedin_note"
                    ))
                })?;
                vec![DraftInput {
                    channel: OutreachChannel::LinkedIn,
                    subject: String::new(),
                    body,
                }]
            }
            Some(channel) => {
                let email = self.drafts.email.clone().ok_or_else(|| {
                    invalid(format!(
                        "{name}: {channel} is preferred but has no email draft"
                    ))
                })?;
                vec![DraftInput {
                    channel,
                    subject: email.subject,
                    body: email.body,
                }]
            }
        };

        let stage = match (self.do_not_contact, channel) {
            (true, _) => FundraisingStage::Research,
            (false, Some(_)) => FundraisingStage::DraftReady,
            (false, None) => FundraisingStage::Shortlisted,
        };
        let next_action = match (self.do_not_contact, channel) {
            (true, _) => String::new(),
            (false, Some(channel)) => {
                format!("Review the {channel} draft; send it yourself outside HuntOS")
            }
            (false, None) => "Ask a mutual contact for a warm introduction".to_owned(),
        };

        Ok(FirmImport {
            name,
            website,
            location: self.hq,
            stage_focus: self.stage,
            thesis: String::new(),
            fit: self.thesis_fit,
            caveat: self.caveat,
            verified_on: Some(self.verified_on),
            sources,
            contacts,
            preferred_channel: channel,
            drafts,
            stage: Some(stage),
            next_action,
            follow_up_on: None,
            do_not_contact: self
                .do_not_contact
                .then(|| "Marked do not contact in the research brief".to_owned()),
            notes: brief_notes(
                &self.contact,
                self.missing_channel.as_deref(),
                channel,
                &self.drafts,
                self.suggested_follow_up_after_days,
            ),
        })
    }
}

fn brief_notes(
    contact: &BriefContact,
    missing_channel: Option<&str>,
    channel: Option<OutreachChannel>,
    drafts: &BriefDrafts,
    follow_up_days: Option<u32>,
) -> String {
    let mut lines = Vec::new();
    if channel.is_none() && contact.preferred_channel == BriefChannel::WarmIntro {
        lines.push(format!("Warm introduction only: {}", contact.route.trim()));
    }
    lines.push(format!("Route: {}", contact.kind.trim()));
    lines.push(contact.notes.trim().to_owned());
    if let Some(missing) = missing_channel.map(str::trim).filter(|m| !m.is_empty()) {
        lines.push(format!("Not available: {missing}"));
    }
    if let (Some(_), Some(text)) = (channel, drafts.follow_up.as_deref()) {
        let when = follow_up_days.map_or_else(
            || "after a manual send".to_owned(),
            |d| format!("{d} days after a manual send"),
        );
        lines.push(format!("Follow-up draft ({when}): {}", text.trim()));
    }
    for note in drafts.founder_written_notes.iter().flatten() {
        lines.push(format!("Founder note: {}", note.trim()));
    }
    lines.retain(|l| !l.is_empty());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use crate::SqliteStore;
    use hunt_domain::{FundraisingStage, OutreachChannel};

    fn firm(id: &str, url: &str, channel: &str, route: &str, warm: bool) -> serde_json::Value {
        let drafts = if warm {
            serde_json::json!({"email": null, "linkedin_note": null, "follow_up": null,
                "founder_written_notes": ["Say something only you could know"]})
        } else {
            serde_json::json!({"email": {"subject": "Example intro", "body": "Hi Avery"},
                "linkedin_note": "Hi Avery, short note", "follow_up": "Following up",
                "founder_written_notes": null})
        };
        serde_json::json!({
            "id": id, "firm": format!("{id} Ventures"), "official_url": url,
            "hq": "Remote, US", "stage": "Pre-seed", "thesis_fit": "Developer tools",
            "caveat": "Synthetic fixture",
            "principal": {"name": "Avery Example", "title": "Partner",
                "profile_url": format!("{url}team")},
            "contact": {"preferred_channel": channel, "route": route,
                "route_source": format!("{url}team"), "kind": "Published route", "notes": ""},
            "missing_channel": if warm { None } else { Some("No form") }, "sources": [url], "verified_on": "2026-12-15",
            "outreach_state": "draft_unsent", "do_not_contact": false,
            "suggested_follow_up_after_days": if warm { None } else { Some(7) },
            "drafts": drafts
        })
    }

    fn brief() -> String {
        serde_json::json!({
            "campaign": "Synthetic pilot", "company": "Example Co", "product": "Example",
            "verification_date": "2026-12-15", "status": "research_and_unsent_drafts",
            "sends": 0, "rules": ["Unsent drafts only"], "sender_email": "founder@example.com",
            "firms": [
                firm("alpha", "https://alpha.example.com/", "email", "avery@example.com", false),
                firm("beta", "https://beta.example.com/", "linkedin",
                    "https://www.linkedin.com/in/avery-example", false),
                firm("gamma", "https://gamma.example.com/", "form",
                    "https://gamma.example.com/apply", false),
                firm("delta", "https://github.com/example/manual", "warm_intro",
                    "Warm introduction through a mutual contact", true)
            ]
        })
        .to_string()
    }

    #[test]
    fn brief_keeps_only_the_preferred_draft_and_warm_intros_stay_undrafted() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        let report = store.import_fundraising_brief_json(&brief()).unwrap();
        assert_eq!((report.inserted, report.drafts_added), (4, 3));

        let alpha = store.get_fundraising_firm("alpha.example.com").unwrap();
        assert_eq!(alpha.stage, FundraisingStage::DraftReady);
        assert_eq!(alpha.preferred_channel, Some(OutreachChannel::Email));
        assert_eq!(alpha.drafts.len(), 1);
        assert_eq!(alpha.drafts[0].subject, "Example intro");

        let beta = store.get_fundraising_firm("beta.example.com").unwrap();
        assert_eq!(beta.drafts.len(), 1);
        assert_eq!(beta.drafts[0].channel, OutreachChannel::LinkedIn);
        assert_eq!(beta.drafts[0].body, "Hi Avery, short note");

        let gamma = store.get_fundraising_firm("gamma.example.com").unwrap();
        assert_eq!(gamma.preferred_channel, Some(OutreachChannel::FirmForm));
        assert_eq!(gamma.contacts[0].route, "https://gamma.example.com/apply");

        let delta = store.get_fundraising_firm("delta-ventures").unwrap();
        assert_eq!(delta.stage, FundraisingStage::Shortlisted);
        assert_eq!(delta.preferred_channel, None);
        assert!(delta.drafts.is_empty() && delta.contacts.is_empty());
        assert!(
            delta.notes.contains("Warm introduction only"),
            "{}",
            delta.notes
        );
        assert!(delta
            .sources
            .iter()
            .any(|s| s.url == "https://github.com/example/manual"));

        let before = store.list_fundraising_firms().unwrap();
        let again = store.import_fundraising_brief_json(&brief()).unwrap();
        assert_eq!((again.inserted, again.updated, again.unchanged), (0, 0, 4));
        assert_eq!(store.list_fundraising_firms().unwrap(), before);
    }

    #[test]
    fn brief_with_recorded_sends_is_rejected() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        let raw = brief().replace("\"sends\":0", "\"sends\":1");
        assert!(store.import_fundraising_brief_json(&raw).is_err());
        assert!(store.list_fundraising_firms().unwrap().is_empty());
    }
}
