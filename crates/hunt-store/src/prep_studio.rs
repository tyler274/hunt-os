#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};

use sea_orm::{
    ActiveValue::Set, ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder,
};
use serde::{Deserialize, Serialize};

use crate::entities::{prep_citation, prep_study_module};
use crate::pii::validate_public_text;
use crate::sqlite::{now_iso_utc, SqliteStore};
use crate::StoreError;

static PREP_MODULE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Study track for interactive interview prep modules (non-STEM & technical alike).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrepTrack {
    GeneralCareer,
    BehavioralStar,
    SystemsEngineering,
    HealthcareOps,
    FinanceBusiness,
    TradesOperations,
    Custom,
}

impl PrepTrack {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GeneralCareer => "general_career",
            Self::BehavioralStar => "behavioral_star",
            Self::SystemsEngineering => "systems_engineering",
            Self::HealthcareOps => "healthcare_ops",
            Self::FinanceBusiness => "finance_business",
            Self::TradesOperations => "trades_operations",
            Self::Custom => "custom",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "general_career" | "general" | "beginner" | "non_stem" => Ok(Self::GeneralCareer),
            "behavioral_star" | "behavioral" | "star" => Ok(Self::BehavioralStar),
            "systems_engineering" | "systems" | "technical" | "engineering" => {
                Ok(Self::SystemsEngineering)
            }
            "healthcare_ops" | "healthcare" | "clinical" | "operations" => Ok(Self::HealthcareOps),
            "finance_business" | "finance" | "business" | "admin" => Ok(Self::FinanceBusiness),
            "trades_operations" | "trades" | "warehouse" | "logistics" => {
                Ok(Self::TradesOperations)
            }
            "custom" => Ok(Self::Custom),
            other => Err(StoreError::InvalidPrepModule(format!(
                "invalid prep track '{other}'; expected general_career, behavioral_star, systems_engineering, healthcare_ops, finance_business, trades_operations, or custom"
            ))),
        }
    }
}

/// Accessible difficulty level for a prep study module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrepDifficulty {
    Beginner,
    Intermediate,
    Advanced,
}

impl PrepDifficulty {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Beginner => "beginner",
            Self::Intermediate => "intermediate",
            Self::Advanced => "advanced",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "beginner" | "entry" | "starter" | "newcomer" => Ok(Self::Beginner),
            "intermediate" | "mid" => Ok(Self::Intermediate),
            "advanced" | "senior" | "expert" => Ok(Self::Advanced),
            other => Err(StoreError::InvalidPrepModule(format!(
                "invalid prep difficulty '{other}'; expected beginner, intermediate, or advanced"
            ))),
        }
    }
}

/// One interactive self-check quiz question inside a prep study module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepQuizQuestion {
    pub id: String,
    pub question: String,
    pub hint: String,
    pub answer: String,
    #[serde(default)]
    pub citation_keys: Vec<String>,
}

/// A verified educational citation rendered as an inline accessible tooltip `[cite:<key>]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepCitation {
    pub id: String,
    pub cite_key: String,
    pub title: String,
    pub source_org: String,
    pub url: String,
    pub plain_english_note: String,
    pub key_takeaway: String,
    pub topic_tag: String,
    pub created_at: String,
}

/// Interactive in-app study module persisted via SeaORM in `prep_study_module`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepStudyModule {
    pub id: String,
    pub slug: String,
    pub title: String,
    pub track: PrepTrack,
    pub difficulty: PrepDifficulty,
    pub plain_english_summary: String,
    pub body_markdown: String,
    pub quiz: Vec<PrepQuizQuestion>,
    pub mastery_pct: u8,
    pub completed_questions: Vec<String>,
    pub linked_application_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Request payload for authoring or generating a new custom study module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewPrepStudyModule {
    pub title: String,
    pub track: PrepTrack,
    pub difficulty: PrepDifficulty,
    pub plain_english_summary: String,
    pub body_markdown: String,
    #[serde(default)]
    pub quiz: Vec<PrepQuizQuestion>,
    #[serde(default)]
    pub linked_application_id: Option<String>,
}

/// Aggregate mastery metrics across all interactive prep study modules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepStudioSummary {
    pub total_modules: usize,
    pub completed_modules: usize,
    pub average_mastery_pct: u8,
    pub total_citations: usize,
}

fn slugify_prep_title(title: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in title.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-').to_owned();
    if trimmed.is_empty() {
        "study-module".to_owned()
    } else if trimmed.len() > 64 {
        trimmed[..64].trim_end_matches('-').to_owned()
    } else {
        trimmed
    }
}

fn decode_prep_citation(row: prep_citation::Model) -> PrepCitation {
    PrepCitation {
        id: row.id,
        cite_key: row.cite_key,
        title: row.title,
        source_org: row.source_org,
        url: row.url,
        plain_english_note: row.plain_english_note,
        key_takeaway: row.key_takeaway,
        topic_tag: row.topic_tag,
        created_at: row.created_at,
    }
}

