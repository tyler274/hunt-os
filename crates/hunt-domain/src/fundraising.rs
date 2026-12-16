#![forbid(unsafe_code)]

use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::ids::{slugify_company, DomainError};

/// Pipeline stage of a researched investment firm. No stage sends anything; `Contacted`
/// records outreach the operator performed outside HuntOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FundraisingStage {
    Research,
    Shortlisted,
    DraftReady,
    Contacted,
    InConversation,
    Passed,
}

impl FundraisingStage {
    pub const ALL: [Self; 6] = [
        Self::Research,
        Self::Shortlisted,
        Self::DraftReady,
        Self::Contacted,
        Self::InConversation,
        Self::Passed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Research => "research",
            Self::Shortlisted => "shortlisted",
            Self::DraftReady => "draft_ready",
            Self::Contacted => "contacted",
            Self::InConversation => "in_conversation",
            Self::Passed => "passed",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        Self::ALL
            .into_iter()
            .find(|s| s.as_str() == raw.trim())
            .ok_or_else(|| DomainError::UnknownEnumValue {
                kind: "FundraisingStage",
                value: raw.to_owned(),
            })
    }

    /// Stages that represent prepared or performed outreach.
    pub fn is_outreach(self) -> bool {
        matches!(
            self,
            Self::DraftReady | Self::Contacted | Self::InConversation
        )
    }
}

/// Professional channel for an introduction. Exactly one is preferred per firm so the
/// same investor is not approached twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutreachChannel {
    Email,
    #[serde(rename = "linkedin")]
    LinkedIn,
    FirmForm,
}

impl OutreachChannel {
    pub const ALL: [Self; 3] = [Self::Email, Self::LinkedIn, Self::FirmForm];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Email => "email",
            Self::LinkedIn => "linkedin",
            Self::FirmForm => "firm_form",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        Self::ALL
            .into_iter()
            .find(|c| c.as_str() == raw.trim())
            .ok_or_else(|| DomainError::UnknownEnumValue {
                kind: "OutreachChannel",
                value: raw.to_owned(),
            })
    }
}

impl fmt::Display for OutreachChannel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Whether a firm may receive outreach. `DoNotContact` blocks every outreach stage and draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ContactSuppression {
    Contactable,
    DoNotContact { reason: String },
}

impl ContactSuppression {
    pub fn is_suppressed(&self) -> bool {
        matches!(self, Self::DoNotContact { .. })
    }
}

/// Deduplication key for a firm: the website host without `www.`, or the slugified name
/// when no website is known.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct FirmKey(String);

impl FirmKey {
    pub fn derive(name: &str, website: &str) -> Result<Self, DomainError> {
        let host = website
            .trim()
            .split_once("://")
            .map_or(website.trim(), |(_, rest)| rest)
            .split(['/', '?', '#'])
            .next()
            .unwrap_or_default()
            .rsplit('@')
            .next()
            .unwrap_or_default()
            .split(':')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let host = host.strip_prefix("www.").unwrap_or(&host);
        if host.contains('.') {
            return Self::parse(host);
        }
        Ok(Self(slugify_company(name)?.as_str().to_owned()))
    }

