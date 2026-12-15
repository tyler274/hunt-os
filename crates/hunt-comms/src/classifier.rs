#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use hunt_domain::{CommunicationChannel, EmailEvent, RecruiterChannel};
use serde::{Deserialize, Serialize};

const LINKEDIN_DOMAIN: &str = "linkedin.com";
const LINKEDIN_HIT_REPLY_LOCAL: &str = "hit-reply";
const LINKEDIN_INMAIL_LOCAL: &str = "inmail-hit-reply";
const LINKEDIN_MESSAGES_LOCAL: &str = "messages-noreply";
const LINKEDIN_DIGEST_LOCAL: &str = "messaging-digest-noreply";
const AUTOMATED_BULK_LOCALS: &[&str] = &[
    "notifications-noreply",
    "jobalerts-noreply",
    "jobs-noreply",
    "jobs-listings",
    "newsletters-noreply",
    "editors-noreply",
    "messaging-digest-noreply",
    "digest-noreply",
    "newsletter",
    "marketing",
];
const CONSUMER_NOISE_LOCALS: &[&str] = &[
    "order-update",
    "ship-confirm",
    "shipment-tracking",
    "delivery",
    "billing",
    "receipts",
    "statements",
    "store-news",
];
const CONSUMER_NOISE_SUBJECT_PHRASES: &[&str] = &[
    "whole foods",
    "out for delivery",
    "has shipped",
    "package delivered",
    "order confirmation",
    "your order",
    "tracking number",
    "statement is now available",
    "receipt for your purchase",
];
const CONSUMER_NOISE_BODY_PHRASES: &[&str] = &[
    "out for delivery",
    "has shipped",
    "package delivered",
    "order confirmation",
    "tracking number",
    "statement is now available",
    "receipt for your purchase",
];
const GENERIC_ATS_RELAY_DOMAINS: &[&str] = &[
    "greenhouse.io",
    "greenhouse-mail.io",
    "ashbyhq.com",
    "lever.co",
    "workday.com",
    "myworkday.com",
    "myworkdayjobs.com",
    "icims.com",
    "smartrecruiters.com",
    "jobvite.com",
    "taleo.net",
    "successfactors.com",
    "bamboohr.com",
    "breezy.hr",
    "recruitee.com",
    "jazzhr.com",
    "rippling.com",
    "gem.com",
    "eightfold.ai",
    "phenom.com",
    "avature.net",
    "oraclecloud.com",
    "ultipro.com",
    "dayforce.com",
    "paylocity.com",
    "pinpointhq.com",
    "workablemail.com",
    "workable.com",
    "dover.io",
    "dover.com",
];
const GENERIC_NON_COMPANY_DOMAINS: &[&str] = &[
    "example.com",
    "example.org",
    "example.net",
    "example.test",
    "linkedin.com",
    "gmail.com",
    "googlemail.com",
    "outlook.com",
    "hotmail.com",
    "yahoo.com",
    "icloud.com",
    "proton.me",
    "protonmail.com",
    "sendgrid.net",
    "amazonses.com",
    "mailgun.org",
    "postmarkapp.com",
    "sparkpostmail.com",
];
const GENERIC_SUBDOMAIN_LABELS: &[&str] = &[
    "mail",
    "mg",
    "em",
    "e",
    "m",
    "us",
    "eu",
    "uk",
    "ap",
    "na",
    "noreply",
    "no-reply",
    "donotreply",
    "careers",
    "jobs",
    "recruiting",
    "talent",
    "apply",
    "hr",
    "notifications",
    "notify",
    "alerts",
    "updates",
    "info",
    "hello",
    "comms",
    "smtp",
    "bounce",
    "send",
    "email",
    "app",
    "go",
    "www",
];

/// Sanitized inbound message normalized from Gmail, IMAP, or LinkedIn notifications.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawInboundMessage {
    pub message_id: String,
    pub from_address: String,
    pub reply_to: Option<String>,
    pub subject: String,
    pub snippet: String,
    pub body_text: String,
    pub received_at: String,
    pub received_at_epoch: u64,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

/// Deterministic classification output for an inbound email or LinkedIn notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassifiedMessage {
    pub event: EmailEvent,
    pub channel: CommunicationChannel,
    pub company_hint: Option<String>,
    pub req_id_hint: Option<String>,
    pub reply_to_address: Option<String>,
    pub linkedin_thread_url: Option<String>,
    pub counterpart_label: String,
    pub is_recruiter_thread: bool,
    pub is_automated_bulk: bool,
}