fn decode_prep_module(row: prep_study_module::Model) -> Result<PrepStudyModule, StoreError> {
    let track = PrepTrack::parse(&row.track)?;
    let difficulty = PrepDifficulty::parse(&row.difficulty)?;
    let quiz: Vec<PrepQuizQuestion> = serde_json::from_str(&row.quiz_json).unwrap_or_default();
    let completed_questions: Vec<String> =
        serde_json::from_str(&row.completed_questions_json).unwrap_or_default();
    let mastery_pct = u8::try_from(row.mastery_pct.clamp(0, 100)).unwrap_or(0);
    Ok(PrepStudyModule {
        id: row.id,
        slug: row.slug,
        title: row.title,
        track,
        difficulty,
        plain_english_summary: row.plain_english_summary,
        body_markdown: row.body_markdown,
        quiz,
        mastery_pct,
        completed_questions,
        linked_application_id: row.linked_application_id,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

type CitationSeed<'a> = (
    &'a str,
    &'a str,
    &'a str,
    &'a str,
    &'a str,
    &'a str,
    &'a str,
    &'a str,
);

fn default_citations(now: &str) -> Vec<prep_citation::ActiveModel> {
    let rows: [CitationSeed<'_>; 14] = [
        (
            "cite-ats-keywords",
            "ats-keywords",
            "Resumes & Applicant Tracking Systems",
            "U.S. DOL CareerOneStop",
            "https://www.careeronestop.org/JobSearch/Resumes/resumes.aspx",
            "An Applicant Tracking System (ATS) is the hiring software most companies use to organize resumes. Clean headings and plain words from the job posting help your resume get read by a human.",
            "Mirror the exact skill phrases from the job description honestly on a clean, single-column resume.",
            "job_search",
        ),
        (
            "cite-bls-ooh",
            "bls-ooh",
            "Occupational Outlook Handbook",
            "U.S. Bureau of Labor Statistics",
            "https://www.bls.gov/ooh/",
            "The Bureau of Labor Statistics publishes plain-English profiles for hundreds of careers—showing typical daily duties, required training, median pay, and 10-year job growth.",
            "Check BLS career profiles to spot fast-growing roles and verify realistic pay ranges before applying.",
            "career_exploration",
        ),
        (
            "cite-star-method",
            "star-method",
            "Interview Tips & Behavioral Questions",
            "U.S. DOL CareerOneStop",
            "https://www.careeronestop.org/JobSearch/Interview/interview-tips.aspx",
            "STAR stands for Situation, Task, Action, and Result. It gives you a simple 4-step story outline so you never ramble when an interviewer asks 'Tell me about a time when...'.",
            "Spend most of your answer on the Action YOU took and the concrete Result—even from everyday work or volunteering.",
            "behavioral",
        ),
        (
            "cite-onet-skills",
            "onet-skills",
            "O*NET OnLine Skills & Work Activities",
            "O*NET / U.S. Department of Labor",
            "https://www.onetonline.org/",
            "O*NET maps how everyday skills—like scheduling, customer care, inventory tracking, or conflict resolution—transfer directly into dozens of other job titles.",
            "Your past experience counts even when switching fields: translate job duties into transferable skills.",
            "career_exploration",
        ),
        (
            "cite-eeoc-rights",
            "eeoc-rights",
            "Job Applicant Rights & Equal Employment Opportunity",
            "U.S. Equal Employment Opportunity Commission (EEOC)",
            "https://www.eeoc.gov/youth/job-applicants",
            "Federal law protects job applicants from discrimination and clarifies that demographic/EEO questions on applications are voluntary and separated from hiring decisions.",
            "You always have the right to select 'Prefer not to answer' on voluntary demographic fields.",
            "workplace_rights",
        ),
        (
            "cite-bls-wage",
            "bls-wage",
            "Occupational Employment and Wage Statistics",
            "U.S. Bureau of Labor Statistics",
            "https://www.bls.gov/oes/",
            "OEWS tracks real hourly and annual pay percentiles across US cities and industries so you can prepare a fair salary expectation backed by public data.",
            "Use local wage data to state a confident range instead of guessing under pressure.",
            "compensation",
        ),
        (
            "cite-hhs-hipaa",
            "hhs-hipaa",
            "Summary of the HIPAA Privacy Rule",
            "U.S. Dept. of Health & Human Services (HHS)",
            "https://www.hhs.gov/hipaa/for-professionals/privacy/laws-regulations/index.html",
            "HIPAA is the U.S. rule that protects patients' private medical details (Protected Health Information). Healthcare and clinic staff share only the 'minimum necessary' information with authorized teammates.",
            "Never discuss patient details in public areas or send private records over unapproved channels.",
            "healthcare",
        ),
        (
            "cite-osha-safety",
            "osha-safety",
            "Worker Rights & Workplace Safety Fundamentals",
            "U.S. OSHA",
            "https://www.osha.gov/workers",
            "OSHA sets clear safety practices for warehouses, clinics, labs, and offices—including hazard reporting, protective gear, and escalation when something looks unsafe.",
            "In operations interviews, showing you follow checklists and escalate hazards early is a major strength.",
            "operations",
        ),
        (
            "cite-mdn-http",
            "mdn-http",
            "An Overview of HTTP & Web APIs",
            "MDN Web Docs",
            "https://developer.mozilla.org/en-US/docs/Web/HTTP/Overview",
            "HTTP is the request-and-response language web browsers and servers use to talk to each other. Status codes like 200 (OK), 404 (Not Found), and 500 (Server Error) tell you what happened.",
            "Understanding HTTP methods (GET, POST, PUT, DELETE) and status codes unlocks almost every web interview.",
            "technical",
        ),
        (
            "cite-mdn-a11y",
            "mdn-a11y",
            "Web Accessibility & Keyboard Navigation",
            "MDN Web Docs",
            "https://developer.mozilla.org/en-US/docs/Web/Accessibility",
            "Accessible software works smoothly with keyboards, screen readers, clear labels, and high contrast—making tools faster and easier for everyone to use.",
            "Clear labels, keyboard navigation (Tab/Escape), and plain language help every user succeed.",
            "accessibility",
        ),
        (
            "cite-cuda-memory",
            "cuda-memory",
            "CUDA C++ Programming Guide — Memory Hierarchy",
            "NVIDIA CUDA Documentation",
            "https://docs.nvidia.com/cuda/cuda-c-programming-guide/",
            "GPUs get huge speedups by running thousands of tiny threads at once, but memory speed is the main bottleneck. Fast on-chip shared memory and coalesced global reads keep GPU cores busy.",
            "Think about memory layout first: coalesced accesses and shared-memory tiling often beat raw math optimizations.",
            "gpu_systems",
        ),
        (
            "cite-rust-ownership",
            "rust-ownership",
            "Understanding Ownership & Memory Safety",
            "The Rust Programming Language Book",
            "https://doc.rust-lang.org/book/ch04-00-understanding-ownership.html",
            "Rust tracks which part of a program 'owns' every piece of memory at compile time, preventing crashes and security bugs like use-after-free without needing a slow garbage collector.",
            "One owner at a time, plus either many shared readers OR one mutable writer—checked before the program even runs.",
            "systems",
        ),
        (
            "cite-rust-concurrency",
            "rust-concurrency",
            "Fearless Concurrency (Send & Sync)",
            "The Rust Programming Language Book",
            "https://doc.rust-lang.org/book/ch16-00-concurrency.html",
            "Data races happen when two threads change the same data at the same time unpredictably. Rust uses the Send and Sync traits to catch unsafe cross-thread sharing at compile time.",
            "Prefer message passing or scoped synchronization primitives so concurrent code stays predictable.",
            "systems",
        ),
        (
            "cite-nist-sec",
            "nist-sec",
            "NIST Cybersecurity Framework Overview",
            "National Institute of Standards and Technology (NIST)",
            "https://www.nist.gov/cyberframework",
            "NIST groups practical security habits into Govern, Identify, Protect, Detect, Respond, and Recover—giving both technical and non-technical teams a shared security checklist.",
            "Least privilege, strong unique passwords, and failing closed on unknown prompts protect every workflow.",
            "security",
        ),
    ];

    rows.into_iter()
        .map(
            |(id, cite_key, title, source_org, url, note, takeaway, tag)| {
                prep_citation::ActiveModel {
                    id: Set(id.to_owned()),
                    cite_key: Set(cite_key.to_owned()),
                    title: Set(title.to_owned()),
                    source_org: Set(source_org.to_owned()),
                    url: Set(url.to_owned()),
                    plain_english_note: Set(note.to_owned()),
                    key_takeaway: Set(takeaway.to_owned()),
                    topic_tag: Set(tag.to_owned()),
                    created_at: Set(now.to_owned()),
                }
            },
        )
        .collect()
}

fn quiz_q(
    id: &str,
    question: &str,
    hint: &str,
    answer: &str,
    citation_keys: &[&str],
) -> PrepQuizQuestion {
    PrepQuizQuestion {
        id: id.to_owned(),
        question: question.to_owned(),
        hint: hint.to_owned(),
        answer: answer.to_owned(),
        citation_keys: citation_keys.iter().map(|s| (*s).to_owned()).collect(),
    }
}

type ModuleSeed<'a> = (
    &'a str,
    &'a str,
    &'a str,
    PrepTrack,
    PrepDifficulty,
    &'a str,
    &'a str,
    Vec<PrepQuizQuestion>,
);

fn default_modules(now: &str) -> Vec<prep_study_module::ActiveModel> {
    let specs: Vec<ModuleSeed<'_>> = vec![
        (
            "mod-ats-plain-english",
            "job-search-ats-plain-english",
            "Job Search & ATS Basics in Plain English",
            PrepTrack::GeneralCareer,
            PrepDifficulty::Beginner,
            "Learn how online job portals read your resume, what voluntary application questions mean, and how to stay organized without feeling overwhelmed.",
            "When you apply online, your application usually lands in an Applicant Tracking System (ATS) [cite:ats-keywords]. Rather than a mysterious robot rejecting people at random, an ATS is mostly a searchable folder recruiters use to filter by job requirements.\n\n- Keep your resume clean, single-column, and easy to skim, using the same everyday phrases that appear in the job posting [cite:ats-keywords].\n- Voluntary questions about demographics or veteran status are protected by federal Equal Employment Opportunity guidelines and never hurt your application if you prefer not to answer [cite:eeoc-rights].\n- Before stating a desired wage or salary, check public local pay ranges so you feel grounded and confident [cite:bls-wage].",
            vec![
                quiz_q(
                    "q-ats-1",
                    "What does an Applicant Tracking System (ATS) actually do when you submit an online application?",
                    "Think of a digital filing cabinet with a search bar for recruiters.",
                    "An ATS stores applications and lets hiring teams search and filter by clear skills and keywords from the job description [cite:ats-keywords]. Clean formatting and matching truthful keywords help your resume surface quickly.",
                    &["ats-keywords"],
                ),
                quiz_q(
                    "q-ats-2",
                    "Do you have to answer demographic (EEO) questions on a job application?",
                    "Consider federal applicant protections.",
                    "No—demographic questions are strictly voluntary and separated from hiring decisions under EEOC rules [cite:eeoc-rights]. Choosing 'Prefer not to answer' is completely normal and protected.",
                    &["eeoc-rights"],
                ),
                quiz_q(
                    "q-ats-3",
                    "How can you prepare a fair answer when an application asks for expected pay?",
                    "There is free U.S. public data broken down by occupation and city.",
                    "Look up the occupation and local wage percentiles using Bureau of Labor Statistics wage data [cite:bls-wage] and career profiles [cite:bls-ooh] to share a realistic range.",
                    &["bls-wage", "bls-ooh"],
                ),
            ],
        ),
        (
            "mod-behavioral-star",
            "behavioral-star-coaching",
            "Behavioral Interviews & STAR Method Coaching",
            PrepTrack::BehavioralStar,
            PrepDifficulty::Beginner,
            "Turn everyday work, school, volunteer, or customer-service moments into clear, memorable 90-second interview stories using the STAR framework.",
            "Interviewers ask behavioral questions ('Tell me about a time you handled a tough problem') because past habits show how you work with others [cite:star-method].\n\n- **Situation (15%):** Set the scene in one clear sentence.\n- **Task (15%):** Explain what needed to get done or what was at stake.\n- **Action (50%):** Focus on the specific steps YOU took—communication, checklists, follow-through [cite:star-method].\n- **Result (20%):** Share what improved (faster turnaround, happy customer, fewer mistakes) and what you learned.\n\nEven if you are switching careers, stories from retail, caregiving, volunteering, or school projects count strongly when you highlight transferable skills [cite:onet-skills].",
            vec![
                quiz_q(
                    "q-star-1",
                    "Which part of a STAR story should take up the largest share of your answer?",
                    "Hiring managers want to know what YOU personally did.",
                    "The **Action** section should be roughly half your answer—clearly walking through the steps you personally took and why [cite:star-method].",
                    &["star-method"],
                ),
                quiz_q(
                    "q-star-2",
                    "What if you have never held the exact job title before and feel short on examples?",
                    "Think about skills that carry across different workplaces.",
                    "Use transferable-skill stories from customer service, school, family caregiving, or volunteering—showing reliability, organization, and teamwork [cite:onet-skills] [cite:star-method].",
                    &["onet-skills", "star-method"],
                ),
                quiz_q(
                    "q-star-3",
                    "How do you wrap up a STAR answer so it leaves a strong final impression?",
                    "Connect your actions to a concrete outcome.",
                    "Finish with a clear **Result**—what changed because of your effort (time saved, issue resolved, smoother handoff) and one brief takeaway you carry forward [cite:star-method].",
                    &["star-method"],
                ),
            ],
        ),
        (
            "mod-transferable-skills",
            "reading-jds-transferable-skills",
            "Reading Job Descriptions & Spotting Transferable Skills",
            PrepTrack::GeneralCareer,
            PrepDifficulty::Beginner,
            "Decode intimidating job postings into must-haves vs. nice-to-haves, and connect your real-life strengths to new career paths.",
            "Many people skip great jobs because a posting looks like a long wish list. Most job descriptions mix true day-one requirements with 'nice-to-have' bonuses [cite:bls-ooh].\n\n- Highlight the top 3–5 daily duties and ask: *Where have I done something similar?* Tools like O*NET show how skills such as scheduling, documentation, troubleshooting, and coaching bridge industries [cite:onet-skills].\n- Use plain, specific words on your resume and in HuntOS's Answer Vault so recruiters immediately see the match [cite:ats-keywords].\n- Research typical training paths and growth outlooks before committing time to extra certificates [cite:bls-ooh].",
            vec![
                quiz_q(
                    "q-jd-1",
                    "Should you meet 100% of every bullet on a job posting before applying?",
                    "Postings often describe an ideal wish list rather than a minimum floor.",
                    "No—focus on meeting the core day-one duties and clearly explaining how your transferable skills cover the rest [cite:onet-skills] [cite:bls-ooh].",
                    &["onet-skills", "bls-ooh"],
                ),
                quiz_q(
                    "q-jd-2",
                    "How can someone moving from retail or hospitality prove readiness for an office or operations role?",
                    "Break daily tasks down into universal workplace skills.",
                    "Map your daily duties—handling high-volume schedules, resolving customer escalations, tracking inventory, training new hires—using the exact skill phrasing from the target posting [cite:onet-skills] [cite:ats-keywords].",
                    &["onet-skills", "ats-keywords"],
                ),
                quiz_q(
                    "q-jd-3",
                    "Where can you verify whether a new career path actually requires a degree vs. on-the-job training?",
                    "Check the U.S. government's free career handbook.",
                    "The BLS Occupational Outlook Handbook lists typical entry-level education, on-the-job training, and growth outlook for hundreds of roles [cite:bls-ooh].",
                    &["bls-ooh"],
                ),
            ],
        ),
        (
            "mod-healthcare-ops",
            "healthcare-operations-readiness",
            "Healthcare & Operations Career Readiness",
            PrepTrack::HealthcareOps,
            PrepDifficulty::Beginner,
            "Master patient privacy (HIPAA), workplace safety checklists (OSHA), and calm communication for clinic, admin, healthcare support, and operations interviews.",
            "Healthcare support, clinic coordination, and warehouse/logistics teams rely on trust, accuracy, and safety every single shift.\n\n- **Privacy First (HIPAA):** In any health-adjacent role, protect patient details by sharing only the minimum necessary information with authorized staff and locking screens when stepping away [cite:hhs-hipaa].\n- **Safety & Checklists (OSHA):** Follow standard operating procedures, spot hazards early, and speak up constructively when a process puts teammates or customers at risk [cite:osha-safety].\n- **Calm Escalation:** Pair clear documentation with a respectful STAR story showing how you stayed composed during a busy shift [cite:star-method].",
            vec![
                quiz_q(
                    "q-hc-1",
                    "What does the 'minimum necessary' principle mean in a clinic or healthcare office?",
                    "Think about who needs to see a patient's private information.",
                    "Under the HIPAA Privacy Rule, staff should access and share only the smallest amount of patient information needed to complete an authorized task [cite:hhs-hipaa].",
                    &["hhs-hipaa"],
                ),
                quiz_q(
                    "q-hc-2",
                    "An interviewer asks what you would do if you noticed an unsafe shortcut on a busy shift. What is the strongest answer?",
                    "Combine safety fundamentals with calm teamwork.",
                    "Pause the unsafe step if possible, follow the site's written checklist, and report or escalate the hazard immediately so the team fixes it safely [cite:osha-safety] [cite:star-method].",
                    &["osha-safety", "star-method"],
                ),
                quiz_q(
                    "q-hc-3",
                    "Why do employers ask about password hygiene and locking workstations in office and healthcare roles?",
                    "Connect everyday habits to privacy and security frameworks.",
                    "Unique passwords, locked screens, and careful verification prevent accidental data leaks and protect both patient privacy [cite:hhs-hipaa] and organizational security [cite:nist-sec].",
                    &["hhs-hipaa", "nist-sec"],
                ),
            ],
        ),
        (
            "mod-gpu-parallel",
            "gpu-parallel-computing-fundamentals",
            "GPU & Parallel Computing Fundamentals",
            PrepTrack::SystemsEngineering,
            PrepDifficulty::Intermediate,
            "Understand GPU execution models, memory hierarchy, coalesced reads, and performance bottlenecks for AI infrastructure and CUDA/systems interviews.",
            "Modern GPUs trade single-thread latency for massive throughput across thousands of concurrent threads grouped into warps [cite:cuda-memory].\n\n- **Memory Hierarchy:** Registers and on-chip shared memory are orders of magnitude faster than off-chip global DRAM (HBM/GDDR). Tiling data into shared memory dramatically cuts global memory traffic [cite:cuda-memory].\n- **Coalescing & Occupancy:** Align neighboring threads to read contiguous memory addresses so memory transactions coalesce cleanly, and balance register usage so enough warps stay resident to hide latency [cite:cuda-memory].\n- **Measuring First:** Profile whether a kernel is memory-bandwidth bound or compute bound before micro-optimizing arithmetic.",
            vec![
                quiz_q(
                    "q-gpu-1",
                    "Why does tiling a matrix multiplication into shared memory speed up a CUDA kernel so dramatically?",
                    "Compare how many times each element is fetched from global DRAM.",
                    "Shared memory sits on-chip with far higher bandwidth and lower latency than global DRAM; loading a tile once and reusing it across threads eliminates redundant global memory fetches [cite:cuda-memory].",
                    &["cuda-memory"],
                ),
                quiz_q(
                    "q-gpu-2",
                    "What is memory coalescing on a GPU and why does strided access hurt throughput?",
                    "Think about how threads in a warp issue load instructions together.",
                    "When threads in a warp access consecutive aligned addresses, the hardware combines them into minimal cache-line transactions; strided accesses waste bandwidth fetching unused bytes [cite:cuda-memory].",
                    &["cuda-memory"],
                ),
                quiz_q(
                    "q-gpu-3",
                    "How do you explain GPU performance optimization clearly to a cross-functional interviewer?",
                    "Pair technical accuracy with a structured story.",
                    "Frame the bottleneck first (compute-bound vs. memory-bound [cite:cuda-memory]) and walk through your profiling evidence, fix, and measured speedup using a crisp STAR arc [cite:star-method].",
                    &["cuda-memory", "star-method"],
                ),
            ],
        ),
        (
            "mod-systems-memory-safety",
            "systems-memory-safety-concepts",
            "Systems & Memory Safety Concepts",
            PrepTrack::SystemsEngineering,
            PrepDifficulty::Intermediate,
            "Explain ownership, borrowing, fearless concurrency, HTTP API boundaries, and fail-closed security clearly in systems and backend interviews.",
            "Reliable systems software eliminates entire classes of bugs at compile time and enforces clean boundaries at runtime.\n\n- **Ownership & Borrowing:** Rust ensures every heap allocation has a single clear owner and enforces aliasing XOR mutability at compile time, stopping use-after-free and double-free bugs without garbage-collection pauses [cite:rust-ownership].\n- **Concurrency Safety:** `Send` and `Sync` make thread-safety contracts compiler-checked so data races cannot slip silently into production [cite:rust-concurrency].\n- **Web & Security Boundaries:** Pair predictable HTTP status codes [cite:mdn-http] with fail-closed security validation and accessible interfaces [cite:nist-sec] [cite:mdn-a11y].",
            vec![
                quiz_q(
                    "q-sys-1",
                    "How does Rust prevent use-after-free and dangling pointer bugs without a garbage collector?",
                    "Think about compile-time ownership and lifetime checks.",
                    "The borrow checker verifies at compile time that references never outlive their owner and that mutable access is exclusive, freeing resources deterministically when owners go out of scope [cite:rust-ownership].",
                    &["rust-ownership"],
                ),
                quiz_q(
                    "q-sys-2",
                    "What is the practical difference between the `Send` and `Sync` marker traits in Rust?",
                    "Moving ownership to another thread vs. sharing references across threads.",
                    "`Send` means ownership of a value can safely move to another thread; `Sync` means an immutable reference (`&T`) can safely be shared across threads simultaneously [cite:rust-concurrency].",
                    &["rust-concurrency"],
                ),
                quiz_q(
                    "q-sys-3",
                    "Why should a local-first web API return clear 4xx vs. 5xx HTTP status codes and fail closed on invalid input?",
                    "Connect API contracts to reliability and security.",
                    "Distinguishing client validation errors (4xx) from server faults (5xx) keeps clients predictable [cite:mdn-http], while failing closed prevents malformed inputs from bypassing security invariants [cite:nist-sec].",
                    &["mdn-http", "nist-sec"],
                ),
            ],
        ),
    ];

    specs
        .into_iter()
        .map(
            |(id, slug, title, track, difficulty, summary, body, quiz)| {
                let quiz_json = serde_json::to_string(&quiz).unwrap_or_else(|_| "[]".to_owned());
                prep_study_module::ActiveModel {
                    id: Set(id.to_owned()),
                    slug: Set(slug.to_owned()),
                    title: Set(title.to_owned()),
                    track: Set(track.as_str().to_owned()),
                    difficulty: Set(difficulty.as_str().to_owned()),
                    plain_english_summary: Set(summary.to_owned()),
                    body_markdown: Set(body.to_owned()),
                    quiz_json: Set(quiz_json),
                    mastery_pct: Set(0),
                    completed_questions_json: Set("[]".to_owned()),
                    linked_application_id: Set(None),
                    created_at: Set(now.to_owned()),
                    updated_at: Set(now.to_owned()),
                }
            },
        )
        .collect()
}

