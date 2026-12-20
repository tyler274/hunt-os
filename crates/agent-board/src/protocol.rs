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
    /// A task id is not on the board.
    #[error("task is not on the board")]
    UnknownTask,
    /// `depends_on` would make a task wait on itself, directly or through others.
    #[error("task dependencies contain a cycle")]
    TaskCycle,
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
key!(TaskId, 64, "");
key!(GroupId, 64, "");

/// Channel every member always sees. It is not a creatable channel name.
pub const MAIN_CHANNEL: &str = "main";
/// Read selector for every channel.
pub const ALL_CHANNELS: &str = "*";

const RESERVED_CHANNELS: [&str; 3] = ["main", "all", "here"];

/// A creatable channel name: `^[a-z][a-z0-9-]{0,23}$`, and not `main`, `all`, or `here`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct ChannelName(String);

impl ChannelName {
    pub fn parse(raw: impl AsRef<str>) -> Result<Self, BoardError> {
        let raw = raw.as_ref();
        if !channel_name_grammar(raw) || RESERVED_CHANNELS.contains(&raw) {
            return Err(BoardError::Invalid("channel"));
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ChannelName {
    type Error = BoardError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl std::fmt::Display for ChannelName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `^[a-z][a-z0-9-]{0,23}$`. ASCII only, so the protocol crate stays wasm32-clean.
pub fn channel_name_grammar(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if bytes.is_empty() || bytes.len() > 24 || !bytes[0].is_ascii_lowercase() {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

/// Post destination. `None` and `main` are `main`. Any other value must be a channel name.
pub fn post_channel(raw: Option<&str>) -> Result<String, BoardError> {
    match raw {
        None | Some(MAIN_CHANNEL) => Ok(MAIN_CHANNEL.to_owned()),
        Some(name) => ChannelName::parse(name).map(|channel| channel.as_str().to_owned()),
    }
}

/// Read selector. `None` is the reader's own view. `*` is every channel.
/// `main` and a channel name select that channel's history.
pub fn read_channel(raw: Option<&str>) -> Result<Option<String>, BoardError> {
    match raw {
        None => Ok(None),
        Some(ALL_CHANNELS) | Some(MAIN_CHANNEL) => Ok(raw.map(str::to_owned)),
        Some(name) => ChannelName::parse(name).map(|channel| Some(channel.as_str().to_owned())),
    }
}

fn name_rune(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

/// Channels addressed with `@#name`, in order of first appearance, lowercased.
/// `main` is included. Reserved `all` and `here`, and names outside the grammar, are not.
pub fn channel_mentions(text: &str) -> Vec<String> {
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index + 1 < bytes.len() {
        if bytes[index] != b'@' || bytes[index + 1] != b'#' {
            index += 1;
            continue;
        }
        if index > 0 && name_rune(bytes[index - 1]) {
            index += 1;
            continue;
        }
        let start = index + 2;
        let mut end = start;
        while end < bytes.len() && name_rune(bytes[end]) {
            end += 1;
        }
        let name = &lower[start..end];
        if (name == MAIN_CHANNEL
            || (channel_name_grammar(name) && !RESERVED_CHANNELS.contains(&name)))
            && !out.iter().any(|seen| seen == name)
        {
            out.push(name.to_owned());
        }
        index = end.max(index + 1);
    }
    out
}

/// Coordinator, narrator, and monitor see every channel. A worker named
/// `narrator`, `monitor`, or `<that>-<digits>` does too.
pub fn sees_every_channel(role: &str, name: &str) -> bool {
    if matches!(role, "coordinator" | "narrator" | "monitor") {
        return true;
    }
    if role.is_empty() || role == "worker" {
        return role_worker_name(name);
    }
    false
}

fn role_worker_name(name: &str) -> bool {
    let rest = name
        .strip_prefix("narrator")
        .or_else(|| name.strip_prefix("monitor"));
    match rest {
        Some("") => true,
        Some(suffix) => suffix
            .strip_prefix('-')
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())),
        None => false,
    }
}

/// Whether `text` calls on `name` through `@#channel`.
/// `subscribed` is the reader's channels. `active` reports a channel that exists and is not archived.
/// `@#main` calls on nobody.
pub fn channel_mention_calls(
    text: &str,
    subscribed: &[String],
    sees_all: bool,
    active: impl Fn(&str) -> bool,
) -> bool {
    channel_mentions(text).into_iter().any(|channel| {
        channel != MAIN_CHANNEL
            && (sees_all || subscribed.iter().any(|held| held == &channel))
            && active(&channel)
    })
}

/// One message and one reader, for the default inbox view.
#[derive(Debug, Clone, Copy)]
pub struct ChannelSight<'a> {
    pub reader: &'a str,
    pub role: &'a str,
    pub sender: &'a str,
    pub recipient: Option<&'a str>,
    pub channel: &'a str,
    pub seq: i64,
    pub subscribed_seq: Option<i64>,
    pub mentioned: bool,
}

/// Default-view visibility for one message, matching the channel rules:
/// `main`, the reader's own post, a direct recipient, a mention, every channel,
/// or a subscribed channel posted after the subscription.
pub fn default_channel_visible(sight: ChannelSight<'_>) -> bool {
    if sight.channel == MAIN_CHANNEL
        || sight.sender == sight.reader
        || sight.recipient == Some(sight.reader)
        || sight.mentioned
    {
        return true;
    }
    if sees_every_channel(sight.role, sight.reader) {
        return true;
    }
    sight.subscribed_seq.is_some_and(|since| sight.seq > since)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelOp {
    Create,
    Subscribe,
    Unsubscribe,
    List,
    Archive,
}

impl ChannelOp {
    pub fn parse(raw: &str) -> Result<Self, BoardError> {
        match raw {
            "create" => Ok(Self::Create),
            "subscribe" => Ok(Self::Subscribe),
            "unsubscribe" => Ok(Self::Unsubscribe),
            "list" => Ok(Self::List),
            "archive" => Ok(Self::Archive),
            _ => Err(BoardError::Invalid("channel")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelInfo {
    pub name: String,
    pub topic: String,
    pub created_by: String,
    pub subscribers: u64,
    pub archived: bool,
}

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

/// Lifecycle of one task in the board DAG.
/// `Blocked` means a prerequisite is not `Done`. Reaching `Done` unblocks dependents.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    #[default]
    Pending,
    InProgress,
    Blocked,
    Done,
    Failed,
    Canceled,
}

impl TaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, BoardError> {
        match raw {
            "pending" => Ok(Self::Pending),
            "in_progress" => Ok(Self::InProgress),
            "blocked" => Ok(Self::Blocked),
            "done" => Ok(Self::Done),
            "failed" => Ok(Self::Failed),
            "canceled" => Ok(Self::Canceled),
            _ => Err(BoardError::Invalid("status")),
        }
    }

    /// A task in this state no longer holds its dependents.
    pub const fn releases_dependents(self) -> bool {
        matches!(self, Self::Done)
    }
}

/// Ordering hint. Higher values are more urgent. The board does not schedule.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "i32")]
pub struct TaskPriority(i32);

impl TaskPriority {
    pub fn new(value: i32) -> Result<Self, BoardError> {
        if (0..=100).contains(&value) {
            Ok(Self(value))
        } else {
            Err(BoardError::Invalid("priority"))
        }
    }

    pub fn get(self) -> i32 {
        self.0
    }
}

impl TryFrom<i32> for TaskPriority {
    type Error = BoardError;
    fn try_from(value: i32) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

/// One node in the task DAG.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub id: TaskId,
    pub title: String,
    /// Overview group this task belongs to, when one is named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<GroupId>,
    /// Registered agent responsible for the task, when one is named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<AgentId>,
    pub status: TaskStatus,
    /// Tasks that must reach `Done` before this one can leave `Blocked`.
    pub depends_on: Vec<TaskId>,
    pub priority: TaskPriority,
    /// Artifact ids produced for this task, oldest first.
    pub artifact_refs: Vec<String>,
    /// Resource keys this task expects its owner to hold.
    pub claimed_resources: Vec<ResourceKey>,
    pub updated_at: i64,
}

/// One directed task dependency: `from` cannot finish until `to` is `Done`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskEdge {
    pub from: TaskId,
    pub to: TaskId,
}

/// Status of one ordered group in the swarm overview.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupStatus {
    #[default]
    Pending,
    Active,
    Blocked,
    Done,
}

impl GroupStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Active => "active",
            Self::Blocked => "blocked",
            Self::Done => "done",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, BoardError> {
        match raw {
            "pending" => Ok(Self::Pending),
            "active" => Ok(Self::Active),
            "blocked" => Ok(Self::Blocked),
            "done" => Ok(Self::Done),
            _ => Err(BoardError::Invalid("status")),
        }
    }
}

/// One phase or subtask row in the overview, in display order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverviewGroup {
    pub id: GroupId,
    pub title: String,
    /// Position in the ordered overview. Lower comes first.
    pub position: i32,
    pub status: GroupStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<AgentId>,
    pub summary: String,
}

/// What an overview timeline entry points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    Note,
    Link,
    File,
    Screenshot,
}

impl ArtifactKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Note => "note",
            Self::Link => "link",
            Self::File => "file",
            Self::Screenshot => "screenshot",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, BoardError> {
        match raw {
            "note" => Ok(Self::Note),
            "link" => Ok(Self::Link),
            "file" => Ok(Self::File),
            "screenshot" => Ok(Self::Screenshot),
            _ => Err(BoardError::Invalid("kind")),
        }
    }
}

/// One timestamped overview timeline entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artifact {
    pub id: String,
    pub kind: ArtifactKind,
    pub title: String,
    /// URL, path, or note body. The board stores the text; it does not fetch it.
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<GroupId>,
    pub created_at: i64,
}