/// Extracts a normalized lowercase `local@domain` email address from a raw `From` / `Reply-To` header.
pub fn extract_bare_email(raw: &str) -> String {
    let (local, domain) = split_email_parts(raw);
    if local.is_empty() || domain.is_empty() {
        String::new()
    } else {
        format!("{local}@{domain}")
    }
}

/// Returns `true` when `raw.from_address` matches one of the candidate's own synced email addresses.
pub fn is_self_sent_message(raw: &RawInboundMessage, self_addresses: &BTreeSet<String>) -> bool {
    if self_addresses.is_empty() {
        return false;
    }
    let from_email = extract_bare_email(&raw.from_address);
    if from_email.is_empty() {
        return false;
    }
    self_addresses.iter().any(|addr| {
        extract_bare_email(addr) == from_email || addr.trim().eq_ignore_ascii_case(&from_email)
    })
}

/// Classifies a sanitized inbound message into a typed `EmailEvent`, `CommunicationChannel`,
/// company/req hints, and recruiter-thread routing metadata.
pub fn classify_inbound_message(raw: &RawInboundMessage) -> ClassifiedMessage {
    let combined = format!("{} {} {}", raw.subject, raw.snippet, raw.body_text);
    let combined_lower = combined.to_ascii_lowercase();
    let subject_lower = raw.subject.to_ascii_lowercase();

    let (from_local, from_domain) = split_email_parts(&raw.from_address);
    let reply_addr = raw
        .reply_to
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            header_ci(&raw.headers, "reply-to")
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .map(str::to_owned);
    let (reply_local, reply_domain) = reply_addr
        .as_deref()
        .map(split_email_parts)
        .unwrap_or_default();

    let is_linkedin = is_domain(&from_domain, LINKEDIN_DOMAIN)
        || is_domain(&reply_domain, LINKEDIN_DOMAIN)
        || header_ci(&raw.headers, "x-linkedin-class").is_some();

    let channel = if is_linkedin {
        if from_local == LINKEDIN_INMAIL_LOCAL
            || reply_local == LINKEDIN_INMAIL_LOCAL
            || from_local == LINKEDIN_HIT_REPLY_LOCAL
            || reply_local == LINKEDIN_HIT_REPLY_LOCAL
            || subject_lower.contains("inmail")
            || subject_lower.starts_with("message replied:")
        {
            CommunicationChannel::LinkedInInMail
        } else if from_local == LINKEDIN_MESSAGES_LOCAL
            || from_local == LINKEDIN_DIGEST_LOCAL
            || subject_lower.contains("sent you a message")
            || subject_lower.contains("new message")
            || header_ci(&raw.headers, "x-linkedin-class")
                .is_some_and(|v| v.to_ascii_lowercase().contains("messaging"))
        {
            CommunicationChannel::LinkedInChat
        } else {
            CommunicationChannel::LinkedInInMail
        }
    } else {
        CommunicationChannel::Email
    };

    let req_id_hint = extract_req_id(&combined);
    let company_hint = extract_company_hint(raw, &from_domain);
    let linkedin_thread_url = extract_linkedin_thread_url(&combined);
    let counterpart_label = extract_counterpart_label(raw, &company_hint);

    let is_direct_linkedin_reply = is_linkedin
        && (from_local == LINKEDIN_HIT_REPLY_LOCAL
            || reply_local == LINKEDIN_HIT_REPLY_LOCAL
            || from_local == LINKEDIN_INMAIL_LOCAL
            || reply_local == LINKEDIN_INMAIL_LOCAL);

    let is_consumer_noise = !is_direct_linkedin_reply
        && is_consumer_order_or_shipping_noise(
            &from_local,
            &from_domain,
            &subject_lower,
            &combined_lower,
        );

    let is_digest_or_marketing = !is_direct_linkedin_reply
        && is_marketing_or_automated_digest(raw, &from_local, &subject_lower, &combined_lower);

    // 0. Consumer e-commerce, shipping, billing, and order notifications MUST NEVER reconcile
    //    against job applications (even from employers like amazon.com, apple.com, google.com),
    //    never extract order/delivery numbers as ATS verification codes, and never spawn threads.
    if is_consumer_noise {
        return ClassifiedMessage {
            event: EmailEvent::RecruiterOutreach {
                channel: RecruiterChannel::InternalRecruiter,
                summary: summary_text(raw),
            },
            channel,
            company_hint,
            req_id_hint,
            reply_to_address: reply_addr,
            linkedin_thread_url,
            counterpart_label,
            is_recruiter_thread: false,
            is_automated_bulk: true,
        };
    }

    // 1. Greenhouse / ATS 8-character alphanumeric verification code
    if let Some(code) = extract_verification_code(&combined, &combined_lower) {
        return ClassifiedMessage {
            event: EmailEvent::VerificationCode {
                code,
                received_at_epoch: raw.received_at_epoch,
            },
            channel,
            company_hint,
            req_id_hint,
            reply_to_address: reply_addr,
            linkedin_thread_url,
            counterpart_label,
            is_recruiter_thread: false,
            is_automated_bulk: false,
        };
    }

    // 2. Marketing newsletters, job-alert blasts, and automated LinkedIn impression digests
    if is_digest_or_marketing {
        let summary = if raw.snippet.trim().is_empty() {
            raw.subject.trim().to_owned()
        } else {
            raw.snippet.trim().to_owned()
        };
        return ClassifiedMessage {
            event: EmailEvent::RecruiterOutreach {
                channel: RecruiterChannel::InternalRecruiter,
                summary,
            },
            channel,
            company_hint,
            req_id_hint,
            reply_to_address: reply_addr,
            linkedin_thread_url,
            counterpart_label,
            is_recruiter_thread: false,
            is_automated_bulk: true,
        };
    }

    // 3. LinkedIn InMail / Chat recruiter outreach
    if is_linkedin {
        let summary = if raw.snippet.trim().is_empty() {
            raw.subject.trim().to_owned()
        } else {
            raw.snippet.trim().to_owned()
        };
        let rec_channel =
            if combined_lower.contains("agency") || combined_lower.contains("search firm") {
                RecruiterChannel::AgencyOutreach
            } else {
                RecruiterChannel::InternalRecruiter
            };
        return ClassifiedMessage {
            event: EmailEvent::RecruiterOutreach {
                channel: rec_channel,
                summary,
            },
            channel,
            company_hint,
            req_id_hint,
            reply_to_address: reply_addr.or_else(|| Some(raw.from_address.trim().to_owned())),
            linkedin_thread_url,
            counterpart_label,
            is_recruiter_thread: true,
            is_automated_bulk: false,
        };
    }

    // 4. Interview invites (Ashby scheduler, Zoom, Calendly, Meet, recruiter/technical screen)
    if is_interview_invite(&combined_lower) {
        let stage = infer_interview_stage(&combined_lower);
        return ClassifiedMessage {
            event: EmailEvent::InterviewInvite {
                stage,
                scheduled_at: None,
            },
            channel,
            company_hint,
            req_id_hint,
            reply_to_address: reply_addr,
            linkedin_thread_url,
            counterpart_label,
            is_recruiter_thread: true,
            is_automated_bulk: false,
        };
    }

    // 4b. Actionable contract / offer invitations (e.g. B2B contract platform invite or offer)
    if is_actionable_contract_or_offer(&combined_lower) {
        let rec_channel =
            if combined_lower.contains("agency") || combined_lower.contains("search firm") {
                RecruiterChannel::AgencyOutreach
            } else {
                RecruiterChannel::InternalRecruiter
            };
        let summary = summary_text(raw);
        return ClassifiedMessage {
            event: EmailEvent::RecruiterOutreach {
                channel: rec_channel,
                summary,
            },
            channel,
            company_hint,
            req_id_hint,
            reply_to_address: reply_addr.or_else(|| Some(raw.from_address.trim().to_owned())),
            linkedin_thread_url,
            counterpart_label,
            is_recruiter_thread: true,
            is_automated_bulk: false,
        };
    }

    // 5. Assessments / Take-homes
    if is_assessment(&combined_lower) {
        let provider = infer_assessment_provider(&combined_lower);
        return ClassifiedMessage {
            event: EmailEvent::Assessment {
                provider,
                due_date: None,
            },
            channel,
            company_hint,
            req_id_hint,
            reply_to_address: reply_addr,
            linkedin_thread_url,
            counterpart_label,
            is_recruiter_thread: false,
            is_automated_bulk: false,
        };
    }

    // 6. Workday requisition closure
    if is_req_closed(&combined_lower) {
        return ClassifiedMessage {
            event: EmailEvent::ReqClosed,
            channel,
            company_hint,
            req_id_hint,
            reply_to_address: reply_addr,
            linkedin_thread_url,
            counterpart_label,
            is_recruiter_thread: false,
            is_automated_bulk: false,
        };
    }

    // 7. Rejections
    if is_rejection(&combined_lower) {
        return ClassifiedMessage {
            event: EmailEvent::Rejection {
                reason: Some(raw.subject.trim().to_owned()),
            },
            channel,
            company_hint,
            req_id_hint,
            reply_to_address: reply_addr,
            linkedin_thread_url,
            counterpart_label,
            is_recruiter_thread: false,
            is_automated_bulk: false,
        };
    }

    // 8. ATS Submission Receipts
    if is_submission_receipt(&combined_lower) {
        return ClassifiedMessage {
            event: EmailEvent::SubmissionReceipt {
                confirmation_id: req_id_hint.clone(),
            },
            channel,
            company_hint,
            req_id_hint,
            reply_to_address: reply_addr,
            linkedin_thread_url,
            counterpart_label,
            is_recruiter_thread: false,
            is_automated_bulk: false,
        };
    }

    // 8b. Automated no-reply / unreplyable ATS relay messages MUST NEVER spawn recruiter threads.
    let automated_noreply = is_automated_noreply_sender(&from_local, &reply_local, &raw.headers)
        || is_unreplyable_ats_relay(&from_domain, &reply_local);
    if automated_noreply {
        if !is_security_code_email(&combined_lower) && is_application_status_notice(&combined_lower)
        {
            return ClassifiedMessage {
                event: EmailEvent::SubmissionReceipt {
                    confirmation_id: req_id_hint.clone(),
                },
                channel,
                company_hint,
                req_id_hint,
                reply_to_address: reply_addr,
                linkedin_thread_url,
                counterpart_label,
                is_recruiter_thread: false,
                is_automated_bulk: false,
            };
        }
        return ClassifiedMessage {
            event: EmailEvent::RecruiterOutreach {
                channel: RecruiterChannel::InternalRecruiter,
                summary: summary_text(raw),
            },
            channel,
            company_hint,
            req_id_hint,
            reply_to_address: reply_addr,
            linkedin_thread_url,
            counterpart_label,
            is_recruiter_thread: false,
            is_automated_bulk: false,
        };
    }

    // 9. Default: conversational recruiter outreach thread over email (replyable human sender)
    let rec_channel = if combined_lower.contains("agency") || combined_lower.contains("search firm")
    {
        RecruiterChannel::AgencyOutreach
    } else if combined_lower.contains("referral") {
        RecruiterChannel::EmployeeReferral
    } else {
        RecruiterChannel::InternalRecruiter
    };
    let summary = summary_text(raw);
    ClassifiedMessage {
        event: EmailEvent::RecruiterOutreach {
            channel: rec_channel,
            summary,
        },
        channel,
        company_hint,
        req_id_hint,
        reply_to_address: reply_addr.or_else(|| Some(raw.from_address.trim().to_owned())),
        linkedin_thread_url,
        counterpart_label,
        is_recruiter_thread: true,
        is_automated_bulk: false,
    }
}