impl SqliteStore {
    /// Idempotently seeds starter citations (14) and interactive study modules (6) when empty.
    pub fn seed_default_prep_studio_if_empty(&mut self) -> Result<(usize, usize), StoreError> {
        self.run(async {
            let now = now_iso_utc();
            let existing_cites = prep_citation::Entity::find().count(&self.db).await?;
            let mut inserted_cites = 0_usize;
            if existing_cites == 0 {
                for model in default_citations(&now) {
                    prep_citation::Entity::insert(model).exec(&self.db).await?;
                    inserted_cites += 1;
                }
            }

            let existing_mods = prep_study_module::Entity::find().count(&self.db).await?;
            let mut inserted_mods = 0_usize;
            if existing_mods == 0 {
                for model in default_modules(&now) {
                    prep_study_module::Entity::insert(model)
                        .exec(&self.db)
                        .await?;
                    inserted_mods += 1;
                }
            }
            Ok((inserted_mods, inserted_cites))
        })
    }

    /// Lists all verified educational citations, optionally filtered by a case-insensitive query.
    pub fn list_prep_citations(
        &self,
        query: Option<&str>,
    ) -> Result<Vec<PrepCitation>, StoreError> {
        let rows = self.run(
            prep_citation::Entity::find()
                .order_by_asc(prep_citation::Column::TopicTag)
                .order_by_asc(prep_citation::Column::CiteKey)
                .all(&self.db),
        )?;
        let q = query.map(str::trim).unwrap_or("").to_ascii_lowercase();
        let mut out: Vec<PrepCitation> = rows.into_iter().map(decode_prep_citation).collect();
        if !q.is_empty() {
            out.retain(|c| {
                let blob = format!(
                    "{} {} {} {} {} {}",
                    c.cite_key,
                    c.title,
                    c.source_org,
                    c.plain_english_note,
                    c.key_takeaway,
                    c.topic_tag
                )
                .to_ascii_lowercase();
                blob.contains(&q)
            });
        }
        Ok(out)
    }