    pub fn parse(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let trimmed = raw.as_ref().trim().to_ascii_lowercase();
        if trimmed.is_empty() {
            return Err(DomainError::EmptyIdentifier { kind: "FirmKey" });
        }
        if !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.'))
        {
            return Err(DomainError::InvalidIdentifierCharacter {
                kind: "FirmKey",
                value: trimmed,
            });
        }
        Ok(Self(trimmed))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for FirmKey {
    type Error = DomainError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl From<FirmKey> for String {
    fn from(value: FirmKey) -> Self {
        value.0
    }
}

/// Reasons a firm cannot enter a stage.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FundraisingViolation {
    #[error("firm is marked do-not-contact; only research or passed stages are allowed")]
    DoNotContact,
    #[error("preferred channel {channel} has no sourced contact route")]
    ChannelUnavailable { channel: OutreachChannel },
    #[error("stage {stage} requires a preferred outreach channel")]
    MissingPreferredChannel { stage: &'static str },
    #[error("stage {stage} requires an unsent {channel} draft for the preferred channel")]
    MissingDraft {
        stage: &'static str,
        channel: OutreachChannel,
    },
}

/// Outreach facts about one firm that decide which stages it may enter.
#[derive(Debug, Clone, Copy)]
pub struct OutreachReadiness<'a> {
    pub suppression: &'a ContactSuppression,
    pub preferred: Option<OutreachChannel>,
    /// Channels with at least one sourced contact route.
    pub available: &'a [OutreachChannel],
    /// Channels with a saved, unsent draft.
    pub drafted: &'a [OutreachChannel],
}

/// Single owning rule for whether a firm may sit in `stage`.
pub fn check_stage(
    stage: FundraisingStage,
    readiness: &OutreachReadiness<'_>,
) -> Result<(), FundraisingViolation> {
    let OutreachReadiness {
        suppression,
        preferred,
        available,
        drafted,
    } = *readiness;
    if suppression.is_suppressed()
        && !matches!(stage, FundraisingStage::Research | FundraisingStage::Passed)
    {
        return Err(FundraisingViolation::DoNotContact);
    }
    if let Some(channel) = preferred.filter(|c| !available.contains(c)) {
        return Err(FundraisingViolation::ChannelUnavailable { channel });
    }
    if !stage.is_outreach() {
        return Ok(());
    }
    let channel = preferred.ok_or(FundraisingViolation::MissingPreferredChannel {
        stage: stage.as_str(),
    })?;
    if !drafted.contains(&channel) {
        return Err(FundraisingViolation::MissingDraft {
            stage: stage.as_str(),
            channel,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firm_key_prefers_website_host_and_falls_back_to_name() {
        let a = FirmKey::derive("Example Ventures", "https://www.Example.vc/team?x=1").unwrap();
        let b = FirmKey::derive("Example Ventures LLC", "example.vc").unwrap();
        assert_eq!(a, b);
        assert_eq!(a.as_str(), "example.vc");
        assert_eq!(
            FirmKey::derive("Sample Seed Fund", "").unwrap().as_str(),
            "sample-seed-fund"
        );
        assert!(FirmKey::derive("", "").is_err());
    }

    const BOTH: [OutreachChannel; 2] = [OutreachChannel::Email, OutreachChannel::LinkedIn];

    fn readiness<'a>(
        suppression: &'a ContactSuppression,
        preferred: Option<OutreachChannel>,
        drafted: &'a [OutreachChannel],
    ) -> OutreachReadiness<'a> {
        OutreachReadiness {
            suppression,
            preferred,
            available: &BOTH,
            drafted,
        }
    }

    #[test]
    fn suppression_blocks_outreach_stages() {
        let dnc = ContactSuppression::DoNotContact {
            reason: "asked".into(),
        };
        let r = readiness(&dnc, Some(OutreachChannel::Email), &BOTH);
        assert_eq!(
            check_stage(FundraisingStage::Shortlisted, &r),
            Err(FundraisingViolation::DoNotContact)
        );
        assert!(check_stage(FundraisingStage::Passed, &r).is_ok());
    }

    #[test]
    fn outreach_stages_require_available_preferred_channel_draft() {
        let ok = ContactSuppression::Contactable;
        assert!(check_stage(FundraisingStage::Shortlisted, &readiness(&ok, None, &[])).is_ok());
        assert_eq!(
            check_stage(FundraisingStage::DraftReady, &readiness(&ok, None, &[])),
            Err(FundraisingViolation::MissingPreferredChannel {
                stage: "draft_ready"
            })
        );
        assert_eq!(
            check_stage(
                FundraisingStage::DraftReady,
                &readiness(
                    &ok,
                    Some(OutreachChannel::LinkedIn),
                    &[OutreachChannel::Email]
                )
            ),
            Err(FundraisingViolation::MissingDraft {
                stage: "draft_ready",
                channel: OutreachChannel::LinkedIn
            })
        );
        assert_eq!(
            check_stage(
                FundraisingStage::Research,
                &readiness(&ok, Some(OutreachChannel::FirmForm), &[])
            ),
            Err(FundraisingViolation::ChannelUnavailable {
                channel: OutreachChannel::FirmForm
            })
        );
        assert!(check_stage(
            FundraisingStage::Contacted,
            &readiness(&ok, Some(OutreachChannel::Email), &[OutreachChannel::Email])
        )
        .is_ok());
    }

    #[test]
    fn enums_round_trip_through_storage_strings() {
        for s in FundraisingStage::ALL {
            assert_eq!(FundraisingStage::parse(s.as_str()).unwrap(), s);
        }
        for c in OutreachChannel::ALL {
            assert_eq!(OutreachChannel::parse(c.as_str()).unwrap(), c);
        }
        assert_eq!(
            serde_json::to_string(&OutreachChannel::LinkedIn).unwrap(),
            "\"linkedin\""
        );
    }
}