fn summary_text(raw: &RawInboundMessage) -> String {
    if raw.snippet.trim().is_empty() {
        raw.subject.trim().to_owned()
    } else {
        raw.snippet.trim().to_owned()
    }
}

fn is_noreply_local(local: &str) -> bool {
    let l = local.trim();
    if l.is_empty() {
        return false;
    }
    const EXACT: &[&str] = &[
        "no-reply",
        "noreply",
        "do-not-reply",
        "donotreply",
        "no_reply",
        "do_not_reply",
        "auto-reply",
        "autoreply",
        "automated",
        "mailer-daemon",
        "postmaster",
        "bounce",
        "bounces",
    ];
    if EXACT.contains(&l) {
        return true;
    }
    const PREFIXES: &[&str] = &[
        "no-reply",
        "noreply",
        "do-not-reply",
        "donotreply",
        "no_reply",
        "do_not_reply",
    ];
    if PREFIXES.iter().any(|p| l.starts_with(p)) {
        return true;
    }
    const SUFFIXES: &[&str] = &[
        "-noreply",
        "-no-reply",
        "_noreply",
        "_no-reply",
        ".noreply",
        ".no-reply",
        "-donotreply",
        "-do-not-reply",
        "_donotreply",
        "_do_not_reply",
    ];
    SUFFIXES.iter().any(|s| l.ends_with(s))
}