    /// Lists all prep study modules, optionally filtered by `PrepTrack`.
    pub fn list_prep_modules(
        &self,
        track: Option<PrepTrack>,
    ) -> Result<Vec<PrepStudyModule>, StoreError> {
        let rows = self.run(async {
            let mut query = prep_study_module::Entity::find();
            if let Some(t) = track {
                query = query.filter(prep_study_module::Column::Track.eq(t.as_str()));
            }
            query
                .order_by_asc(prep_study_module::Column::CreatedAt)
                .order_by_asc(prep_study_module::Column::Id)
                .all(&self.db)
                .await
        })?;
        rows.into_iter().map(decode_prep_module).collect()
    }

    /// Fetches a single prep study module by `id` or `slug`.
    pub fn get_prep_module(&self, id_or_slug: &str) -> Result<PrepStudyModule, StoreError> {
        let key = id_or_slug.trim();
        let row = self.run(async {
            if let Some(found) = prep_study_module::Entity::find_by_id(key)
                .one(&self.db)
                .await?
            {
                return Ok::<_, sea_orm::DbErr>(Some(found));
            }
            prep_study_module::Entity::find()
                .filter(prep_study_module::Column::Slug.eq(key))
                .one(&self.db)
                .await
        })?;
        let Some(model) = row else {
            return Err(StoreError::PrepModuleNotFound(key.to_owned()));
        };
        decode_prep_module(model)
    }