/// Goal written by the coordinator in `plan.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoordinatorPlanGoal {
    pub title: String,
    #[serde(default)]
    pub line: String,
}

/// One parallel thread from the coordinator `plan.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoordinatorPlanThread {
    #[serde(default)]
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub tasks: Vec<String>,
}

/// Coordinator `plan.json`. Overview uses it only when a narrator view is absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoordinatorPlan {
    pub goal: CoordinatorPlanGoal,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub tasks: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub threads: Vec<CoordinatorPlanThread>,
}

/// Swarm overview: the goal, ordered groups, the artifact timeline, and the coordinator plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Overview {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    pub groups: Vec<OverviewGroup>,
    pub artifacts: Vec<Artifact>,
    /// Coordinator plan. Absent when none has been stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<CoordinatorPlan>,
}

/// Short card copy the Overview reads first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NarratorShort {
    pub title: String,
    pub line: String,
}

/// One cited milestone or risk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NarratorTextItem {
    pub id: String,
    pub text: String,
    pub refs: Vec<NarratorRef>,
}

/// One Overview thread grouping workstream and attention ids.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NarratorThread {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub now: String,
    #[serde(default)]
    pub state: String,
    pub workstreams: Vec<String>,
    #[serde(default)]
    pub attention: Vec<String>,
}

