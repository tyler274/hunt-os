#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum BoardError {
    #[error("invalid board field: {0}")]
    Invalid(&'static str),
    #[error("agent is not registered")]
    UnknownAgent,
    #[error("reply target not visible or not in this topic")]
    InvalidReply,
    #[error("dedupe key was already used for another message")]
    DedupeConflict,
    /// `Kill` or `SetModel` was not issued by the owner or the coordinator.
    #[error("caller cannot change this member")]
    NotAuthorized,
    /// A killed member cannot rejoin, post, or be revived.
    #[error("agent is killed")]
    Killed,
}

macro_rules! key {
    ($name:ident, $max:literal, $extra:literal) => {
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String")]
        pub struct $name(String);
        impl $name {
            pub fn parse(raw: impl AsRef<str>) -> Result<Self, BoardError> {
                let raw = raw.as_ref();
                if raw.is_empty()
                    || raw.len() > $max
                    || !raw.chars().all(|c| {
                        c.is_ascii_alphanumeric() || "._-".contains(c) || $extra.contains(c)
                    })
                {
                    return Err(BoardError::Invalid(stringify!($name)));
                }
                Ok(Self(raw.to_owned()))
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
        impl TryFrom<String> for $name {
            type Error = BoardError;
            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::parse(value)
            }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}
key!(AgentId, 64, "");
key!(Topic, 128, ":/");
key!(ResourceKey, 512, ":/");

impl AgentId {
    /// Reserved roster name for the coordinator. It is not a registered worker.
    pub const COORDINATOR: &'static str = "coordinator";

    pub fn coordinator() -> Self {
        Self(Self::COORDINATOR.to_owned())
    }

    pub fn is_coordinator(&self) -> bool {
        self.0 == Self::COORDINATOR
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "i64")]
pub struct Seq(i64);
impl Seq {
    pub fn get(self) -> i64 {
        self.0
    }
}
impl TryFrom<i64> for Seq {
    type Error = BoardError;
    fn try_from(n: i64) -> Result<Self, Self::Error> {
        if n > 0 {
            Ok(Self(n))
        } else {
            Err(BoardError::Invalid("seq"))
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum MessageKind {
    #[default]
    Note,
    Request,
    Reply {
        to: Seq,
    },
}

/// Roster lifecycle. The board records the state; it never starts a process.
/// `killed` is terminal. A mention of a `stopped` agent is a wake signal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    #[default]
    Active,
    Waiting,
    Stopped,
    Killed,
}

impl AgentState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Waiting => "waiting",
            Self::Stopped => "stopped",
            Self::Killed => "killed",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, BoardError> {
        match raw {
            "active" => Ok(Self::Active),
            "waiting" => Ok(Self::Waiting),
            "stopped" => Ok(Self::Stopped),
            "killed" => Ok(Self::Killed),
            _ => Err(BoardError::Invalid("state")),
        }
    }

    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Killed)
    }
}

/// How a worker's files relate to the process that spawned it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceMode {
    /// Use the spawning process's workspace.
    #[default]
    Inherit,
    /// Share one checkout with other workers.
    Share,
    /// Work on a disjoint branch or worktree.
    Branch,
}

impl WorkspaceMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inherit => "inherit",
            Self::Share => "share",
            Self::Branch => "branch",
        }
    }

    pub fn parse(value: &str) -> Result<Self, BoardError> {
        match value {
            "inherit" => Ok(Self::Inherit),
            "share" => Ok(Self::Share),
            "branch" => Ok(Self::Branch),
            _ => Err(BoardError::Invalid("workspace_mode")),
        }
    }
}

/// Who may change a member's model or end its life.
/// The coordinator may act on anyone. An owner may act on itself or a worker
/// whose `spawned_by` is that owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case", deny_unknown_fields)]
pub enum MemberAuthority {
    Coordinator { caller: AgentId },
    Owner { caller: AgentId },
}

impl MemberAuthority {
    /// `None` caller is the coordinator. A named caller is an owner.
    pub fn parse(caller: Option<AgentId>) -> Self {
        match caller {
            None => Self::Coordinator {
                caller: AgentId::coordinator(),
            },
            Some(caller) => Self::Owner { caller },
        }
    }

    pub fn caller(&self) -> &AgentId {
        match self {
            Self::Coordinator { caller } | Self::Owner { caller } => caller,
        }
    }

    /// Coordinator, the target itself, or the agent recorded as `spawned_by`.
    pub fn permits(&self, target: &AgentId, spawned_by: Option<&str>) -> bool {
        match self {
            Self::Coordinator { .. } => true,
            Self::Owner { caller } => {
                caller == target || spawned_by.is_some_and(|owner| owner == caller.as_str())
            }
        }
    }
}

/// Topic every [`BoardCommand::Brief`] is posted on.
pub const BRIEF_TOPIC: &str = "brief";

/// Body of the public post a brief becomes: the worker's mention, its role, then the text.
pub fn brief_body(worker: &AgentId, role: &str, body: &str) -> String {
    format!("@{worker} ({role}): {body}")
}