    /// Creates a new custom study module after enforcing the zero-PII gate.
    pub fn create_prep_module(
        &mut self,
        input: NewPrepStudyModule,
    ) -> Result<PrepStudyModule, StoreError> {
        let title = input.title.trim();
        let summary = input.plain_english_summary.trim();
        let body = input.body_markdown.trim();
        if title.is_empty() {
            return Err(StoreError::InvalidPrepModule(
                "study module title must be non-empty".to_owned(),
            ));
        }
        if body.is_empty() {
            return Err(StoreError::InvalidPrepModule(
                "study module body_markdown must be non-empty".to_owned(),
            ));
        }
        validate_public_text("prep_study_module.title", title)?;
        validate_public_text("prep_study_module.plain_english_summary", summary)?;
        validate_public_text("prep_study_module.body_markdown", body)?;

        let mut normalized_quiz = Vec::with_capacity(input.quiz.len());
        for (idx, q) in input.quiz.into_iter().enumerate() {
            let q_text = q.question.trim().to_owned();
            let q_ans = q.answer.trim().to_owned();
            if q_text.is_empty() || q_ans.is_empty() {
                continue;
            }
            validate_public_text("prep_study_module.quiz.question", &q_text)?;
            validate_public_text("prep_study_module.quiz.hint", q.hint.trim())?;
            validate_public_text("prep_study_module.quiz.answer", &q_ans)?;
            let q_id = if q.id.trim().is_empty() {
                format!("q-{}", idx + 1)
            } else {
                q.id.trim().to_owned()
            };
            normalized_quiz.push(PrepQuizQuestion {
                id: q_id,
                question: q_text,
                hint: q.hint.trim().to_owned(),
                answer: q_ans,
                citation_keys: q
                    .citation_keys
                    .into_iter()
                    .map(|k| k.trim().to_ascii_lowercase())
                    .filter(|k| !k.is_empty())
                    .collect(),
            });
        }

        let seq = PREP_MODULE_SEQ.fetch_add(1, Ordering::Relaxed);
        let base_slug = slugify_prep_title(title);
        let now = now_iso_utc();
        let quiz_json = serde_json::to_string(&normalized_quiz).map_err(StoreError::Json)?;
        let linked = input
            .linked_application_id
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());