/// Acknowledgement of the latest coordinator feedback post.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NarratorFeedbackAck {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub through_seq: Option<Seq>,
    pub text: String,
}

/// Narrator `view.json` subset projected from the overview export.
/// Optional narrator fields outside this subset are not part of the document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NarratorView {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of_seq: Option<Seq>,
    pub updated_at: String,
    pub headline: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<NarratorPhase>,
    pub attention: Vec<NarratorAttention>,
    pub workstreams: Vec<NarratorWorkstream>,
    pub milestones: Vec<NarratorTextItem>,
    pub risks: Vec<NarratorTextItem>,
    pub threads: Vec<NarratorThread>,
    pub now: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback_ack: Option<NarratorFeedbackAck>,
}

/// Current overview group, with a 1-based index among the ordered groups.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NarratorPhase {
    pub label: String,
    pub index: u32,
    pub total: u32,
}

/// Closed narrator attention kinds. This export emits `failure` and `stuck` only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NarratorAttentionKind {
    Decision,
    Failure,
    Review,
    Stuck,
    Quota,
    Error,
    Fyi,
}

/// Closed narrator severities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NarratorSeverity {
    High,
    Med,
    Low,
}

/// A board sequence or a roster member. Every exported item cites one of these.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NarratorRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<Seq>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<AgentId>,
}