pub const MAX_PAGE_SIZE: u16 = 200;

fn default_limit() -> u16 {
    50
}
fn default_ttl() -> u32 {
    900
}

/// One command for every client. JSON field names are the public contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum BoardCommand {
    /// Register or refresh an identity without resetting its inbox cursor.
    /// `state` defaults to active; it never touches the agent's claims.
    /// A killed agent cannot rejoin.
    Join {
        agent: AgentId,
        harness: String,
        role: String,
        #[serde(default)]
        state: AgentState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace_mode: Option<WorkspaceMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace_path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        spawned_by: Option<AgentId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fork_from: Option<AgentId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parked_on: Option<Seq>,
    },
    /// Name the board. Any caller that can reach the store may set it.
    SetTitle { title: String },
    /// Change a member's model. Only its owner or the coordinator may do so.
    SetModel {
        authority: MemberAuthority,
        target: AgentId,
        model: String,
    },
    /// End a member. Only its owner or the coordinator may do so. Terminal.
    Kill {
        authority: MemberAuthority,
        target: AgentId,
    },
    /// Post a public request on topic `brief` naming a registered worker.
    /// The body starts with `@worker (role): `, so the worker's next read reports a mention.
    Brief {
        agent: AgentId,
        worker: AgentId,
        role: String,
        body: String,
    },
    /// Send up to 8192 bytes to a registered recipient, or broadcast with `to: None`.
    /// A deduplication key is unique per sender.
    Post {
        from: AgentId,
        topic: Topic,
        to: Option<AgentId>,
        #[serde(default)]
        kind: MessageKind,
        body: String,
        dedupe_key: Option<String>,
    },
    /// Read up to 200 messages after optionally acknowledging a visible sequence.
    /// A topic filter cannot be combined with an acknowledgment.
    /// `since` pages without moving the stored cursor. `seqs` fetches those
    /// sequences in order and cannot be combined with `ack_through`, `since`,
    /// or `topic`. Both still honor `limit` and `mentions_only`. A read that
    /// returns messages records the highest of them as `last_read_seq`.
    Read {
        agent: AgentId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ack_through: Option<Seq>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        topic: Option<Topic>,
        /// Return messages with `seq` greater than this cursor. Does not move
        /// the stored inbox cursor. `0` is not a sequence; omit `since` to
        /// follow the stored cursor.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since: Option<Seq>,
        /// Fetch these sequences in order, ignoring the inbox cursor.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        seqs: Vec<Seq>,
        /// When set, return only messages that mention `agent` or `@all`.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        mentions_only: bool,
        #[serde(default = "default_limit")]
        limit: u16,
    },
    /// Acquire or renew all requested keys for 1–14,400 seconds, or acquire none.
    Claim {
        agent: AgentId,
        resources: Vec<ResourceKey>,
        #[serde(default = "default_ttl")]
        ttl_secs: u32,
        #[serde(default)]
        note: String,
    },
    /// Release only keys held by this agent.
    Release {
        agent: AgentId,
        resources: Vec<ResourceKey>,
    },
    /// Delete the listed claims whose lease has ended, whoever held them.
    /// A live claim is never deleted.
    Reap {
        agent: AgentId,
        resources: Vec<ResourceKey>,
    },
    /// List registered agents, unexpired leases and expired leases still on file,
    /// without reading any inbox.
    Status,
    /// Return who mentioned whom, weighted by distinct posts.
    Graph,
    /// Return the roster, leases, every message and the mention graph as one
    /// document. It contains no path to the database.
    Export,
}

/// One directed mention, weighted by the posts that created it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardEdge {
    /// Agent that wrote the mention.
    pub from: AgentId,
    /// Registered agent named in the post.
    pub to: AgentId,
    /// Posts from `from` that mentioned `to`.
    pub count: u64,
    /// Sequence of the latest post that created this edge.
    pub last_seq: Seq,
}