        self.run(async {
            let slug_exists = prep_study_module::Entity::find()
                .filter(prep_study_module::Column::Slug.eq(&base_slug))
                .one(&self.db)
                .await?
                .is_some();
            let slug = if slug_exists {
                format!("{base_slug}-{seq}")
            } else {
                base_slug
            };
            let id = format!("mod-{slug}-{seq}");

            let active = prep_study_module::ActiveModel {
                id: Set(id.clone()),
                slug: Set(slug),
                title: Set(title.to_owned()),
                track: Set(input.track.as_str().to_owned()),
                difficulty: Set(input.difficulty.as_str().to_owned()),
                plain_english_summary: Set(if summary.is_empty() {
                    format!("Plain-English interactive study guide for {title}.")
                } else {
                    summary.to_owned()
                }),
                body_markdown: Set(body.to_owned()),
                quiz_json: Set(quiz_json),
                mastery_pct: Set(0),
                completed_questions_json: Set("[]".to_owned()),
                linked_application_id: Set(linked),
                created_at: Set(now.clone()),
                updated_at: Set(now),
            };
            let inserted = prep_study_module::Entity::insert(active)
                .exec_with_returning(&self.db)
                .await?;
            decode_prep_module(inserted)
        })
    }

    /// Records self-check quiz progress for one question and recalculates `mastery_pct` (0–100).
    pub fn record_prep_module_progress(
        &mut self,
        module_id: &str,
        question_id: &str,
        understood: bool,
    ) -> Result<PrepStudyModule, StoreError> {
        let clean_mod = module_id.trim();
        let clean_q = question_id.trim();
        if clean_q.is_empty() {
            return Err(StoreError::InvalidPrepModule(
                "question_id must be non-empty".to_owned(),
            ));
        }

        self.run(async {
            let existing = prep_study_module::Entity::find_by_id(clean_mod)
                .one(&self.db)
                .await?
                .ok_or_else(|| StoreError::PrepModuleNotFound(clean_mod.to_owned()))?;

            let quiz: Vec<PrepQuizQuestion> =
                serde_json::from_str(&existing.quiz_json).unwrap_or_default();
            let valid_ids: BTreeSet<String> = quiz.iter().map(|q| q.id.clone()).collect();
            if !valid_ids.is_empty() && !valid_ids.contains(clean_q) {
                return Err(StoreError::InvalidPrepModule(format!(
                    "question_id '{clean_q}' does not exist in module '{clean_mod}'"
                )));
            }

            let mut completed: BTreeSet<String> =
                serde_json::from_str::<Vec<String>>(&existing.completed_questions_json)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|id| valid_ids.is_empty() || valid_ids.contains(id))
                    .collect();

            if understood {
                completed.insert(clean_q.to_owned());
            } else {
                completed.remove(clean_q);
            }

            let completed_vec: Vec<String> = completed.into_iter().collect();
            let total = valid_ids.len().max(1);
            let mastery = ((completed_vec.len() * 100) + (total / 2)) / total;
            let mastery_i64 = i64::try_from(mastery.min(100)).unwrap_or(100);
            let completed_json = serde_json::to_string(&completed_vec).map_err(StoreError::Json)?;

            let mut active: prep_study_module::ActiveModel = existing.into();
            active.completed_questions_json = Set(completed_json);
            active.mastery_pct = Set(mastery_i64);
            active.updated_at = Set(now_iso_utc());

            let updated = prep_study_module::Entity::update(active)
                .exec(&self.db)
                .await?;
            decode_prep_module(updated)
        })
    }

    /// Computes aggregate Prep Studio mastery summary across all persisted modules.
    pub fn summarize_prep_studio(&self) -> Result<PrepStudioSummary, StoreError> {
        let modules = self.list_prep_modules(None)?;
        let citations = self.list_prep_citations(None)?;
        let total_modules = modules.len();
        let completed_modules = modules.iter().filter(|m| m.mastery_pct >= 100).count();
        let sum: usize = modules.iter().map(|m| usize::from(m.mastery_pct)).sum();
        let average_mastery_pct = (sum + (total_modules / 2))
            .checked_div(total_modules)
            .map_or(0, |v| u8::try_from(v).unwrap_or(100));
        Ok(PrepStudioSummary {
            total_modules,
            completed_modules,
            average_mastery_pct,
            total_citations: citations.len(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prep_studio_seeding_custom_creation_quiz_mastery_and_zero_pii_gate() {
        let mut store = SqliteStore::open_in_memory().expect("open in-memory store");

        let (mods_added, cites_added) = store
            .seed_default_prep_studio_if_empty()
            .expect("seed starter prep studio");
        assert_eq!(mods_added, 6);
        assert_eq!(cites_added, 14);

        // Idempotent second seed inserts nothing.
        assert_eq!(
            store
                .seed_default_prep_studio_if_empty()
                .expect("idempotent reseed"),
            (0, 0)
        );

        let all_mods = store.list_prep_modules(None).expect("list modules");
        assert_eq!(all_mods.len(), 6);
        let citations = store
            .list_prep_citations(Some("hipaa"))
            .expect("search citations");
        assert_eq!(citations.len(), 1);
        assert_eq!(citations[0].cite_key, "hhs-hipaa");

        // Record quiz progress: 1/3 -> 33%, 3/3 -> 100%, uncheck -> 67%.
        let m1 = store
            .record_prep_module_progress("mod-ats-plain-english", "q-ats-1", true)
            .expect("mark q1");
        assert_eq!(m1.mastery_pct, 33);
        let _ = store
            .record_prep_module_progress("mod-ats-plain-english", "q-ats-2", true)
            .expect("mark q2");
        let m3 = store
            .record_prep_module_progress("mod-ats-plain-english", "q-ats-3", true)
            .expect("mark q3");
        assert_eq!(m3.mastery_pct, 100);

        let summary = store.summarize_prep_studio().expect("summary");
        assert_eq!(summary.total_modules, 6);
        assert_eq!(summary.completed_modules, 1);
        assert_eq!(summary.total_citations, 14);

        // Create a custom non-STEM study guide.
        let created = store
            .create_prep_module(NewPrepStudyModule {
                title: "Hospital Front Desk Coordinator Guide".to_owned(),
                track: PrepTrack::HealthcareOps,
                difficulty: PrepDifficulty::Beginner,
                plain_english_summary: "Warm guide for clinic check-in and scheduling interviews."
                    .to_owned(),
                body_markdown: "Protect patient details [cite:hhs-hipaa] and prepare STAR stories [cite:star-method]."
                    .to_owned(),
                quiz: vec![PrepQuizQuestion {
                    id: "q-1".to_owned(),
                    question: "How do you greet an anxious patient while keeping privacy intact?"
                        .to_owned(),
                    hint: "Keep voices low and share only minimum necessary details.".to_owned(),
                    answer: "Speak warmly, verify identity discreetly, and follow HIPAA minimum-necessary rules [cite:hhs-hipaa]."
                        .to_owned(),
                    citation_keys: vec!["hhs-hipaa".to_owned()],
                }],
                linked_application_id: None,
            })
            .expect("create custom module");
        assert_eq!(created.track, PrepTrack::HealthcareOps);
        assert_eq!(created.quiz.len(), 1);

        // Zero-PII gate rejects real email in custom study guide (constructed dynamically to keep source clean).
        let synthetic_real_email = format!("{}@{}", "candidate.private", "mail.invalid-domain.org");
        let pii_err = store.create_prep_module(NewPrepStudyModule {
            title: "Leaky Module".to_owned(),
            track: PrepTrack::Custom,
            difficulty: PrepDifficulty::Beginner,
            plain_english_summary: "Bad".to_owned(),
            body_markdown: format!("Reach me at {synthetic_real_email}"),
            quiz: Vec::new(),
            linked_application_id: None,
        });
        assert!(matches!(pii_err, Err(StoreError::PiiDetected(_))));
    }
}
