#![forbid(unsafe_code)]

//! Pure inbound-message to opportunity matching shared by ledger reconciliation and the
//! read-only receipt report. A tie between equally good candidates is `Ambiguous`, never a
//! silent first-candidate pick.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use hunt_domain::{slugify_company, Opportunity};
use serde::{Deserialize, Serialize};

use crate::classifier::{ClassifiedMessage, RawInboundMessage};

/// Strongest evidence that tied a message to an opportunity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchBasis {
    /// Company matched; no role words in the message separate it from other roles.
    Company,
    /// Company matched and role words in the message picked this role.
    CompanyAndRole,
    /// The requisition ID in the message equals the opportunity's `req_id`.
    ReqId,
}

/// Result of matching one inbound message against candidate opportunities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpportunityMatch<'a> {
    Unique {
        opportunity: &'a Opportunity,
        basis: MatchBasis,
    },
    /// Two or more candidates scored identically; callers must not pick one.
    Ambiguous {
        candidates: Vec<&'a Opportunity>,
    },
    NoMatch,
}

impl<'a> OpportunityMatch<'a> {
    /// Candidates that share the best score (one for `Unique`, none for `NoMatch`).
    pub fn best_candidates(&self) -> Vec<&'a Opportunity> {
        match self {
            Self::Unique { opportunity, .. } => vec![*opportunity],
            Self::Ambiguous { candidates } => candidates.clone(),
            Self::NoMatch => Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Score {
    req_id: bool,
    role_tokens_matched: usize,
    /// Fewer unmatched role words ranks higher, so it is compared reversed.
    role_tokens_unmatched: std::cmp::Reverse<usize>,
}

/// Ranks `opportunities` for `raw` and returns the unique best candidate, every tied candidate,
/// or no match.
pub fn match_opportunity<'a>(
    opportunities: &'a [Opportunity],
    classified: &ClassifiedMessage,
    raw: &RawInboundMessage,
) -> OpportunityMatch<'a> {
    let text = format!("{} {} {}", raw.subject, raw.snippet, raw.body_text);
    let text_tokens = tokenize(&text);
    let text_set: BTreeSet<&str> = text_tokens.iter().map(String::as_str).collect();
    let req_hint = classified
        .req_id_hint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let by_req: Vec<&Opportunity> = req_hint
        .map(|hint| {
            opportunities
                .iter()
                .filter(|opp| {
                    !opp.req_id.is_empty() && opp.req_id.trim().eq_ignore_ascii_case(hint)
                })
                .collect()
        })
        .unwrap_or_default();

    let subject_tokens = tokenize(&raw.subject);
    let hint_tokens = classified.company_hint.as_deref().map(tokenize);
    let hint_slug = classified
        .company_hint
        .as_deref()
        .and_then(|hint| slugify_company(hint).ok());
    let sender_labels = sender_domain_labels(&raw.from_address);

    // Tier 1: the full company name (or the classifier's company hint) names the opportunity.
    let mut company_candidates: Vec<&Opportunity> = opportunities
        .iter()
        .filter(|opp| {
            let name = tokenize(&opp.company_name);
            hint_slug.as_ref() == Some(&opp.company_slug)
                || hint_tokens.as_ref().is_some_and(|hint| {
                    phrase_in(hint, &name)
                        || (phrase_in(&name, hint)
                            && hint.iter().any(|t| is_distinctive_company_token(t)))
                })
        })
        .collect();
    if company_candidates.is_empty() {
        company_candidates = opportunities
            .iter()
            .filter(|opp| {
                opp.company_name.trim().len() >= 3
                    && phrase_in(&text_tokens, &tokenize(&opp.company_name))
            })
            .collect();
    }
    // Tier 2: a distinctive company word ("PlayStation", "BRINC") appears in the company hint,
    // the subject or the sender's domain.
    if company_candidates.is_empty() {
        company_candidates = opportunities
            .iter()
            .filter(|opp| {
                distinctive_company_tokens(&opp.company_name).any(|token| {
                    hint_tokens
                        .as_ref()
                        .is_some_and(|hint| hint.contains(&token))
                        || subject_tokens.contains(&token)
                        || sender_labels.contains(&token)
                })
            })
            .collect();
    }

    let mut pool: Vec<&Opportunity> = by_req;
    for opp in company_candidates {
        if !pool.iter().any(|p| std::ptr::eq(*p, opp)) {
            pool.push(opp);
        }
    }

    let scored: Vec<(&Opportunity, Score)> = pool
        .into_iter()
        .map(|opp| {
            let req_id = req_hint.is_some_and(|hint| opp.req_id.trim().eq_ignore_ascii_case(hint));
            let (matched, unmatched) = role_overlap(opp, &text_set);
            // Title length only separates roles once the message names at least one role word.
            let unmatched = if matched == 0 { 0 } else { unmatched };
            (
                opp,
                Score {
                    req_id,
                    role_tokens_matched: matched,
                    role_tokens_unmatched: std::cmp::Reverse(unmatched),
                },
            )
        })
        .collect();

