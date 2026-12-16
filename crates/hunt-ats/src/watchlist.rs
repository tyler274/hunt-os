#![forbid(unsafe_code)]

use std::thread;

use crate::connectors::{fetch_raw_postings, AtsError, DiscoveryTarget, HttpTransport, RawPosting};

/// Watchlist target describing one employer board to poll for new job postings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchlistTarget {
    pub company_id: String,
    pub company_name: String,
    pub ats: String,
    pub board_token: String,
    pub careers_url: String,
    pub keyword_filter: String,
}

/// Result of scanning a single watched company board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchlistScanOutcome {
    Scanned {
        company_id: String,
        endpoint_url: String,
        total_fetched: usize,
        postings: Vec<RawPosting>,
    },
    Skipped {
        company_id: String,
        reason: String,
    },
    Failed {
        company_id: String,
        error: String,
    },
}

/// Read-only public ATS board scanner for HuntOS Company Watchlist monitoring.
#[derive(Debug, Default, Clone, Copy)]
pub struct WatchlistScanner;

impl WatchlistScanner {
    pub fn new() -> Self {
        Self
    }

    /// Resolves a `WatchlistTarget` into a public read-only `DiscoveryTarget` when supported.
    pub fn build_discovery_target(target: &WatchlistTarget) -> Result<DiscoveryTarget, String> {
        let ats = target.ats.trim().to_ascii_lowercase();
        let token = target.board_token.trim();

        match ats.as_str() {
            "greenhouse" => {
                if token.is_empty() {
                    return Err("missing Greenhouse board_token".to_owned());
                }
                Ok(DiscoveryTarget::Greenhouse {
                    board: token.to_owned(),
                })
            }
            "ashby" => {
                if token.is_empty() {
                    return Err("missing Ashby board_token".to_owned());
                }
                Ok(DiscoveryTarget::Ashby {
                    board: token.to_owned(),
                })
            }
            "lever" => {
                if token.is_empty() {
                    return Err("missing Lever board_token".to_owned());
                }
                Ok(DiscoveryTarget::Lever {
                    board: token.to_owned(),
                })
            }
            "workday" | "workday_cxs" => {
                let (tenant, wd, site) =
                    parse_workday_target(&target.careers_url, token).ok_or_else(|| {
                        "Workday careers_url must match https://<tenant>.wd<N>.myworkdayjobs.com/<site>"
                            .to_owned()
                    })?;
                let search_text = first_keyword(&target.keyword_filter).unwrap_or_default();
                Ok(DiscoveryTarget::WorkdayCxs {
                    tenant,
                    wd,
                    site,
                    search_text,
                    limit: 20,
                    offset: 0,
                })
            }
            other => Err(format!(
                "ATS '{other}' has no unauthenticated public JSON board endpoint"
            )),
        }
    }

    /// Scans one watched company board and applies optional comma-separated keyword filtering.
    pub fn scan_one(
        &self,
        transport: &dyn HttpTransport,
        target: &WatchlistTarget,
    ) -> WatchlistScanOutcome {
        let discovery_target = match Self::build_discovery_target(target) {
            Ok(dt) => dt,
            Err(reason) => {
                return WatchlistScanOutcome::Skipped {
                    company_id: target.company_id.clone(),
                    reason,
                };
            }
        };

        let (endpoint_url, fetched) = match fetch_raw_postings(transport, &discovery_target) {
            Ok(pair) => pair,
            Err(err) => {
                return WatchlistScanOutcome::Failed {
                    company_id: target.company_id.clone(),
                    error: format_ats_error(&err),
                };
            }
        };

        let total_fetched = fetched.len();
        let keywords = parse_keywords(&target.keyword_filter);
        let postings = if keywords.is_empty() {
            fetched
        } else {
            fetched
                .into_iter()
                .filter(|p| posting_matches_keywords(p, &keywords))
                .collect()
        };

        WatchlistScanOutcome::Scanned {
            company_id: target.company_id.clone(),
            endpoint_url,
            total_fetched,
            postings,
        }
    }

