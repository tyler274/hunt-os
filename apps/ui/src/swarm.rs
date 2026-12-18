//! Pure model behind the **Swarm** view.
//!
//! The view renders one board export document. It is not a second store: the
//! file is a snapshot, filtering never writes back, and this module does not
//! open a database or talk to the board.

use serde::Deserialize;

/// One board export: roster, leases, every message, and the mention graph.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct BoardExport {
    #[serde(default)]
    pub status: Option<String>,
    pub agents: Vec<ExportAgent>,
    pub claims: Vec<ExportClaim>,
    pub stale_claims: Vec<ExportClaim>,
    pub messages: Vec<ExportMessage>,
    pub edges: Vec<ExportEdge>,
}

/// One registered agent from the export roster.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ExportAgent {
    pub agent: String,
    pub harness: String,
    pub role: String,
    pub state: String,
    pub last_seen: i64,
}

/// One lease. Stale leases arrive in their own list.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ExportClaim {
    pub resource: String,
    pub agent: String,
    pub expires_at: i64,
    pub note: String,
}

/// One post, already in sequence order.
///
/// `created_at` matches `hunt board export`. The `at` alias keeps the short
/// fixture shape used by host tests.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ExportMessage {
    pub seq: u64,
    #[serde(alias = "at")]
    pub created_at: i64,
    pub from: String,
    pub topic: String,
    pub to: Option<String>,
    #[serde(deserialize_with = "deserialize_kind")]
    pub kind: String,
    pub body: String,
}

/// One weighted mention edge.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ExportEdge {
    pub from: String,
    pub to: String,
    pub count: u64,
    pub last_seq: u64,
}

impl BoardExport {
    /// Parse a `hunt board export` document.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        serde_json::from_slice(bytes).map_err(|error| format!("board export: {error}"))
    }

    /// Posts at or before `cutoff`, optionally narrowed to one agent.
    ///
    /// A direct message stays when the agent is either side. A broadcast stays
    /// for every agent, because everyone on the board can read it.
    pub fn feed(&self, agent: Option<&str>, cutoff: u64) -> Vec<&ExportMessage> {
        self.messages
            .iter()
            .filter(|message| message.seq <= cutoff)
            .filter(|message| match agent {
                None => true,
                Some(agent) => {
                    message.from == agent
                        || message.to.as_deref() == Some(agent)
                        || message.to.is_none()
                }
            })
            .collect()
    }

    /// Mention edges whose last mention is at or before `cutoff`.
    ///
    /// The export has no per-sequence weights. An edge with no post at or
    /// before the cutoff is omitted; the caller dims that case rather than
    /// inventing a count.
    pub fn edges_through(&self, cutoff: u64) -> Vec<&ExportEdge> {
        self.edges
            .iter()
            .filter(|edge| edge.last_seq <= cutoff)
            .collect()
    }

    /// Highest sequence in the export, or zero when it has no posts.
    pub fn max_seq(&self) -> u64 {
        self.messages
            .iter()
            .map(|message| message.seq)
            .max()
            .unwrap_or(0)
    }
}

/// `kind` is a string for notes and requests, and an object for replies.
fn deserialize_kind<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::String(kind) => kind,
        serde_json::Value::Object(map) if map.contains_key("reply") => "reply".to_owned(),
        other => other.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::BoardExport;

    const EXPORT: &str = r#"{
      "status": "export",
      "agents": [
        {"agent": "cli-a", "harness": "shell", "role": "worker", "state": "active", "last_seen": 10},
        {"agent": "mcp-b", "harness": "mcp", "role": "worker", "state": "waiting", "last_seen": 20}
      ],
      "claims": [
        {"resource": "apply:example", "agent": "mcp-b", "expires_at": 90, "note": ""}
      ],
      "stale_claims": [
        {"resource": "tracker", "agent": "cli-a", "expires_at": 5, "note": "left behind"}
      ],
      "messages": [
        {"seq": 1, "created_at": 11, "from": "cli-a", "topic": "work", "to": "mcp-b", "kind": "request", "body": "@mcp-b check"},
        {"seq": 2, "created_at": 12, "from": "mcp-b", "topic": "work", "to": null, "kind": "note", "body": "broadcast"},
        {"seq": 3, "created_at": 13, "from": "cli-a", "topic": "work", "to": "cli-a", "kind": {"reply": {"to": 1}}, "body": "note to self"}
      ],
      "edges": [
        {"from": "cli-a", "to": "mcp-b", "count": 2, "last_seq": 1}
      ]
    }"#;

    fn export() -> BoardExport {
        BoardExport::parse(EXPORT.as_bytes()).expect("fixture parses")
    }

    #[test]
    fn export_keeps_roster_stale_leases_and_edges() {
        let export = export();
        assert_eq!(export.status.as_deref(), Some("export"));
        assert_eq!(export.agents.len(), 2);
        assert_eq!(export.claims[0].resource, "apply:example");
        assert_eq!(export.stale_claims[0].agent, "cli-a");
        assert_eq!(export.edges[0].count, 2);
        assert_eq!(export.messages[2].kind, "reply");
        assert_eq!(export.messages[0].created_at, 11);
        assert_eq!(export.max_seq(), 3);
    }

    #[test]
    fn agent_filter_keeps_broadcasts_and_both_sides() {
        let export = export();
        let feed: Vec<u64> = export
            .feed(Some("mcp-b"), u64::MAX)
            .iter()
            .map(|message| message.seq)
            .collect();
        assert_eq!(feed, vec![1, 2]);
        assert!(export
            .feed(Some("cli-a"), u64::MAX)
            .iter()
            .any(|message| message.seq == 2));
        let only_direct: Vec<u64> = export
            .feed(Some("nobody"), u64::MAX)
            .iter()
            .map(|message| message.seq)
            .collect();
        assert_eq!(only_direct, vec![2]);
    }

    #[test]
    fn cutoff_replays_posts_and_drops_later_edges() {
        let export = export();
        assert_eq!(export.feed(None, 1).len(), 1);
        assert_eq!(export.edges_through(0).len(), 0);
        assert_eq!(export.edges_through(1)[0].to, "mcp-b");
    }

    #[test]
    fn malformed_export_is_an_error() {
        assert!(BoardExport::parse(b"[]").is_err());
    }

    #[test]
    fn short_fixture_alias_still_parses() {
        let raw = r#"{"seq":4,"at":1,"from":"a","topic":"t","to":null,"kind":"note","body":""}"#;
        let message: super::ExportMessage = serde_json::from_str(raw).expect("message shape");
        assert_eq!(message.created_at, 1);
        assert_eq!(message.kind, "note");
    }
}