fn is_automated_noreply_sender(
    from_local: &str,
    reply_local: &str,
    headers: &BTreeMap<String, String>,
) -> bool {
    if !reply_local.is_empty() && !is_noreply_local(reply_local) {
        return false;
    }
    if is_noreply_local(from_local) {
        return true;
    }
    header_ci(headers, "auto-submitted").is_some_and(|v| {
        let lower = v.trim().to_ascii_lowercase();
        lower == "auto-generated" || lower == "auto-replied"
    })
}

fn is_generic_ats_relay_domain(domain: &str) -> bool {
    !domain.is_empty()
        && GENERIC_ATS_RELAY_DOMAINS
            .iter()
            .any(|g| is_domain(domain, g))
}

fn is_unreplyable_ats_relay(from_domain: &str, reply_local: &str) -> bool {
    is_generic_ats_relay_domain(from_domain)
        && (reply_local.is_empty() || is_noreply_local(reply_local))
}

fn is_consumer_noise_local(from_local: &str) -> bool {
    let base_local = from_local.split('+').next().unwrap_or(from_local).trim();
    !base_local.is_empty() && CONSUMER_NOISE_LOCALS.contains(&base_local)
}

fn is_recruiting_domain(from_domain: &str) -> bool {
    is_generic_ats_relay_domain(from_domain)
        || from_domain.ends_with(".jobs")
        || from_domain.starts_with("jobs.")
        || from_domain.starts_with("careers.")
        || from_domain.starts_with("recruiting.")
        || from_domain.starts_with("talent.")
}