impl BoardCommand {
    pub fn validate(&self) -> Result<(), BoardError> {
        fn text(field: &'static str, value: &str, max: usize) -> Result<(), BoardError> {
            if value.trim().is_empty() || value.len() > max {
                return Err(BoardError::Invalid(field));
            }
            Ok(())
        }
        match self {
            Self::Join {
                agent,
                harness,
                role,
                state,
                model,
                workspace_path,
                spawned_by,
                fork_from,
                ..
            } => {
                if agent.is_coordinator() || state.is_terminal() {
                    return Err(BoardError::Invalid("agent"));
                }
                text("harness", harness, 128)?;
                text("role", role, 128)?;
                if let Some(model) = model {
                    text("model", model, 128)?;
                }
                if let Some(path) = workspace_path {
                    text("workspace_path", path, 512)?;
                }
                if spawned_by.as_ref().is_some_and(AgentId::is_coordinator) {
                    return Err(BoardError::Invalid("spawned_by"));
                }
                if fork_from.as_ref().is_some_and(AgentId::is_coordinator) {
                    return Err(BoardError::Invalid("fork_from"));
                }
            }
            Self::SetTitle { title } => text("title", title, 128)?,
            Self::SetModel { model, target, .. } => {
                if target.is_coordinator() {
                    return Err(BoardError::Invalid("target"));
                }
                text("model", model, 128)?;
            }
            Self::Kill { target, .. } => {
                if target.is_coordinator() {
                    return Err(BoardError::Invalid("target"));
                }
            }
            Self::Brief {
                worker, role, body, ..
            } => {
                text("role", role, 128)?;
                text("body", body, 8192)?;
                text("body", &brief_body(worker, role, body), 8192)?;
            }
            Self::Post {
                body, dedupe_key, ..
            } => {
                text("body", body, 8192)?;
                if let Some(key) = dedupe_key {
                    text("dedupe_key", key, 128)?;
                }
            }
            Self::Read {
                topic,
                ack_through,
                since,
                seqs,
                limit,
                ..
            } => {
                if !(1..=MAX_PAGE_SIZE).contains(limit) {
                    return Err(BoardError::Invalid("limit"));
                }
                if topic.is_some() && ack_through.is_some() {
                    return Err(BoardError::Invalid("ack_through"));
                }
                if !seqs.is_empty() && (ack_through.is_some() || since.is_some() || topic.is_some())
                {
                    return Err(BoardError::Invalid("seqs"));
                }
                if seqs.len() > usize::from(MAX_PAGE_SIZE) {
                    return Err(BoardError::Invalid("seqs"));
                }
            }
            Self::Claim { resources, .. }
            | Self::Release { resources, .. }
            | Self::Reap { resources, .. } => {
                if !(1..=64).contains(&resources.len())
                    || resources
                        .iter()
                        .collect::<std::collections::BTreeSet<_>>()
                        .len()
                        != resources.len()
                {
                    return Err(BoardError::Invalid("resources"));
                }
                if let Self::Claim { ttl_secs, note, .. } = self {
                    if !(1..=14400).contains(ttl_secs) {
                        return Err(BoardError::Invalid("ttl_secs"));
                    }
                    if note.len() > 512 {
                        return Err(BoardError::Invalid("note"));
                    }
                }
            }
            Self::Status | Self::Graph | Self::Export => {}
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardAgent {
    pub agent: AgentId,
    pub harness: String,
    pub role: String,
    pub state: AgentState,
    pub last_seen: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub workspace_mode: WorkspaceMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawned_by: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_from: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parked_on: Option<Seq>,
    /// Highest sequence a read returned to this member. Not the inbox cursor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_read_seq: Option<Seq>,
    /// Sequence of this member's latest post.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_post_seq: Option<Seq>,
    /// Unix seconds of this member's latest post.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_post_time: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardClaim {
    pub resource: ResourceKey,
    pub agent: AgentId,
    pub expires_at: i64,
    pub note: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardMessage {
    pub seq: Seq,
    pub from: AgentId,
    pub topic: Topic,
    pub to: Option<AgentId>,
    pub kind: MessageKind,
    pub body: String,
    pub created_at: i64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum BoardReply {
    Joined {
        agents: Vec<BoardAgent>,
        claims: Vec<BoardClaim>,
        /// Highest sequence on the board, or absent when the board is empty.
        head: Option<Seq>,
        title: Option<String>,
    },
    Posted {
        seq: Seq,
        head: Seq,
    },
    Messages {
        messages: Vec<BoardMessage>,
        cursor: Option<Seq>,
        /// True when an unacknowledged message visible to the reader, returned or
        /// later in its inbox, mentions it by id or `@all`.
        mentioned: bool,
        /// Highest sequence on the board, or absent when the board is empty.
        head: Option<Seq>,
    },
    Claimed {
        claims: Vec<BoardClaim>,
    },
    ClaimDenied {
        held: Vec<BoardClaim>,
    },
    Released {
        count: u64,
    },
    /// Expired claims deleted by this call, ordered by resource.
    Reaped {
        claims: Vec<BoardClaim>,
    },
    Status {
        agents: Vec<BoardAgent>,
        /// Leases with `expires_at` after now.
        claims: Vec<BoardClaim>,
        /// Leases with `expires_at` at or before now. Any agent may claim these keys.
        stale_claims: Vec<BoardClaim>,
        head: Option<Seq>,
        title: Option<String>,
    },
    /// Mention edges ordered by sender, then mentioned agent.
    Graph {
        edges: Vec<BoardEdge>,
    },
    /// The whole board as one document: the status roster and leases, every
    /// message in sequence order, and the mention graph. No database path.
    Export {
        agents: Vec<BoardAgent>,
        claims: Vec<BoardClaim>,
        stale_claims: Vec<BoardClaim>,
        messages: Vec<BoardMessage>,
        edges: Vec<BoardEdge>,
        head: Option<Seq>,
        title: Option<String>,
    },
    TitleSet {
        title: String,
        head: Option<Seq>,
    },
    ModelSet {
        agent: AgentId,
        model: String,
    },
    Killed {
        agent: AgentId,
    },
}