    let Some(best) = scored.iter().map(|(_, s)| *s).max() else {
        return OpportunityMatch::NoMatch;
    };
    let winners: Vec<&Opportunity> = scored
        .iter()
        .filter(|(_, s)| s.cmp(&best) == Ordering::Equal)
        .map(|(opp, _)| *opp)
        .collect();

    match winners.as_slice() {
        [only] => OpportunityMatch::Unique {
            opportunity: only,
            basis: if best.req_id {
                MatchBasis::ReqId
            } else if scored.len() > 1 && best.role_tokens_matched > 0 {
                MatchBasis::CompanyAndRole
            } else {
                MatchBasis::Company
            },
        },
        _ => OpportunityMatch::Ambiguous {
            candidates: winners,
        },
    }
}

/// Words that carry no role identity; they never separate two roles at one company.
const ROLE_STOPWORDS: &[&str] = &["and", "the", "for", "with", "of", "to", "in", "at"];

/// Counts role words found in the message. Words from the company name ("AI" in "Scale AI")
/// say nothing about which role the message is for, so they are left out.
fn role_overlap(opp: &Opportunity, text: &BTreeSet<&str>) -> (usize, usize) {
    let company: BTreeSet<String> = tokenize(&opp.company_name).into_iter().collect();
    let tokens: BTreeSet<String> = tokenize(&opp.role)
        .into_iter()
        .filter(|t| t.len() >= 2 && !ROLE_STOPWORDS.contains(&t.as_str()) && !company.contains(t))
        .collect();
    let matched = tokens.iter().filter(|t| text.contains(t.as_str())).count();
    (matched, tokens.len() - matched)
}

