#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use hunt_domain::Opportunity;
use hunt_search::SearchDocument;

/// Builds the hybrid-search document for one ledger opportunity.
pub fn opportunity_search_document(opp: &Opportunity) -> SearchDocument {
    let status = opp.status.as_tracker_str().to_owned();
    let ats = opp.ats.as_str().to_ascii_lowercase();
    let track = opp.track.as_str().to_owned();
    let mut facets = BTreeMap::new();
    facets.insert("status".to_owned(), vec![status.clone()]);
    facets.insert("ats".to_owned(), vec![ats.clone()]);
    facets.insert("track".to_owned(), vec![track.clone()]);

    SearchDocument {
        id: opp.id.as_str().to_owned(),
        kind: "opportunity".to_owned(),
        title: format!("{} — {}", opp.company_name, opp.role),
        subtitle: format!("{} · {} · {}", opp.location, opp.ats.as_str(), status),
        body: format!(
            "Req {} | Track {} | Wave {} | Resume {} | {}",
            opp.req_id, track, opp.wave, opp.resume, opp.notes
        ),
        tags: vec![
            opp.company_slug.as_str().to_owned(),
            opp.req_id.clone(),
            ats,
            track,
        ],
        facets,
    }
}