/// One ranked narrator attention item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NarratorAttention {
    pub id: String,
    pub kind: NarratorAttentionKind,
    pub severity: NarratorSeverity,
    pub title: String,
    pub why: String,
    pub refs: Vec<NarratorRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short: Option<NarratorShort>,
}

/// Closed narrator workstream states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NarratorWorkstreamState {
    Queued,
    Active,
    Blocked,
    Review,
    Done,
    Failed,
}

/// One owned overview group, cited by its owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NarratorWorkstream {
    pub id: String,
    pub title: String,
    pub owners: Vec<AgentId>,
    pub state: NarratorWorkstreamState,
    pub note: String,
    pub refs: Vec<NarratorRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short: Option<NarratorShort>,
}

/// Why the watchdog thinks progress has stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StallKind {
    /// No member has posted within the silence SLA.
    Silence,
    /// A lease is past its expiry and still on file.
    StaleClaim,
    /// An `@mention` is still unacknowledged past the SLA.
    UnackedMention,
    /// Dependencies are `Done`, but the task is still `Blocked` or unowned `Pending`.
    ReadyBlocked,
}

/// One structured next step. Exactly one member is named.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StallRecommendation {
    pub kind: StallKind,
    /// The member who can unstick progress.
    pub member: AgentId,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<ResourceKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mention_seq: Option<Seq>,
}