fn is_recruiting_subject(subject_lower: &str) -> bool {
    subject_lower.contains("application")
        || subject_lower.contains("applying")
        || subject_lower.contains("interview")
        || subject_lower.contains("opportunity")
        || subject_lower.contains("recruiter")
        || subject_lower.contains("recruiting")
        || subject_lower.contains("candidate")
        || subject_lower.contains("job offer")
        || subject_lower.contains("assessment")
}

fn is_consumer_order_or_shipping_noise(
    from_local: &str,
    from_domain: &str,
    subject_lower: &str,
    combined_lower: &str,
) -> bool {
    if is_consumer_noise_local(from_local) {
        return true;
    }

    if is_recruiting_domain(from_domain) || is_recruiting_subject(subject_lower) {
        return false;
    }

    if CONSUMER_NOISE_SUBJECT_PHRASES
        .iter()
        .any(|phrase| subject_lower.contains(phrase))
    {
        return true;
    }

    CONSUMER_NOISE_BODY_PHRASES
        .iter()
        .any(|phrase| combined_lower.contains(phrase))
}

fn is_marketing_or_automated_digest(
    raw: &RawInboundMessage,
    from_local: &str,
    subject_lower: &str,
    combined_lower: &str,
) -> bool {
    if header_ci(&raw.headers, "list-unsubscribe").is_some_and(|v| !v.trim().is_empty()) {
        return true;
    }

    if header_ci(&raw.headers, "precedence").is_some_and(|v| {
        let lower = v.trim().to_ascii_lowercase();
        lower == "bulk" || lower == "list"
    }) {
        return true;
    }

    if AUTOMATED_BULK_LOCALS.contains(&from_local) {
        return true;
    }

    const DIGEST_PHRASES: &[&str] = &[
        "tech recap",
        "weekly roundup",
        "daily roundup",
        "roundup",
        "daily digest",
        "weekly digest",
        "newsletter",
        "who viewed your profile",
        "new jobs match",
        "jobs you may be interested in",
        "job alert",
    ];
    if DIGEST_PHRASES
        .iter()
        .any(|phrase| subject_lower.contains(phrase) || combined_lower.contains(phrase))
    {
        return true;
    }

    if (subject_lower.contains("posts got") || combined_lower.contains("posts got"))
        && combined_lower.contains("impressions")
    {
        return true;
    }

    false
}