    /// Scans a batch of watched companies with bounded worker concurrency (`1..=8`).
    pub fn scan_batch(
        &self,
        transport: &(dyn HttpTransport + Sync),
        targets: &[WatchlistTarget],
        max_concurrency: usize,
    ) -> Vec<WatchlistScanOutcome> {
        if targets.is_empty() {
            return Vec::new();
        }
        let workers = max_concurrency.clamp(1, 8).min(targets.len());
        if workers == 1 {
            return targets
                .iter()
                .map(|t| self.scan_one(transport, t))
                .collect();
        }

        let mut results: Vec<WatchlistScanOutcome> = Vec::with_capacity(targets.len());
        for chunk in targets.chunks(workers) {
            let chunk_out: Vec<WatchlistScanOutcome> = thread::scope(|scope| {
                let handles: Vec<_> = chunk
                    .iter()
                    .map(|target| scope.spawn(move || self.scan_one(transport, target)))
                    .collect();
                handles
                    .into_iter()
                    .map(|h| match h.join() {
                        Ok(outcome) => outcome,
                        Err(_) => WatchlistScanOutcome::Failed {
                            company_id: String::new(),
                            error: "scanner worker panicked".to_owned(),
                        },
                    })
                    .collect()
            });
            results.extend(chunk_out);
        }
        results
    }
}

fn format_ats_error(err: &AtsError) -> String {
    err.to_string()
}