/// Result of one stall check. `recommendation` is absent when nothing is stalled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorReport {
    pub now: i64,
    pub silence_secs: u32,
    pub mention_secs: u32,
    pub silent: bool,
    pub stale_claims: Vec<BoardClaim>,
    pub unacked_mentions: Vec<BoardMessage>,
    pub ready_blocked: Vec<Task>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommendation: Option<StallRecommendation>,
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
    /// Move a registered agent between `active` and `waiting` without rewriting
    /// its harness, role, model, or workspace. A killed agent cannot park.
    /// `parked_on` records the sequence the agent is waiting after; pass `None`
    /// when returning to `active`.
    SetState {
        agent: AgentId,
        state: AgentState,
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
        /// `None` or `main` posts to `main`. Any other value is a channel name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<String>,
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
        /// `None` is the reader's own view. `*` is every channel. A name is that channel's history.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<String>,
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
    /// Create a task. A dependency that is missing or not `Done` stores it as `Blocked`.
    /// A dependency list that cycles with existing tasks is rejected.
    UpsertTask {
        agent: AgentId,
        id: TaskId,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<GroupId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        owner: Option<AgentId>,
        #[serde(default)]
        status: TaskStatus,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        depends_on: Vec<TaskId>,
        #[serde(default)]
        priority: TaskPriority,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        claimed_resources: Vec<ResourceKey>,
    },
    /// Move a task to a new status. `Done` unblocks dependents whose prerequisites
    /// are all `Done`, moving them from `Blocked` to `Pending`.
    SetTaskStatus {
        agent: AgentId,
        id: TaskId,
        status: TaskStatus,
    },
    /// Return every task, highest priority first, then id.
    Tasks,
    /// Set the swarm goal. Pass `None` to clear it.
    SetGoal {
        agent: AgentId,
        goal: Option<String>,
    },
    /// Store or clear the coordinator `plan.json`. Overview falls back to it when the narrator view is absent.
    SetPlan {
        agent: AgentId,
        plan: Option<CoordinatorPlan>,
    },
    /// Insert or replace one overview group. `position` orders the pane.
    UpsertGroup {
        agent: AgentId,
        id: GroupId,
        title: String,
        position: i32,
        #[serde(default)]
        status: GroupStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        owner: Option<AgentId>,
        #[serde(default)]
        summary: String,
    },
    /// Append one timeline entry. The id is stored with the artifact.
    AddArtifact {
        agent: AgentId,
        id: String,
        kind: ArtifactKind,
        title: String,
        target: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<TaskId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<GroupId>,
    },
    /// Return the goal, groups in position order, and artifacts oldest first.
    Overview,
    /// Look for silence, expired leases, unacknowledged mentions, and ready-but-blocked
    /// tasks. Returns at most one recommendation.
    CheckStall {
        /// Seconds since the latest post before the swarm counts as silent.
        silence_secs: u32,
        /// Seconds an unacknowledged `@mention` may sit before it counts.
        mention_secs: u32,
    },
    /// List registered agents, unexpired leases and expired leases still on file,
    /// without reading any inbox.
    Status,
    /// Return who mentioned whom, the task DAG, and live claims.
    Graph,
    /// Return the roster, leases, every message and the mention graph as one
    /// document. It contains no path to the database.
    Export,
    /// Create, subscribe, unsubscribe, list, or archive a channel.
    Channel {
        agent: AgentId,
        op: ChannelOp,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        topic: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        member: Option<AgentId>,
    },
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

fn validate_plan(plan: &CoordinatorPlan) -> Result<(), BoardError> {
    text("title", &plan.goal.title, 256)?;
    if plan.goal.line.len() > 512 {
        return Err(BoardError::Invalid("line"));
    }
    if plan.tasks.len() > 64 {
        return Err(BoardError::Invalid("tasks"));
    }
    for (name, description) in &plan.tasks {
        text("task", name, 64)?;
        if description.len() > 512 {
            return Err(BoardError::Invalid("task"));
        }
    }
    if plan.threads.len() > 16 {
        return Err(BoardError::Invalid("threads"));
    }
    for thread in &plan.threads {
        if thread.id.len() > 64 {
            return Err(BoardError::Invalid("id"));
        }
        text("title", &thread.title, 128)?;
        if thread.goal.len() > 256 {
            return Err(BoardError::Invalid("goal"));
        }
        if thread.tasks.is_empty() || thread.tasks.len() > 16 {
            return Err(BoardError::Invalid("tasks"));
        }
        for name in &thread.tasks {
            text("task", name, 64)?;
        }
    }
    Ok(())
}

fn text(field: &'static str, value: &str, max: usize) -> Result<(), BoardError> {
    if value.trim().is_empty() || value.len() > max {
        return Err(BoardError::Invalid(field));
    }
    Ok(())
}

impl BoardCommand {
    pub fn validate(&self) -> Result<(), BoardError> {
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
            Self::SetState { agent, state, .. } => {
                if agent.is_coordinator() || state.is_terminal() {
                    return Err(BoardError::Invalid("state"));
                }
                if !matches!(state, AgentState::Active | AgentState::Waiting) {
                    return Err(BoardError::Invalid("state"));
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
                body,
                dedupe_key,
                channel,
                ..
            } => {
                text("body", body, 8192)?;
                if let Some(key) = dedupe_key {
                    text("dedupe_key", key, 128)?;
                }
                post_channel(channel.as_deref())?;
                if channel_mentions(body)
                    .iter()
                    .any(|name| name == MAIN_CHANNEL)
                {
                    return Err(BoardError::Invalid("channel_mention"));
                }
            }
            Self::Read {
                topic,
                ack_through,
                since,
                seqs,
                limit,
                channel,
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
                read_channel(channel.as_deref())?;
            }
            Self::UpsertTask {
                title,
                owner,
                depends_on,
                claimed_resources,
                ..
            } => {
                text("title", title, 256)?;
                if owner.as_ref().is_some_and(AgentId::is_coordinator) {
                    return Err(BoardError::Invalid("owner"));
                }
                if depends_on.len() > 64
                    || depends_on
                        .iter()
                        .collect::<std::collections::BTreeSet<_>>()
                        .len()
                        != depends_on.len()
                {
                    return Err(BoardError::Invalid("depends_on"));
                }
                if claimed_resources.len() > 64
                    || claimed_resources
                        .iter()
                        .collect::<std::collections::BTreeSet<_>>()
                        .len()
                        != claimed_resources.len()
                {
                    return Err(BoardError::Invalid("claimed_resources"));
                }
            }
            Self::SetTaskStatus { .. } => {}
            Self::Tasks => {}
            Self::SetGoal { goal, .. } => {
                if let Some(goal) = goal {
                    text("goal", goal, 1024)?;
                }
            }
            Self::SetPlan { plan, .. } => {
                if let Some(plan) = plan {
                    validate_plan(plan)?;
                }
            }
            Self::UpsertGroup {
                title,
                summary,
                position,
                owner,
                ..
            } => {
                text("title", title, 256)?;
                if summary.len() > 1024 {
                    return Err(BoardError::Invalid("summary"));
                }
                if !(0..=10_000).contains(position) {
                    return Err(BoardError::Invalid("position"));
                }
                if owner.as_ref().is_some_and(AgentId::is_coordinator) {
                    return Err(BoardError::Invalid("owner"));
                }
            }
            Self::AddArtifact {
                id, title, target, ..
            } => {
                text("id", id, 64)?;
                if !id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
                {
                    return Err(BoardError::Invalid("id"));
                }
                text("title", title, 256)?;
                text("target", target, 1024)?;
            }
            Self::Overview => {}
            Self::CheckStall {
                silence_secs,
                mention_secs,
            } => {
                if *silence_secs == 0 || *silence_secs > 86_400 {
                    return Err(BoardError::Invalid("silence_secs"));
                }
                if *mention_secs == 0 || *mention_secs > 86_400 {
                    return Err(BoardError::Invalid("mention_secs"));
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
            Self::Channel {
                agent,
                op,
                channel,
                topic,
                member,
            } => {
                if agent.is_coordinator() {
                    return Err(BoardError::Invalid("agent"));
                }
                match op {
                    ChannelOp::List => {
                        if channel.is_some() || topic.is_some() || member.is_some() {
                            return Err(BoardError::Invalid("channel"));
                        }
                    }
                    ChannelOp::Create => {
                        let Some(name) = channel.as_deref() else {
                            return Err(BoardError::Invalid("channel"));
                        };
                        ChannelName::parse(name)?;
                        if member.is_some() {
                            return Err(BoardError::Invalid("channel"));
                        }
                        if let Some(topic) = topic {
                            if topic.len() > 256 {
                                return Err(BoardError::Invalid("topic"));
                            }
                        }
                    }
                    ChannelOp::Archive => {
                        let Some(name) = channel.as_deref() else {
                            return Err(BoardError::Invalid("channel"));
                        };
                        ChannelName::parse(name)?;
                        if topic.is_some() || member.is_some() {
                            return Err(BoardError::Invalid("channel"));
                        }
                    }
                    ChannelOp::Subscribe | ChannelOp::Unsubscribe => {
                        let Some(name) = channel.as_deref() else {
                            return Err(BoardError::Invalid("channel"));
                        };
                        ChannelName::parse(name)?;
                        if topic.is_some() {
                            return Err(BoardError::Invalid("channel"));
                        }
                        if member.as_ref().is_some_and(AgentId::is_coordinator) {
                            return Err(BoardError::Invalid("member"));
                        }
                    }
                }
            }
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
    /// Registered role when posted. Absent on messages predating role capture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_role: Option<String>,
    pub topic: Topic,
    pub to: Option<AgentId>,
    pub kind: MessageKind,
    pub body: String,
    pub created_at: i64,
    /// Channel the post was stored on. Existing rows are `main`.
    #[serde(default = "default_main_channel")]
    pub channel: String,
}

fn default_main_channel() -> String {
    MAIN_CHANNEL.to_owned()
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
    TaskSaved {
        task: Task,
        /// Tasks moved from `Blocked` to `Pending` because this save finished their prerequisites.
        unblocked: Vec<TaskId>,
    },
    Tasks {
        tasks: Vec<Task>,
    },
    Overview {
        overview: Overview,
    },
    Stall {
        report: MonitorReport,
    },
    /// Mention edges, task dependencies, and live claims.
    Graph {
        edges: Vec<BoardEdge>,
        tasks: Vec<TaskEdge>,
        claims: Vec<BoardClaim>,
    },
    /// The whole board as one document: the status roster and leases, every
    /// message in sequence order, and the mention graph. No database path.
    Export {
        agents: Vec<BoardAgent>,
        claims: Vec<BoardClaim>,
        stale_claims: Vec<BoardClaim>,
        messages: Vec<BoardMessage>,
        edges: Vec<BoardEdge>,
        tasks: Vec<Task>,
        overview: Overview,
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
    Channels {
        channels: Vec<ChannelInfo>,
    },
    ChannelSaved {
        op: ChannelOp,
        channel: Option<String>,
    },
}