fn split_email_parts(raw: &str) -> (String, String) {
    let trimmed = raw.trim();
    let candidate = if let (Some(start), Some(end)) = (trimmed.find('<'), trimmed.rfind('>')) {
        if start < end {
            &trimmed[start + 1..end]
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    match candidate.split_once('@') {
        Some((local, domain)) => (
            local.trim().to_ascii_lowercase(),
            domain.trim().to_ascii_lowercase(),
        ),
        None => (candidate.to_ascii_lowercase(), String::new()),
    }
}

fn is_domain(domain: &str, target: &str) -> bool {
    domain == target || domain.ends_with(&format!(".{target}"))
}

fn header_ci<'a>(headers: &'a BTreeMap<String, String>, name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn is_security_code_email(combined_lower: &str) -> bool {
    combined_lower.contains("security code")
        || combined_lower.contains("verification code")
        || combined_lower.contains("one-time code")
        || combined_lower.contains("one-time passcode")
        || combined_lower.contains("enter the code")
        || combined_lower.contains("copy and paste this code")
        || combined_lower.contains("confirm your application")
}

fn extract_verification_code(combined: &str, combined_lower: &str) -> Option<String> {
    if !is_security_code_email(combined_lower) {
        return None;
    }

    // Pass 1: Greenhouse standard 8-character mixed alphanumeric code (e.g. A7K9P2M4).
    for token in combined.split_whitespace() {
        let cleaned = token.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        if cleaned.len() == 8
            && cleaned.bytes().all(|b| b.is_ascii_alphanumeric())
            && cleaned.bytes().any(|b| b.is_ascii_alphabetic())
            && cleaned.bytes().any(|b| b.is_ascii_digit())
        {
            return Some(cleaned.to_owned());
        }
    }

    // Pass 2: 6-to-8 digit numeric security/verification code (e.g. 482910 or 84729104).
    for token in combined.split_whitespace() {
        let cleaned = token.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        if (6..=8).contains(&cleaned.len()) && cleaned.bytes().all(|b| b.is_ascii_digit()) {
            return Some(cleaned.to_owned());
        }
    }

    // Pass 3: 6-to-8 character uppercase/mixed-case alphanumeric code immediately following a cue.
    const CODE_CUES: &[&str] = &["code:", "code is:", "code is", "paste this code:"];
    for cue in CODE_CUES {
        if let Some(pos) = find_ascii_ci(combined, cue) {
            let after = combined[pos + cue.len()..].trim_start();
            if let Some(tok) = after.split_whitespace().next() {
                let cleaned = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric());
                if (6..=8).contains(&cleaned.len())
                    && cleaned.bytes().all(|b| b.is_ascii_alphanumeric())
                    && cleaned
                        .bytes()
                        .any(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
                {
                    return Some(cleaned.to_owned());
                }
            }
        }
    }

    None
}

fn is_interview_invite(lower: &str) -> bool {
    lower.contains("you.ashbyhq.com")
        || lower.contains("calendly.com")
        || lower.contains("zoom.us")
        || lower.contains("meet.google.com")
        || lower.contains("interview invitation")
        || lower.contains("invitation to interview")
        || lower.contains("invite you to interview")
        || lower.contains("invited to interview")
        || lower.contains("schedule your interview")
        || lower.contains("complete your ai interview")
        || lower.contains("ai interview invitation")
        || lower.contains("recruiter screen")
        || lower.contains("technical screen")
        || lower.contains("book a time for your interview")
}

fn is_actionable_contract_or_offer(lower: &str) -> bool {
    lower.contains("contract invitation")
        || lower.contains("contract opportunity")
        || lower.contains("freelance opportunity")
        || lower.contains("consulting engagement")
        || lower.contains("statement of work")
        || lower.contains("offer letter")
        || lower.contains("formal offer")
        || lower.contains("pleased to offer you")
        || lower.contains("extend an offer")
}

fn infer_interview_stage(lower: &str) -> String {
    if lower.contains("technical screen") {
        "Technical Screen".to_owned()
    } else if lower.contains("onsite") || lower.contains("virtual loop") {
        "Onsite Loop".to_owned()
    } else if lower.contains("hiring manager") {
        "Hiring Manager Screen".to_owned()
    } else {
        "Recruiter Screen".to_owned()
    }
}

fn is_assessment(lower: &str) -> bool {
    lower.contains("hackerrank")
        || lower.contains("codesignal")
        || lower.contains("codility")
        || lower.contains("take-home")
        || lower.contains("coding assessment")
        || lower.contains("technical assessment")
}

fn infer_assessment_provider(lower: &str) -> String {
    if lower.contains("codesignal") {
        "CodeSignal".to_owned()
    } else if lower.contains("hackerrank") {
        "HackerRank".to_owned()
    } else if lower.contains("codility") {
        "Codility".to_owned()
    } else {
        "Take-Home".to_owned()
    }
}

fn is_req_closed(lower: &str) -> bool {
    lower.contains("requisition has been closed")
        || lower.contains("requisition closed")
        || lower.contains("position has been closed")
        || lower.contains("no longer accepting applications")
        || lower.contains("role has been closed")
}

fn is_rejection(lower: &str) -> bool {
    lower.contains("not moving forward")
        || lower.contains("will not be moving forward")
        || lower.contains("won't be moving forward")
        || lower.contains("not selected to move forward")
        || lower.contains("not be advancing your application")
        || lower.contains("decided not to proceed")
        || lower.contains("unable to move forward")
        || lower.contains("decided to move forward with other candidates")
        || lower.contains("pursue other candidates")
        || lower.contains("unfortunately, we will not")
        || lower.contains("unable to offer you")
        || lower.contains("position has been filled")
}

fn is_submission_receipt(lower: &str) -> bool {
    lower.contains("thank you for applying")
        || lower.contains("thanks for applying")
        || lower.contains("thank you for your application")
        || lower.contains("thanks for your application")
        || lower.contains("thank you for submitting your application")
        || lower.contains("thanks for submitting your application")
        || lower.contains("thank you for your interest in")
        || lower.contains("thanks for your interest in")
        || lower.contains("application received")
        || lower.contains("we received your application")
        || lower.contains("we have received your application")
        || lower.contains("we've received your application")
        || lower.contains("application has been received")
        || lower.contains("your application has been received")
        || lower.contains("application has been submitted")
        || lower.contains("application was submitted")
        || lower.contains("application submitted")
        || lower.contains("application confirmation")
        || lower.contains("confirming receipt of your application")
        || lower.contains("successfully submitted your application")
        || lower.contains("received your submission")
        || lower.contains("we've got your application")
        || lower.contains("we got your application")
}

fn is_application_status_notice(lower: &str) -> bool {
    lower.contains("your application")
        || lower.contains("application for ")
        || lower.contains("application to ")
        || lower.contains("applying to ")
        || lower.contains("applying for ")
        || lower.contains("candidate portal")
}

fn extract_req_id(text: &str) -> Option<String> {
    for token in text.split_whitespace() {
        let cleaned =
            token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_');
        if cleaned.len() >= 6 && cleaned.len() <= 36 {
            let upper = cleaned.to_ascii_uppercase();
            if (upper.starts_with("JR") && upper[2..].bytes().all(|b| b.is_ascii_digit()))
                || (upper.starts_with("REQ-") && upper.len() >= 6)
                || (upper.starts_with("R-") && upper[2..].bytes().all(|b| b.is_ascii_digit()))
            {
                return Some(cleaned.to_owned());
            }
        }
    }
    let markers = ["Req ID:", "Requisition ID:", "Job ID:", "Position ID:"];
    for marker in markers {
        if let Some(pos) = text.find(marker) {
            let after = text[pos + marker.len()..].trim_start();
            if let Some(tok) = after.split_whitespace().next() {
                let cleaned =
                    tok.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_');
                if cleaned.len() >= 3 {
                    return Some(cleaned.to_owned());
                }
            }
        }
    }
    None
}

fn extract_company_hint(raw: &RawInboundMessage, from_domain: &str) -> Option<String> {
    if let Some(hdr) = header_ci(&raw.headers, "x-hunt-company") {
        let trimmed = hdr.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }

    for marker in [
        " at ",
        " with ",
        " from ",
        " applying to ",
        " application to ",
        " interest in ",
    ] {
        if let Some(pos) = find_ascii_ci(&raw.subject, marker) {
            let rest = raw.subject[pos + marker.len()..].trim();
            let before_sep = rest.split(" - ").next().unwrap_or(rest);
            let candidate = before_sep
                .split(['—', '|', ':', '(', '!', '?', ';'])
                .next()
                .unwrap_or("")
                .trim()
                .trim_end_matches(['.', ',', '!']);
            if is_plausible_company_hint(candidate) {
                return Some(candidate.to_owned());
            }
        }
    }

    let is_generic_domain = is_generic_ats_relay_domain(from_domain)
        || GENERIC_NON_COMPANY_DOMAINS
            .iter()
            .any(|g| is_domain(from_domain, g));

    if !from_domain.is_empty() && !is_generic_domain {
        if let Some(label) = extract_company_label_from_domain(from_domain) {
            return Some(label);
        }
    }

    // For generic ATS relays (e.g. Ashby/Greenhouse no-reply addresses with a company display
    // name), fall back to a non-generic display name instead of inventing `mail` or `us`.
    if is_generic_ats_relay_domain(from_domain) {
        if let Some(from_display) = extract_company_from_display_name(&raw.from_address) {
            return Some(from_display);
        }
    }

    None
}

fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return None;
    }
    h.windows(n.len())
        .position(|w| w.eq_ignore_ascii_case(n))
        .filter(|&idx| haystack.is_char_boundary(idx) && haystack.is_char_boundary(idx + n.len()))
}