fn parse_keywords(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

fn first_keyword(raw: &str) -> Option<String> {
    raw.split(',')
        .map(str::trim)
        .find(|s| !s.is_empty())
        .map(str::to_owned)
}

fn posting_matches_keywords(posting: &RawPosting, keywords: &[String]) -> bool {
    let title = posting.title.to_ascii_lowercase();
    let location = posting.location.to_ascii_lowercase();
    let dept = posting.department.to_ascii_lowercase();
    let desc = posting.description_text.to_ascii_lowercase();
    keywords.iter().any(|kw| {
        title.contains(kw) || location.contains(kw) || dept.contains(kw) || desc.contains(kw)
    })
}

fn parse_workday_target(careers_url: &str, board_token: &str) -> Option<(String, String, String)> {
    let trimmed = careers_url.trim();
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;
    let (before_query, _) = rest.split_once('?').unwrap_or((rest, ""));
    let (host_port, path) = match before_query.find('/') {
        Some(idx) => (&before_query[..idx], &before_query[idx..]),
        None => (before_query, ""),
    };
    let host = host_port.split(':').next()?.trim().to_ascii_lowercase();
    if !host.ends_with("myworkdayjobs.com") && !host.ends_with("myworkday.com") {
        return None;
    }
    let host_labels: Vec<&str> = host.split('.').collect();
    if host_labels.len() < 4 {
        return None;
    }
    let tenant = host_labels[0].to_owned();
    let wd = host_labels[1].to_owned();
    if !wd.starts_with("wd") || !wd[2..].bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }

    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let site_from_url = if segments.len() >= 4 && segments[0] == "wday" && segments[1] == "cxs" {
        Some(segments[3].to_owned())
    } else {
        segments
            .iter()
            .copied()
            .find(|seg| {
                let b = seg.as_bytes();
                !(b.len() == 5
                    && b[0].is_ascii_alphabetic()
                    && b[1].is_ascii_alphabetic()
                    && b[2] == b'-'
                    && b[3].is_ascii_alphabetic()
                    && b[4].is_ascii_alphabetic())
            })
            .map(str::to_owned)
    };

    let site_from_token = board_token
        .split_once('/')
        .map(|(_, s)| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    let site = site_from_url.or(site_from_token)?;
    if tenant.is_empty() || site.is_empty() {
        return None;
    }
    Some((tenant, wd, site))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::{json, Value};

    use super::*;

    struct MockTransport {
        gets: BTreeMap<String, Value>,
        posts: BTreeMap<String, Value>,
    }

    impl MockTransport {
        fn new() -> Self {
            Self {
                gets: BTreeMap::new(),
                posts: BTreeMap::new(),
            }
        }
    }

    impl HttpTransport for MockTransport {
        fn get_json(&self, url: &str, _headers: &[(&str, &str)]) -> Result<Value, AtsError> {
            self.gets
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
            self.posts
                .get(url)
                .cloned()
                .ok_or_else(|| AtsError::HttpStatus {
                    method: "POST",
                    url: url.to_owned(),
                    status: 404,
                })
        }

        fn head_status(&self, _url: &str) -> Result<u16, AtsError> {
            Ok(200)
        }
    }

    #[test]
    fn watchlist_scanner_polls_greenhouse_ashby_lever_workday_and_filters_keywords() {
        let mut transport = MockTransport::new();
        transport.gets.insert(
            "https://boards-api.greenhouse.io/v1/boards/andurilindustries/jobs?content=true"
                .to_owned(),
            json!({
                "jobs": [
                    {
                        "id": 77101,
                        "title": "Senior Rust Systems Engineer",
                        "absolute_url": "https://job-boards.greenhouse.io/andurilindustries/jobs/77101",
                        "location": { "name": "Costa Mesa, CA" },
                        "departments": [{ "name": "Lattice Systems" }]
                    },
                    {
                        "id": 77102,
                        "title": "Facilities Coordinator",
                        "absolute_url": "https://job-boards.greenhouse.io/andurilindustries/jobs/77102",
                        "location": { "name": "Costa Mesa, CA" },
                        "departments": [{ "name": "Operations" }]
                    }
                ]
            }),
        );
        transport.gets.insert(
            "https://api.ashbyhq.com/posting-api/job-board/skydio".to_owned(),
            json!({
                "jobs": [
                    {
                        "id": "ash-101",
                        "title": "Staff Flight Systems Engineer (Rust / C++)",
                        "jobUrl": "https://jobs.ashbyhq.com/skydio/ash-101",
                        "location": "San Mateo, CA",
                        "isRemote": false,
                        "department": "Autonomy"
                    }
                ]
            }),
        );
        transport.gets.insert(
            "https://api.lever.co/v0/postings/zoox?mode=json".to_owned(),
            json!([
                {
                    "id": "lev-501",
                    "text": "Senior Perception GPU Engineer",
                    "hostedUrl": "https://jobs.lever.co/zoox/lev-501",
                    "categories": { "location": "Foster City, CA", "team": "AI Compute" }
                }
            ]),
        );
        transport.posts.insert(
            "https://zeissgroup.wd3.myworkdayjobs.com/wday/cxs/zeissgroup/External/jobs".to_owned(),
            json!({
                "total": 1,
                "jobPostings": [
                    {
                        "title": "Senior Embedded Linux Engineer",
                        "externalPath": "/job/Phoenix/Senior-Embedded-Linux-Engineer_JR-909",
                        "locationsText": "Phoenix, AZ",
                        "bulletFields": ["JR-909"]
                    }
                ]
            }),
        );

        let scanner = WatchlistScanner::new();
        let targets = vec![
            WatchlistTarget {
                company_id: "watch-anduril".to_owned(),
                company_name: "Anduril".to_owned(),
                ats: "greenhouse".to_owned(),
                board_token: "andurilindustries".to_owned(),
                careers_url: "https://job-boards.greenhouse.io/andurilindustries".to_owned(),
                keyword_filter: "rust, systems".to_owned(),
            },
            WatchlistTarget {
                company_id: "watch-skydio".to_owned(),
                company_name: "Skydio".to_owned(),
                ats: "ashby".to_owned(),
                board_token: "skydio".to_owned(),
                careers_url: "https://jobs.ashbyhq.com/skydio".to_owned(),
                keyword_filter: String::new(),
            },
            WatchlistTarget {
                company_id: "watch-zoox".to_owned(),
                company_name: "Zoox".to_owned(),
                ats: "lever".to_owned(),
                board_token: "zoox".to_owned(),
                careers_url: "https://jobs.lever.co/zoox".to_owned(),
                keyword_filter: "gpu".to_owned(),
            },
            WatchlistTarget {
                company_id: "watch-zeiss".to_owned(),
                company_name: "ZEISS".to_owned(),
                ats: "workday".to_owned(),
                board_token: "zeissgroup/External".to_owned(),
                careers_url: "https://zeissgroup.wd3.myworkdayjobs.com/en-US/External".to_owned(),
                keyword_filter: "linux".to_owned(),
            },
            WatchlistTarget {
                company_id: "watch-custom".to_owned(),
                company_name: "Custom Corp".to_owned(),
                ats: "custom".to_owned(),
                board_token: String::new(),
                careers_url: "https://custom.example.com/careers".to_owned(),
                keyword_filter: String::new(),
            },
        ];

        let outcomes = scanner.scan_batch(&transport, &targets, 2);
        assert_eq!(outcomes.len(), 5);

        match &outcomes[0] {
            WatchlistScanOutcome::Scanned {
                total_fetched,
                postings,
                ..
            } => {
                assert_eq!(*total_fetched, 2);
                assert_eq!(postings.len(), 1);
                assert_eq!(postings[0].req_id, "77101");
            }
            other => panic!("expected Greenhouse Scanned, got {other:?}"),
        }
        assert!(matches!(
            &outcomes[1],
            WatchlistScanOutcome::Scanned { postings, .. } if postings.len() == 1
        ));
        assert!(matches!(
            &outcomes[2],
            WatchlistScanOutcome::Scanned { postings, .. } if postings.len() == 1
        ));
        assert!(matches!(
            &outcomes[3],
            WatchlistScanOutcome::Scanned { postings, .. } if postings.len() == 1 && postings[0].req_id == "JR-909"
        ));
        assert!(matches!(&outcomes[4], WatchlistScanOutcome::Skipped { .. }));
    }
}