fn tokenize(raw: &str) -> Vec<String> {
    raw.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Company-name words that identify one employer on their own.
const GENERIC_COMPANY_TOKENS: &[&str] = &[
    "ai",
    "inc",
    "labs",
    "lab",
    "global",
    "group",
    "technologies",
    "technology",
    "systems",
    "industries",
    "company",
    "corp",
    "corporation",
    "the",
    "and",
    "of",
    "co",
    "llc",
    "health",
    "software",
    "data",
    "games",
    "studios",
    "robotics",
    "research",
    "capital",
    "network",
];

fn is_distinctive_company_token(token: &str) -> bool {
    token.len() >= 4 && !GENERIC_COMPANY_TOKENS.contains(&token)
}

fn distinctive_company_tokens(company_name: &str) -> impl Iterator<Item = String> {
    tokenize(company_name)
        .into_iter()
        .filter(|t| is_distinctive_company_token(t))
}

/// Registrable-domain labels of the sender, excluding ATS relays and generic mail hosts.
fn sender_domain_labels(from_address: &str) -> Vec<String> {
    let address = from_address
        .rsplit_once('<')
        .map_or(from_address, |(_, rest)| rest.trim_end_matches('>'));
    let Some((_, domain)) = address.trim().rsplit_once('@') else {
        return Vec::new();
    };
    let labels: Vec<String> = tokenize(domain);
    match labels.as_slice() {
        [.., name, _tld] => vec![name.clone()],
        _ => Vec::new(),
    }
}

fn phrase_in(haystack: &[String], needle: &[String]) -> bool {
    !needle.is_empty()
        && haystack.len() >= needle.len()
        && haystack.windows(needle.len()).any(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use hunt_domain::{
        ApplicationStatus, AtsPlatform, OpportunityId, OpportunityKind, RoleTrack, SubmittedVia,
    };

    use super::*;
    use crate::classifier::classify_inbound_message;

    pub(crate) fn opp(id: &str, company: &str, role: &str, req: &str) -> Opportunity {
        Opportunity {
            id: OpportunityId::parse(id).expect("id"),
            company_slug: slugify_company(company).expect("slug"),
            company_name: company.to_owned(),
            role: role.to_owned(),
            req_id: req.to_owned(),
            ats: AtsPlatform::Greenhouse,
            track: RoleTrack::RustAndSystems,
            kind: OpportunityKind::FullTime {
                level: None,
                compensation_range: None,
            },
            location: "Remote".to_owned(),
            remote_eligible: true,
            resume: String::new(),
            url: String::new(),
            wave: String::new(),
            status: ApplicationStatus::Submitted,
            applied_date: Some("2026-12-15".to_owned()),
            submitted_via: SubmittedVia::User1Click,
            notes: String::new(),
        }
    }

    fn receipt(subject: &str, body: &str) -> RawInboundMessage {
        RawInboundMessage {
            message_id: "gmail:candidate@example.test:m1".to_owned(),
            from_address: "no-reply@example.org".to_owned(),
            reply_to: None,
            subject: subject.to_owned(),
            snippet: String::new(),
            body_text: body.to_owned(),
            received_at: "2026-12-15T18:00:00Z".to_owned(),
            received_at_epoch: 1_797_357_600,
            headers: BTreeMap::new(),
        }
    }

    fn run<'a>(opps: &'a [Opportunity], raw: &RawInboundMessage) -> OpportunityMatch<'a> {
        match_opportunity(opps, &classify_inbound_message(raw), raw)
    }

    #[test]
    fn role_words_pick_one_role_at_a_company() {
        let opps = [
            opp("acme-1", "Acme Robotics", "Senior Backend Engineer", "1"),
            opp("acme-2", "Acme Robotics", "Senior Security Engineer", "2"),
        ];
        let raw = receipt(
            "Thank you for applying to Acme Robotics",
            "We received your application for Senior Security Engineer.",
        );
        assert!(matches!(
            run(&opps, &raw),
            OpportunityMatch::Unique { opportunity, basis: MatchBasis::CompanyAndRole }
                if opportunity.id.as_str() == "acme-2"
        ));
    }

    #[test]
    fn identical_scores_are_ambiguous_not_first_wins() {
        let opps = [
            opp("acme-1", "Acme Robotics", "Senior Backend Engineer", "1"),
            opp("acme-2", "Acme Robotics", "Senior Security Engineer", "2"),
        ];
        let raw = receipt(
            "Thank you for applying to Acme Robotics",
            "We received your application.",
        );
        match run(&opps, &raw) {
            OpportunityMatch::Ambiguous { candidates } => assert_eq!(candidates.len(), 2),
            other => panic!("expected ambiguous, got {other:?}"),
        }
    }

    #[test]
    fn shorter_titles_do_not_win_without_role_evidence() {
        let opps = [
            opp("acme-1", "Acme Robotics", "Engineer", "1"),
            opp("acme-2", "Acme Robotics", "Engineer II", "2"),
        ];
        let raw = receipt("Thank you for applying to Acme Robotics", "Received.");
        assert!(matches!(
            run(&opps, &raw),
            OpportunityMatch::Ambiguous { .. }
        ));
    }

    #[test]
    fn exact_role_beats_a_longer_title_and_req_id_beats_role() {
        let opps = [
            opp("acme-1", "Acme Robotics", "Software Engineer", "1"),
            opp(
                "acme-2",
                "Acme Robotics",
                "Software Engineer, Infrastructure",
                "R-77",
            ),
        ];
        let raw = receipt(
            "Thank you for applying to Acme Robotics",
            "Your application for Software Engineer was received.",
        );
        assert!(matches!(
            run(&opps, &raw),
            OpportunityMatch::Unique { opportunity, .. } if opportunity.id.as_str() == "acme-1"
        ));
        let with_req = receipt(
            "Thank you for applying to Acme Robotics",
            "Your application for Software Engineer was received. Req ID: R-77",
        );
        assert!(matches!(
            run(&opps, &with_req),
            OpportunityMatch::Unique { opportunity, basis: MatchBasis::ReqId }
                if opportunity.id.as_str() == "acme-2"
        ));
    }

    #[test]
    fn a_distinctive_company_word_in_the_subject_or_sender_matches() {
        let opps = [
            opp("sony-1", "Sony PlayStation", "Graphics Programmer", "1"),
            opp(
                "anduril-1",
                "Anduril Industries",
                "Robotics Software Engineer",
                "2",
            ),
            opp("anduril-2", "Anduril", "Reliability Engineer", "3"),
            opp("scale-1", "Scale AI", "Applied AI Engineer", "4"),
            opp("scale-2", "Scale AI", "Security Engineer", "5"),
        ];
        let sony = receipt("Thank you for applying to PlayStation Global", "Received.");
        assert!(matches!(
            run(&opps, &sony),
            OpportunityMatch::Unique { opportunity, .. } if opportunity.id.as_str() == "sony-1"
        ));
        let anduril = receipt(
            "Your Application to Anduril",
            "We received your application for the Senior Robotics Software Engineer role.",
        );
        assert!(matches!(
            run(&opps, &anduril),
            OpportunityMatch::Unique { opportunity, .. } if opportunity.id.as_str() == "anduril-1"
        ));
        // "AI" belongs to the company name, so it is not evidence for the Applied AI role.
        let scale = receipt("Thank you for applying to Scale AI", "Received.");
        assert!(matches!(
            run(&opps, &scale),
            OpportunityMatch::Ambiguous { .. }
        ));
    }

    #[test]
    fn company_names_match_whole_words_only() {
        let opps = [
            opp("ro-1", "Ro", "Engineer", "1"),
            opp("rogo-1", "Rogo", "Engineer", "2"),
        ];
        let raw = receipt("Thank you for applying to Rogo", "Application received.");
        assert!(matches!(
            run(&opps, &raw),
            OpportunityMatch::Unique { opportunity, basis: MatchBasis::Company }
                if opportunity.id.as_str() == "rogo-1"
        ));
        let none = receipt("Thank you for applying to Initech", "Application received.");
        assert_eq!(run(&opps, &none), OpportunityMatch::NoMatch);
    }
}