fn is_plausible_company_hint(candidate: &str) -> bool {
    if candidate.len() < 2 || candidate.len() > 48 {
        return false;
    }
    let lower = candidate.to_ascii_lowercase();
    const INVALID_PREFIXES: &[&str] = &[
        "the ",
        "a ",
        "an ",
        "our ",
        "this ",
        "your ",
        "position",
        "role",
        "job ",
        "application",
    ];
    if INVALID_PREFIXES.iter().any(|p| lower.starts_with(p)) {
        return false;
    }
    !matches!(
        lower.as_str(),
        "us" | "mail" | "apply" | "applying" | "interview" | "team" | "company"
    )
}

fn extract_company_label_from_domain(domain: &str) -> Option<String> {
    let labels: Vec<&str> = domain.split('.').filter(|s| !s.is_empty()).collect();
    if labels.len() < 2 {
        return None;
    }
    let mut idx = 0;
    while idx + 2 < labels.len() && GENERIC_SUBDOMAIN_LABELS.contains(&labels[idx]) {
        idx += 1;
    }
    let label = labels[idx];
    if label.len() < 2 || GENERIC_SUBDOMAIN_LABELS.contains(&label) {
        return None;
    }
    Some(label.to_owned())
}

fn extract_company_from_display_name(from_address: &str) -> Option<String> {
    let display = from_address.split('<').next()?;
    let mut cleaned = display.trim().trim_matches('"').trim();
    if cleaned.is_empty() || cleaned.contains('@') {
        return None;
    }
    const TRAILING_NOISE: &[&str] = &[
        " recruiting",
        " careers",
        " talent",
        " talent team",
        " jobs",
        " hiring",
        " hiring team",
        " team",
        " notifications",
        " no-reply",
        " noreply",
        " do not reply",
    ];
    let lower = cleaned.to_ascii_lowercase();
    for suffix in TRAILING_NOISE {
        if lower.ends_with(suffix) && cleaned.len() > suffix.len() {
            cleaned = cleaned[..cleaned.len() - suffix.len()].trim();
            break;
        }
    }
    let final_lower = cleaned.to_ascii_lowercase();
    const GENERIC_NAMES: &[&str] = &[
        "greenhouse",
        "ashby",
        "workday",
        "lever",
        "smartrecruiters",
        "icims",
        "no-reply",
        "noreply",
        "do not reply",
        "donotreply",
        "recruiting",
        "careers",
        "talent",
        "jobs",
        "notifications",
        "mail",
        "team",
        "hiring",
    ];
    if cleaned.len() < 2 || cleaned.len() > 48 || GENERIC_NAMES.contains(&final_lower.as_str()) {
        return None;
    }
    Some(cleaned.to_owned())
}

fn extract_linkedin_thread_url(text: &str) -> Option<String> {
    const PREFIXES: &[&str] = &[
        "https://www.linkedin.com/messaging/thread/",
        "https://linkedin.com/messaging/thread/",
    ];
    for prefix in PREFIXES {
        if let Some(start) = text.find(prefix) {
            let slice = &text[start..];
            let end = slice
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, ')' | ']' | '>' | '"' | '\'' | ',')
                })
                .unwrap_or(slice.len());
            let candidate = slice[..end].trim_end_matches('.');
            if candidate.len() > prefix.len() {
                return Some(candidate.to_owned());
            }
        }
    }
    None
}

fn extract_counterpart_label(raw: &RawInboundMessage, company_hint: &Option<String>) -> String {
    if let Some(display) = raw.from_address.split('<').next() {
        let cleaned = display.trim().trim_matches('"');
        if !cleaned.is_empty() && !cleaned.contains('@') {
            return cleaned.to_owned();
        }
    }
    if let Some(company) = company_hint {
        return format!("{company} Recruiting");
    }
    "Recruiting Team".to_owned()
}
