#![forbid(unsafe_code)]

pub mod ashby_readiness;
pub mod connectors;
pub mod discovery;
pub mod resume;
pub mod watchlist;

pub use ashby_readiness::{
    check_ashby_readiness, check_ashby_url, classify_required_field, fetch_ashby_posting,
    parse_posting_check, AshbyPostingRef, CandidateFacts, PostingCheck, PostingDetails,
    QuestionKind, ReadinessReport, ReadinessSummary, ReadinessTarget, ReadinessVerdict,
    RequiredField, RequiredFieldClass, DEFAULT_ASHBY_REQUEST_INTERVAL,
};
pub use connectors::{
    fetch_raw_postings, parse_ashby_payload, parse_greenhouse_payload, parse_lever_payload,
    parse_smartrecruiters_payload, parse_usajobs_payload, parse_workday_payload, retry_delay,
    AtsError, AtsProvider, DiscoveryTarget, HttpTransport, RawPosting, UreqTransport,
    UsajobsCredentials, MAX_RETRY_AFTER,
};
pub use discovery::{discover_opportunities, DiscoveryFilter, DiscoveryReport};
pub use resume::{
    analyze_extracted_text, compile_and_verify_resume, inspect_pdf_file, parse_pdfinfo_output,
    sha256_file, sha256_hex, verify_one_page_resume, verify_tailored_claims, ExtractedTextMetrics,
    PageDimensionsPts, ResumeArtifactReport, ResumeCompiler, ResumeGateError, ResumeInspection,
    ResumeVerificationError, TailoredClaims, MIN_RESUME_EXTRACTED_CHARS,
};
pub use watchlist::{WatchlistScanOutcome, WatchlistScanner, WatchlistTarget};

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs;
    use std::path::Path;

    use hunt_domain::{AtsPlatform, EmployerFact, FactGraph, ProjectFact, RoleTrack};
    use serde_json::{json, Value};

    use super::*;
    use crate::resume::compile_and_verify_with_hook;

    struct FixtureTransport {
        get_responses: BTreeMap<String, Value>,
        post_responses: BTreeMap<String, Value>,
        head_statuses: BTreeMap<String, u16>,
    }

    impl FixtureTransport {
        fn new() -> Self {
            Self {
                get_responses: BTreeMap::new(),
                post_responses: BTreeMap::new(),
                head_statuses: BTreeMap::new(),
            }
        }

        fn with_get(mut self, url: &str, body: Value) -> Self {
            self.get_responses.insert(url.to_owned(), body);
            self
        }

        fn with_post(mut self, url: &str, body: Value) -> Self {
            self.post_responses.insert(url.to_owned(), body);
            self
        }

        fn with_head(mut self, url: &str, status: u16) -> Self {
            self.head_statuses.insert(url.to_owned(), status);
            self
        }
    }

    impl HttpTransport for FixtureTransport {
        fn get_json(&self, url: &str, _headers: &[(&str, &str)]) -> Result<Value, AtsError> {
            self.get_responses
                .get(url)
                .cloned()
                .ok_or_else(|| AtsError::HttpStatus {
                    method: "GET",
                    url: url.to_owned(),
                    status: 404,
                })
        }

        fn post_json(
            &self,
            url: &str,
            _body: &Value,
            _headers: &[(&str, &str)],
        ) -> Result<Value, AtsError> {
            self.post_responses
                .get(url)
                .cloned()
                .ok_or_else(|| AtsError::HttpStatus {
                    method: "POST",
                    url: url.to_owned(),
                    status: 404,
                })
        }

        fn head_status(&self, url: &str) -> Result<u16, AtsError> {
            Ok(*self.head_statuses.get(url).unwrap_or(&200))
        }
    }

    fn valid_report() -> ResumeArtifactReport {
        ResumeArtifactReport {
            page_count: 1,
            dimensions: PageDimensionsPts::US_LETTER,
            extracted_chars: 4824,
            has_replacement_glyphs: false,
            has_line_end_hyphenation: false,
        }
    }

    fn sample_fact_graph() -> FactGraph {
        FactGraph {
            skills: vec![
                "Rust".to_owned(),
                "CUDA".to_owned(),
                "TLA+".to_owned(),
                "Kani".to_owned(),
            ],
            employers: vec![EmployerFact {
                organization: "Coda Health".to_owned(),
                title: "Founding Senior Software Engineer".to_owned(),
                date_range: "2026-10..2026-11".to_owned(),
                verified_claims: vec!["TLA+ verified clinical assistant".to_owned()],
            }],
            projects: vec![ProjectFact {
                name: "ElyMalloc".to_owned(),
                repo_url: Some("https://github.com/tyler274/ElyMalloc".to_owned()),
                verified_claims: vec!["Rust memory allocator".to_owned()],
            }],
            verified_claims: vec![],
        }
    }

    #[test]
    fn one_page_gate_accepts_clean_letter_resume_and_rounding_tolerance() {
        assert!(verify_one_page_resume(&valid_report()).is_ok());

        let mut rounded = valid_report();
        rounded.dimensions = PageDimensionsPts {
            width: 611,
            height: 793,
        };
        assert!(verify_one_page_resume(&rounded).is_ok());
    }

    #[test]
    fn one_page_gate_rejects_overflow_size_and_text_defects() {
        let mut two_pages = valid_report();
        two_pages.page_count = 2;
        assert_eq!(
            verify_one_page_resume(&two_pages),
            Err(ResumeGateError::NotSinglePage { found: 2 })
        );

        let mut a4 = valid_report();
        a4.dimensions = PageDimensionsPts {
            width: 595,
            height: 842,
        };
        assert_eq!(
            verify_one_page_resume(&a4),
            Err(ResumeGateError::NonLetterDimensions {
                width: 595,
                height: 842
            })
        );

        let mut garbled = valid_report();
        garbled.has_replacement_glyphs = true;
        assert_eq!(
            verify_one_page_resume(&garbled),
            Err(ResumeGateError::CorruptedGlyphs)
        );

        let mut hyphenated = valid_report();
        hyphenated.has_line_end_hyphenation = true;
        assert_eq!(
            verify_one_page_resume(&hyphenated),
            Err(ResumeGateError::LineEndHyphenation)
        );
    }

    #[test]
    fn pdfinfo_and_text_analyzers_detect_defects_accurately() {
        let info = "Pages:          1\nPage size:      612.00 x 792.00 pts (letter)\n";
        let (pages, dims) = parse_pdfinfo_output(info).expect("valid pdfinfo");
        assert_eq!(pages, 1);
        assert_eq!(dims, PageDimensionsPts::US_LETTER);

        let cid = analyze_extracted_text("Hello world (cid:42) broken font");
        assert!(cid.has_replacement_glyphs);

        let fffd = analyze_extracted_text("Broken \u{FFFD} char");
        assert!(fffd.has_replacement_glyphs);

        let hyphen = analyze_extracted_text("Engineered a distrib-\nuted runtime");
        assert!(hyphen.has_line_end_hyphenation);

        let soft_hyphen = analyze_extracted_text("Soft\u{00AD}hyphenated");
        assert!(soft_hyphen.has_line_end_hyphenation);

        let clean = analyze_extracted_text("Systems Engineer - Rust & CUDA\nBuilt allocator");
        assert!(!clean.has_replacement_glyphs);
        assert!(!clean.has_line_end_hyphenation);
    }

    #[test]
    fn sha256_matches_nist_standard_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn compile_gate_rejects_ungrounded_claims_and_base_resume_mutation() {
        let graph = sample_fact_graph();
        let bad_claims = TailoredClaims {
            employers: vec!["Unverified Corp".to_owned()],
            projects: vec!["ElyMalloc".to_owned()],
            skills: vec!["Rust".to_owned(), "COBOL".to_owned()],
        };
        let err = verify_tailored_claims(
            &graph,
            &bad_claims.employers,
            &bad_claims.projects,
            &bad_claims.skills,
        )
        .expect_err("ungrounded claims must fail closed");
        assert!(matches!(
            err,
            ResumeVerificationError::UngroundedClaims { claims }
            if claims == vec!["COBOL".to_owned(), "Unverified Corp".to_owned()]
        ));

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let tmp =
            std::env::temp_dir().join(format!("hunt-ats-resume-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&tmp).expect("create temp dir");
        let base_tex = tmp.join("resume.tex");
        let tailored_tex = tmp.join("tailored.tex");
        let out_pdf = tmp.join("tailored.pdf");
        fs::write(&base_tex, "immutable base resume content").expect("write base");
        fs::write(&tailored_tex, "tailored variant").expect("write tailored");

        let valid_claims = TailoredClaims {
            employers: vec!["Coda Health".to_owned()],
            projects: vec!["ElyMalloc".to_owned()],
            skills: vec!["Rust".to_owned(), "CUDA".to_owned()],
        };

        // Simulate a buggy compiler that mutates base_source_path -> MUST fail closed.
        let mutated_err = compile_and_verify_with_hook(
            ResumeCompiler::Tectonic,
            &tailored_tex,
            &out_pdf,
            &base_tex,
            &graph,
            &valid_claims,
            |_compiler, _src, out| {
                fs::write(&base_tex, "CORRUPTED BASE").expect("mutate base");
                fs::write(out, b"%PDF-1.5").expect("write pdf");
                Ok(())
            },
            |_pdf| {
                Ok(ResumeInspection {
                    path: out_pdf.clone(),
                    report: valid_report(),
                    sha256: sha256_hex(b"%PDF-1.5"),
                    file_bytes: 8,
                })
            },
        )
        .expect_err("modified base file must be rejected");
        assert!(matches!(
            mutated_err,
            ResumeVerificationError::BaseResumeModified { .. }
        ));

        // Clean compile with untouched base succeeds.
        fs::write(&base_tex, "immutable base resume content").expect("restore base");
        let inspection = compile_and_verify_with_hook(
            ResumeCompiler::Typst,
            &tailored_tex,
            &out_pdf,
            &base_tex,
            &graph,
            &valid_claims,
            |_compiler, _src, out| {
                fs::write(out, b"%PDF-1.5 clean").expect("write pdf");
                Ok(())
            },
            |pdf: &Path| {
                Ok(ResumeInspection {
                    path: pdf.to_path_buf(),
                    report: valid_report(),
                    sha256: sha256_hex(b"%PDF-1.5 clean"),
                    file_bytes: 14,
                })
            },
        )
        .expect("valid compile and verification succeeds");
        assert_eq!(inspection.report.page_count, 1);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn provider_capabilities_reflect_public_api_support() {
        assert!(AtsProvider::WorkdayCxs.supports_public_readonly_api());
        assert!(AtsProvider::Greenhouse.supports_public_readonly_api());
        assert!(AtsProvider::Ashby.supports_public_readonly_api());
        assert!(AtsProvider::Lever.supports_public_readonly_api());
        assert!(AtsProvider::SmartRecruiters.supports_public_readonly_api());
        assert!(AtsProvider::Usajobs.supports_public_readonly_api());
        assert!(!AtsProvider::Oxide.supports_public_readonly_api());
        assert!(AtsProvider::Greenhouse.requires_human_submit_gate());
        assert!(AtsProvider::Ashby.requires_human_submit_gate());
    }

    #[test]
    fn all_six_ats_connectors_parse_filter_and_deduplicate_deterministically() {
        // 1. Greenhouse (with excluded Req ID and liveness filtering)
        let gh_target = DiscoveryTarget::Greenhouse {
            board: "anthropic".to_owned(),
        };
        let gh_url = gh_target.endpoint_url().expect("gh url");
        let gh_transport = FixtureTransport::new()
            .with_get(
                &gh_url,
                json!({
                    "jobs": [
                        {
                            "id": 5001,
                            "requisition_id": "GH-5001",
                            "title": "Systems Engineer, Rust Runtime",
                            "absolute_url": "https://job-boards.greenhouse.io/anthropic/jobs/5001",
                            "location": { "name": "San Francisco, CA (Remote)" },
                            "departments": [{ "name": "Infrastructure" }],
                            "updated_at": "2026-12-14T12:00:00Z",
                            "content": "<p>Build sandboxed Rust runtimes.</p>"
                        },
                        {
                            "id": 5002,
                            "requisition_id": "GH-5002",
                            "title": "Systems Engineer, Already Applied",
                            "absolute_url": "https://job-boards.greenhouse.io/anthropic/jobs/5002",
                            "location": { "name": "San Francisco, CA" },
                            "departments": [{ "name": "Infrastructure" }],
                            "content": "<p>Duplicate req.</p>"
                        },
                        {
                            "id": 5003,
                            "requisition_id": "GH-5003",
                            "title": "Systems Engineer, Dead Posting",
                            "absolute_url": "https://job-boards.greenhouse.io/anthropic/jobs/5003",
                            "location": { "name": "Seattle, WA" },
                            "departments": [{ "name": "Infrastructure" }],
                            "content": "<p>Closed role.</p>"
                        }
                    ]
                }),
            )
            .with_head("https://job-boards.greenhouse.io/anthropic/jobs/5001", 200)
            .with_head("https://job-boards.greenhouse.io/anthropic/jobs/5003", 404);

        let mut excluded = BTreeSet::new();
        excluded.insert("gh-5002".to_owned());
        let gh_report = discover_opportunities(
            &gh_transport,
            &gh_target,
            &DiscoveryFilter {
                query: Some("Systems".to_owned()),
                excluded_req_ids: excluded,
                verify_liveness: true,
                ..DiscoveryFilter::default()
            },
        )
        .expect("greenhouse discovery");
        assert_eq!(gh_report.fetched_raw, 3);
        assert_eq!(gh_report.excluded_by_req_id, 1);
        assert_eq!(gh_report.excluded_by_liveness, 1);
        assert_eq!(gh_report.opportunities.len(), 1);
        assert_eq!(gh_report.opportunities[0].ats, AtsPlatform::Greenhouse);
        assert_eq!(gh_report.opportunities[0].req_id, "GH-5001");
        assert!(gh_report.opportunities[0].remote_eligible);

        // 2. Ashby
        let ashby_target = DiscoveryTarget::Ashby {
            board: "nextdata".to_owned(),
        };
        let ashby_url = ashby_target.endpoint_url().expect("ashby url");
        let ashby_transport = FixtureTransport::new().with_get(
            &ashby_url,
            json!({
                "jobs": [{
                    "id": "5ffeb13d-0266",
                    "title": "Senior AI Agent Engineer",
                    "location": "San Francisco, CA",
                    "isRemote": true,
                    "jobUrl": "https://jobs.ashbyhq.com/nextdata/5ffeb13d-0266",
                    "department": "AI Platform",
                    "compensation": { "compensationTierSummary": "$200k-$260k" },
                    "descriptionPlain": "MCP tool-calling agents"
                }]
            }),
        );
        let ashby_report =
            discover_opportunities(&ashby_transport, &ashby_target, &DiscoveryFilter::default())
                .expect("ashby discovery");
        assert_eq!(ashby_report.opportunities.len(), 1);
        assert_eq!(ashby_report.opportunities[0].ats, AtsPlatform::Ashby);
        assert_eq!(
            ashby_report.opportunities[0].track,
            RoleTrack::AiAgentsAndMl
        );
        assert_eq!(
            ashby_report.opportunities[0].kind.compensation_display(),
            "$200k-$260k"
        );

        // 3. Lever
        let lever_target = DiscoveryTarget::Lever {
            board: "mistral".to_owned(),
        };
        let lever_url = lever_target.endpoint_url().expect("lever url");
        let lever_transport = FixtureTransport::new().with_get(
            &lever_url,
            json!([{
                "id": "lev-99",
                "text": "GPU Kernel Engineer",
                "hostedUrl": "https://jobs.lever.co/mistral/lev-99",
                "workplaceType": "remote",
                "categories": { "location": "Palo Alto, CA", "team": "Inference" },
                "salaryRange": { "min": 180000, "max": 280000, "currency": "USD" },
                "descriptionPlain": "CUDA kernel optimization"
            }]),
        );
        let lever_report =
            discover_opportunities(&lever_transport, &lever_target, &DiscoveryFilter::default())
                .expect("lever discovery");
        assert_eq!(lever_report.opportunities.len(), 1);
        assert_eq!(lever_report.opportunities[0].ats, AtsPlatform::Lever);
        assert_eq!(
            lever_report.opportunities[0].track,
            RoleTrack::GpuAndSilicon
        );
        assert!(lever_report.opportunities[0].remote_eligible);

        // 4. Workday CXS
        let wd_target = DiscoveryTarget::parse_workday_board(
            "nvidia:wd5:NVIDIAExternalCareerSite",
            "compiler".to_owned(),
            20,
        )
        .expect("valid workday spec");
        let wd_url = wd_target.endpoint_url().expect("wd url");
        assert_eq!(
            wd_url,
            "https://nvidia.wd5.myworkdayjobs.com/wday/cxs/nvidia/NVIDIAExternalCareerSite/jobs"
        );
        let wd_transport = FixtureTransport::new().with_post(
            &wd_url,
            json!({
                "total": 1,
                "jobPostings": [{
                    "title": "Senior CUDA Compiler Engineer",
                    "externalPath": "/job/US-CA-Santa-Clara/Senior-CUDA-Compiler_JR2029015",
                    "locationsText": "US, CA, Santa Clara",
                    "postedOn": "Posted Today",
                    "bulletFields": ["JR2029015"]
                }]
            }),
        );
        let wd_report =
            discover_opportunities(&wd_transport, &wd_target, &DiscoveryFilter::default())
                .expect("workday discovery");
        assert_eq!(wd_report.opportunities.len(), 1);
        assert_eq!(wd_report.opportunities[0].ats, AtsPlatform::Workday);
        assert_eq!(wd_report.opportunities[0].req_id, "JR2029015");
        assert_eq!(wd_report.opportunities[0].id.as_str(), "nvidia-jr2029015");

        // 5. SmartRecruiters
        let sr_target = DiscoveryTarget::SmartRecruiters {
            board: "visa".to_owned(),
            query: Some("rust".to_owned()),
            limit: 10,
            offset: 0,
        };
        let sr_url = sr_target.endpoint_url().expect("sr url");
        let sr_transport = FixtureTransport::new().with_get(
            &sr_url,
            json!({
                "totalFound": 1,
                "content": [{
                    "id": "74400001",
                    "refNumber": "REF-88412",
                    "name": "Staff Cloud Platform Engineer",
                    "location": { "city": "Austin", "region": "TX", "country": "us", "remote": true },
                    "department": { "label": "Platform Infrastructure" },
                    "releasedDate": "2026-12-10T00:00:00Z"
                }]
            }),
        );
        let sr_report =
            discover_opportunities(&sr_transport, &sr_target, &DiscoveryFilter::default())
                .expect("smartrecruiters discovery");
        assert_eq!(sr_report.opportunities.len(), 1);
        assert_eq!(sr_report.opportunities[0].ats, AtsPlatform::SmartRecruiters);
        assert_eq!(sr_report.opportunities[0].req_id, "REF-88412");
        assert!(sr_report.opportunities[0].remote_eligible);

        // 6. USAJOBS
        let usa_target = DiscoveryTarget::Usajobs {
            query: "computer scientist".to_owned(),
            location: Some("Remote".to_owned()),
            results_per_page: 10,
        };
        let usa_url = usa_target.endpoint_url().expect("usa url");
        let usa_transport = FixtureTransport::new().with_get(
            &usa_url,
            json!({
                "SearchResult": {
                    "SearchResultItems": [{
                        "MatchedObjectId": "812345600",
                        "MatchedObjectDescriptor": {
                            "PositionID": "NIH-26-CS-001",
                            "PositionTitle": "Bioinformatics & Clinical AI Scientist",
                            "OrganizationName": "National Institutes of Health",
                            "DepartmentName": "Department of Health and Human Services",
                            "PositionLocationDisplay": "Location Negotiable After Selection, US",
                            "PositionURI": "https://www.usajobs.gov/job/812345600",
                            "PositionRemuneration": [{
                                "MinimumRange": "142000",
                                "MaximumRange": "185000",
                                "RateIntervalCode": "PA"
                            }],
                            "UserArea": {
                                "Details": {
                                    "JobSummary": "Zero-PHI clinical genomics infrastructure",
                                    "TeleworkEligible": true
                                }
                            }
                        }
                    }]
                }
            }),
        );
        let usa_report =
            discover_opportunities(&usa_transport, &usa_target, &DiscoveryFilter::default())
                .expect("usajobs discovery");
        assert_eq!(usa_report.opportunities.len(), 1);
        assert_eq!(usa_report.opportunities[0].ats, AtsPlatform::Usajobs);
        assert_eq!(
            usa_report.opportunities[0].track,
            RoleTrack::HealthcareAndGenomics
        );
        assert!(usa_report.opportunities[0].remote_eligible);
    }

    #[test]
    fn malformed_ats_payloads_preserve_typed_errors() {
        let gh_err = parse_greenhouse_payload("anthropic", &json!({ "wrong": [] }))
            .expect_err("missing jobs array must fail");
        assert!(matches!(
            gh_err,
            AtsError::MalformedResponse {
                provider: "greenhouse",
                ..
            }
        ));

        let lever_err = parse_lever_payload("mistral", &json!({ "not_an_array": true }))
            .expect_err("non-array lever payload must fail");
        assert!(matches!(
            lever_err,
            AtsError::MalformedResponse {
                provider: "lever",
                ..
            }
        ));

        let usa_err =
            parse_usajobs_payload(&json!({})).expect_err("missing SearchResult must fail");
        assert!(matches!(
            usa_err,
            AtsError::MalformedResponse {
                provider: "usajobs",
                ..
            }
        ));

        let wd_bad = DiscoveryTarget::parse_workday_board("nvidia-only", String::new(), 10)
            .expect_err("invalid workday format must fail");
        assert!(matches!(
            wd_bad,
            AtsError::InvalidTarget { field: "board", .. }
        ));
    }
}
