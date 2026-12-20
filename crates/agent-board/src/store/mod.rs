//! Private agent coordination, isolated from the application ledger.
#![forbid(unsafe_code)]

mod entities;
mod migration;

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{
    assemble_overview, brief_body, channel_mention_calls, channel_mentions,
    default_channel_visible, post_channel, read_channel, report as stall_report,
    sees_every_channel, AgentId, AgentState, Artifact, ArtifactKind, BoardAgent, BoardClaim,
    BoardCommand, BoardEdge, BoardError, BoardMessage, BoardReply, ChannelInfo, ChannelOp,
    ChannelSight, CoordinatorPlan, GroupId, GroupStatus, MemberAuthority, MessageKind, Overview,
    OverviewGroup, ResourceKey, Seq, StallInput, Task, TaskEdge, TaskId, TaskPriority, TaskStatus,
    Topic, UnackedMention, WorkspaceMode, ALL_CHANNELS, BRIEF_TOPIC, MAIN_CHANNEL,
};
use sea_orm::{
    sea_query::{Expr, OnConflict},
    ActiveModelTrait, ColumnTrait, Condition, Database, DatabaseConnection, DatabaseTransaction,
    EntityName, EntityTrait, NotSet, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, Set,
    TransactionTrait,
};
use sea_orm_migration::{
    seaql_migrations, IntoSchemaManagerConnection, MigratorTrait, SchemaManager,
};

use local_sqlite::{file_options, immediate, StoreRuntime};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Board(#[from] BoardError),
    #[error("database error: {0}")]
    Database(#[from] sea_orm::DbErr),
    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Backend(String),
    #[error(
        "database schema is newer than this binary (unknown migrations: {}); \
         rebuild from current main",
        unknown.join(", ")
    )]
    SchemaNewerThanBinary { unknown: Vec<String> },
}
use entities::{
    agent, artifact, channel, channel_member, claim, group, mention, message, meta, task,
};

const TITLE_KEY: &str = "title";
const GOAL_KEY: &str = "goal";
const PLAN_KEY: &str = "plan";

/// Reads applied migration versions from `seaql_migrations` without creating the table.
async fn applied_migrations<'c, C>(conn: &'c C) -> Result<Vec<String>, StoreError>
where
    C: sea_orm::ConnectionTrait,
    &'c C: IntoSchemaManagerConnection<'c>,
{
    if !SchemaManager::new(conn)
        .has_table(seaql_migrations::Entity.table_name())
        .await?
    {
        return Ok(Vec::new());
    }
    Ok(seaql_migrations::Entity::find()
        .order_by_asc(seaql_migrations::Column::Version)
        .all(conn)
        .await?
        .into_iter()
        .map(|row| row.version)
        .collect())
}

/// Refuses a board whose applied migrations this binary does not contain.
fn check_schema_compatibility<I>(applied: I) -> Result<(), StoreError>
where
    I: IntoIterator<Item = String>,
{
    let known = migration::known_migrations();
    let mut unknown: Vec<String> = applied
        .into_iter()
        .filter(|version| !known.iter().any(|known| known == version))
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    unknown.sort();
    unknown.dedup();
    Err(StoreError::SchemaNewerThanBinary { unknown })
}

/// Resolve an explicit path, `HUNT_BOARD_DB`, or the default `~/.hunt-os/board.db`.
/// Without a home directory the default is relative to the working directory.
pub fn board_db_path(explicit: Option<PathBuf>) -> PathBuf {
    explicit
        .or_else(|| {
            std::env::var_os("HUNT_BOARD_DB")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| {
            std::env::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".hunt-os/board.db")
        })
}

/// Roster, messages, title, head, and channels for a read-only viewer.
/// Loading this does not refresh any member's `last_seen`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewerSnapshot {
    pub agents: Vec<BoardAgent>,
    pub messages: Vec<BoardMessage>,
    pub channels: Vec<ChannelInfo>,
    pub head: Option<Seq>,
    pub title: Option<String>,
}

/// Synchronous handle to a persistent local board. Open one per cooperating process.
#[derive(Debug)]
pub struct BoardStore {
    db: DatabaseConnection,
    rt: StoreRuntime,
}

impl BoardStore {
    /// Open or create a dedicated SQLite file and apply the board schema.
    /// Use the same path for peers; do not share the file with an application database.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let opts = file_options(path.as_ref())?;
        let rt = StoreRuntime::new()?;
        let db = rt.run(async {
            // Concurrent first opens can race while SQLite enables WAL, before
            // the migration transaction. Retry only SQLITE_BUSY at connection time.
            let mut delay_ms = 5;
            let db = loop {
                match Database::connect(opts.clone()).await {
                    Ok(db) => break db,
                    Err(sea_orm::DbErr::Conn(sea_orm::RuntimeErr::SqlxError(ref err)))
                        if delay_ms <= 320
                            && err
                                .as_database_error()
                                .is_some_and(|e| e.code().as_deref() == Some("5")) =>
                    {
                        tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                        delay_ms *= 2;
                    }
                    Err(error) => return Err(error.into()),
                }
            };
            let tx = immediate(&db).await?;
            if SchemaManager::new(&tx)
                .has_table("schema_migrations")
                .await?
            {
                return Err(StoreError::Backend(
                    "cannot open a ledger as a board".into(),
                ));
            }
            check_schema_compatibility(applied_migrations(&tx).await?)?;
            migration::Migrator::up(&tx, None).await?;
            tx.commit().await?;
            Ok::<_, StoreError>(db)
        })?;
        Ok(Self { db, rt })
    }

    /// Validate and execute one command atomically using the system clock.
    /// Contention returns [`BoardReply::ClaimDenied`], not a storage error.
    pub fn execute(&self, cmd: BoardCommand) -> Result<BoardReply, StoreError> {
        self.run(cmd, || {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .and_then(|d| i64::try_from(d.as_secs()).ok())
                .ok_or_else(|| StoreError::Backend("invalid system clock".into()))
        })
    }

    /// Execute at a supplied Unix timestamp in seconds for deterministic tests.
    /// Prefer [`Self::execute`] for live boards so peers agree on lease expiry.
    pub fn apply(&self, cmd: BoardCommand, now: i64) -> Result<BoardReply, StoreError> {
        self.run(cmd, || Ok(now))
    }

    /// Roster, messages, title, head, and channels without refreshing `last_seen`.
    /// The remote swarm watcher polls this. It does not write the board.
    pub fn viewer_snapshot(&self) -> Result<ViewerSnapshot, StoreError> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|d| i64::try_from(d.as_secs()).ok())
            .ok_or_else(|| StoreError::Backend("invalid system clock".into()))?;
        self.rt.run(async move {
            // Deferred so a poll does not take the writer lock or touch `last_seen`.
            let tx = self.db.begin().await?;
            let (agents, _) = snapshot(&tx, now).await?;
            let messages = message::Entity::find()
                .order_by_asc(message::Column::Seq)
                .all(&tx)
                .await?
                .into_iter()
                .map(decode_message)
                .collect::<Result<_, _>>()?;
            let channels = list_channels(&tx).await?;
            let head = board_head(&tx).await?;
            let title = board_title(&tx).await?;
            tx.commit().await?;
            Ok(ViewerSnapshot {
                agents,
                messages,
                channels,
                head,
                title,
            })
        })
    }

    fn run(
        &self,
        cmd: BoardCommand,
        clock: impl FnOnce() -> Result<i64, StoreError> + Send,
    ) -> Result<BoardReply, StoreError> {
        cmd.validate()?;
        self.rt.run(async move {
            // Reserve the writer before checking ownership, dedupe keys or cursors.
            let tx = immediate(&self.db).await?;
            let reply = dispatch(&tx, cmd, clock()?).await?;
            tx.commit().await?;
            Ok(reply)
        })
    }

    /// Why a wait page woke `agent`: `mention`, `broadcast`, or `timeout`.
    ///
    /// A personal call is a directed `to`, `@agent`, or a live `@#channel` that
    /// calls on the agent. `@all` alone is a broadcast. An empty page is a timeout.
    pub fn wake_reason(
        &self,
        agent: &AgentId,
        messages: &[BoardMessage],
    ) -> Result<&'static str, StoreError> {
        if messages.is_empty() {
            return Ok("timeout");
        }
        self.rt.run(async {
            let tx = immediate(&self.db).await?;
            let row = registered(&tx, agent).await?;
            let memberships: Vec<String> = channel_member::Entity::find()
                .filter(channel_member::Column::AgentId.eq(row.id.as_str()))
                .all(&tx)
                .await?
                .into_iter()
                .map(|member| member.channel)
                .collect();
            let sees_all = sees_every_channel(&row.role, &row.id);
            let active: Vec<String> = channel::Entity::find()
                .filter(channel::Column::Archived.eq(false))
                .all(&tx)
                .await?
                .into_iter()
                .map(|channel| channel.name)
                .collect();
            tx.commit().await?;
            for message in messages {
                if message.to.as_ref() == Some(agent) {
                    return Ok("mention");
                }
                if mention_targets(&message.body)
                    .iter()
                    .any(|target| target == agent.as_str())
                {
                    return Ok("mention");
                }
                if channel_mention_calls(&message.body, &memberships, sees_all, |name| {
                    active.iter().any(|live| live == name)
                }) {
                    return Ok("mention");
                }
            }
            Ok("broadcast")
        })
    }
}

async fn registered(tx: &DatabaseTransaction, id: &AgentId) -> Result<agent::Model, StoreError> {
    Ok(agent::Entity::find_by_id(id.as_str())
        .one(tx)
        .await?
        .ok_or(BoardError::UnknownAgent)?)
}

async fn dispatch(
    tx: &DatabaseTransaction,
    cmd: BoardCommand,
    now: i64,
) -> Result<BoardReply, StoreError> {
    let actor = match &cmd {
        BoardCommand::Join {
            agent: id,
            harness,
            role,
            state,
            model,
            workspace_mode,
            workspace_path,
            spawned_by,
            fork_from,
            parked_on,
        } => {
            let existing = agent::Entity::find_by_id(id.as_str()).one(tx).await?;
            if existing
                .as_ref()
                .is_some_and(|row| AgentState::parse(&row.state).is_ok_and(AgentState::is_terminal))
            {
                return Err(BoardError::Killed.into());
            }
            let head = board_head(tx).await?;
            // A first join starts at the current head so startup posts are not replayed.
            // Rejoin keeps the stored cursor. Claims keep their holder and expiry.
            let cursor = if existing.is_some() {
                NotSet
            } else {
                Set(head.map(Seq::get))
            };
            agent::Entity::insert(agent::ActiveModel {
                id: Set(id.to_string()),
                harness: Set(harness.clone()),
                role: Set(role.clone()),
                state: Set(state.as_str().to_owned()),
                last_seen: Set(now),
                cursor,
                model: Set(model.clone()),
                workspace_mode: Set(workspace_mode.unwrap_or_default().as_str().to_owned()),
                workspace_path: Set(workspace_path.clone()),
                spawned_by: Set(spawned_by.as_ref().map(ToString::to_string)),
                fork_from: Set(fork_from.as_ref().map(ToString::to_string)),
                parked_on: Set(parked_on.map(Seq::get)),
                last_read_seq: NotSet,
                last_post_seq: NotSet,
                last_post_time: NotSet,
            })
            .on_conflict(
                OnConflict::column(agent::Column::Id)
                    .update_columns([
                        agent::Column::Harness,
                        agent::Column::Role,
                        agent::Column::State,
                        agent::Column::LastSeen,
                        agent::Column::Model,
                        agent::Column::WorkspaceMode,
                        agent::Column::WorkspacePath,
                        agent::Column::SpawnedBy,
                        agent::Column::ForkFrom,
                        agent::Column::ParkedOn,
                    ])
                    .to_owned(),
            )
            .exec(tx)
            .await?;
            let (agents, claims) = snapshot(tx, now).await?;
            return Ok(BoardReply::Joined {
                agents,
                claims,
                head,
                title: board_title(tx).await?,
            });
        }
        BoardCommand::SetState {
            agent: id,
            state,
            parked_on,
        } => {
            let Some(row) = agent::Entity::find_by_id(id.as_str()).one(tx).await? else {
                return Err(BoardError::UnknownAgent.into());
            };
            if AgentState::parse(&row.state).is_ok_and(AgentState::is_terminal) {
                return Err(BoardError::Killed.into());
            }
            if state.is_terminal() {
                return Err(BoardError::Invalid("state").into());
            }
            let mut update: agent::ActiveModel = row.into();
            update.state = Set(state.as_str().to_owned());
            update.parked_on = Set(parked_on.map(Seq::get));
            update.last_seen = Set(now);
            update.update(tx).await?;
            let (agents, claims) = snapshot(tx, now).await?;
            return Ok(BoardReply::Joined {
                agents,
                claims,
                head: board_head(tx).await?,
                title: board_title(tx).await?,
            });
        }
        BoardCommand::SetTitle { title } => {
            meta::Entity::insert(meta::ActiveModel {
                key: Set(TITLE_KEY.to_owned()),
                value: Set(title.clone()),
            })
            .on_conflict(
                OnConflict::column(meta::Column::Key)
                    .update_column(meta::Column::Value)
                    .to_owned(),
            )
            .exec(tx)
            .await?;
            return Ok(BoardReply::TitleSet {
                title: title.clone(),
                head: board_head(tx).await?,
            });
        }
        BoardCommand::SetModel {
            authority,
            target,
            model,
        } => {
            let row = authorize(tx, authority, target).await?;
            let mut update: agent::ActiveModel = row.into();
            update.model = Set(Some(model.clone()));
            update.last_seen = Set(now);
            update.update(tx).await?;
            return Ok(BoardReply::ModelSet {
                agent: target.clone(),
                model: model.clone(),
            });
        }
        BoardCommand::Kill { authority, target } => {
            let row = authorize(tx, authority, target).await?;
            if AgentState::parse(&row.state)?.is_terminal() {
                return Err(BoardError::Killed.into());
            }
            let mut update: agent::ActiveModel = row.into();
            update.state = Set(AgentState::Killed.as_str().to_owned());
            update.last_seen = Set(now);
            update.update(tx).await?;
            return Ok(BoardReply::Killed {
                agent: target.clone(),
            });
        }
        BoardCommand::Status => {
            let (agents, claims) = snapshot(tx, now).await?;
            let stale_claims = stale(tx, now).await?;
            return Ok(BoardReply::Status {
                agents,
                claims,
                stale_claims,
                head: board_head(tx).await?,
                title: board_title(tx).await?,
            });
        }
        BoardCommand::Graph => {
            let (_, claims) = snapshot(tx, now).await?;
            return Ok(BoardReply::Graph {
                edges: graph(tx).await?,
                tasks: task_edges(tx).await?,
                claims,
            });
        }
        BoardCommand::Tasks => {
            return Ok(BoardReply::Tasks {
                tasks: load_tasks(tx).await?,
            });
        }
        BoardCommand::Overview => {
            return Ok(BoardReply::Overview {
                overview: load_overview(tx).await?,
            });
        }
        BoardCommand::CheckStall {
            silence_secs,
            mention_secs,
        } => {
            return Ok(BoardReply::Stall {
                report: check_stall(tx, now, *silence_secs, *mention_secs).await?,
            });
        }
        BoardCommand::Export => {
            let (agents, claims) = snapshot(tx, now).await?;
            let stale_claims = stale(tx, now).await?;
            let messages = message::Entity::find()
                .order_by_asc(message::Column::Seq)
                .all(tx)
                .await?
                .into_iter()
                .map(decode_message)
                .collect::<Result<_, _>>()?;
            return Ok(BoardReply::Export {
                agents,
                claims,
                stale_claims,
                messages,
                edges: graph(tx).await?,
                tasks: load_tasks(tx).await?,
                overview: load_overview(tx).await?,
                head: board_head(tx).await?,
                title: board_title(tx).await?,
            });
        }
        BoardCommand::Post { from, .. } => from,
        BoardCommand::Brief { agent, .. }
        | BoardCommand::Read { agent, .. }
        | BoardCommand::Claim { agent, .. }
        | BoardCommand::Release { agent, .. }
        | BoardCommand::Reap { agent, .. }
        | BoardCommand::UpsertTask { agent, .. }
        | BoardCommand::SetTaskStatus { agent, .. }
        | BoardCommand::SetGoal { agent, .. }
        | BoardCommand::SetPlan { agent, .. }
        | BoardCommand::UpsertGroup { agent, .. }
        | BoardCommand::AddArtifact { agent, .. }
        | BoardCommand::Channel { agent, .. } => agent,
    };
    let row = registered(tx, actor).await?;
    if AgentState::parse(&row.state)?.is_terminal() {
        return Err(BoardError::Killed.into());
    }
    let mut cursor = row.cursor.map(Seq::try_from).transpose()?;
    let mut update: agent::ActiveModel = row.clone().into();
    update.last_seen = Set(now);
    let reply = match cmd {
        BoardCommand::Post {
            from,
            topic,
            to,
            kind,
            body,
            dedupe_key,
            channel,
        } => {
            let channel = post_channel(channel.as_deref())?;
            require_post_channel(tx, &channel).await?;
            let candidate = message::ActiveModel {
                seq: NotSet,
                sender_role: Set(Some(row.role.clone())),
                sender: Set(from.to_string()),
                topic: Set(topic.to_string()),
                recipient: Set(to.map(|id| id.to_string())),
                kind_json: Set(serde_json::to_string(&kind)?),
                body: Set(body),
                dedupe_key: Set(dedupe_key),
                created_at: Set(now),
                channel: Set(channel),
            };
            post(tx, candidate, &from, kind, now).await?
        }
        BoardCommand::Brief {
            agent,
            worker,
            role,
            body,
        } => {
            registered(tx, &worker).await?;
            let candidate = message::ActiveModel {
                seq: NotSet,
                sender_role: Set(Some(row.role.clone())),
                sender: Set(agent.to_string()),
                topic: Set(BRIEF_TOPIC.to_owned()),
                recipient: Set(None),
                kind_json: Set(serde_json::to_string(&MessageKind::Request)?),
                body: Set(brief_body(&worker, &role, &body)),
                dedupe_key: Set(None),
                created_at: Set(now),
                channel: Set(MAIN_CHANNEL.to_owned()),
            };
            post(tx, candidate, &agent, MessageKind::Request, now).await?
        }
        BoardCommand::Read {
            agent,
            ack_through,
            topic,
            since,
            seqs,
            mentions_only,
            limit,
            channel,
        } => {
            let selector = read_channel(channel.as_deref())?;
            require_read_channel(tx, selector.as_deref()).await?;
            let view = ChannelView::load(tx, &row, selector.as_deref()).await?;
            if seqs.is_empty() {
                if let Some(ack) = ack_through.filter(|&ack| Some(ack) > cursor) {
                    // Only a visible inbox sequence in the next page can move the global cursor.
                    let page = visible_inbox(tx, &agent, cursor, &view, None, false)
                        .await?
                        .into_iter()
                        .take(usize::from(crate::MAX_PAGE_SIZE))
                        .map(|row| row.seq)
                        .collect::<Vec<_>>();
                    if !page.contains(&ack.get()) {
                        return Err(BoardError::Invalid("ack_through").into());
                    }
                    cursor = Some(ack);
                    update.cursor = Set(Some(ack.get()));
                }
            }
            let rows = if seqs.is_empty() {
                // An explicit channel read returns that channel's history.
                // The inbox cursor only floors the default read.
                let floor = if selector.is_some() {
                    since
                } else {
                    since.or(cursor)
                };
                visible_inbox(
                    tx,
                    &agent,
                    floor,
                    &view,
                    topic.as_ref().map(Topic::as_str),
                    mentions_only,
                )
                .await?
                .into_iter()
                .take(usize::from(limit))
                .collect::<Vec<_>>()
            } else {
                let wanted: Vec<i64> = seqs.iter().map(|seq| seq.get()).collect();
                let rows = visible_inbox(tx, &agent, None, &view, None, false)
                    .await?
                    .into_iter()
                    .filter(|row| wanted.contains(&row.seq))
                    .collect::<Vec<_>>();
                let mentioned = if mentions_only {
                    mention_seqs(tx, &agent, None).await?
                } else {
                    Vec::new()
                };
                seqs.iter()
                    .filter_map(|seq| rows.iter().find(|row| row.seq == seq.get()).cloned())
                    .filter(|row| {
                        !mentions_only
                            || mentioned.contains(&row.seq)
                            || row.recipient.as_deref() == Some(agent.as_str())
                    })
                    .take(usize::from(limit))
                    .collect()
            };
            let messages = rows
                .into_iter()
                .map(decode_message)
                .collect::<Result<Vec<_>, _>>()?;
            // The highest sequence this call returned. A `since` or `seqs` read
            // records it without moving the stored inbox cursor.
            if let Some(seen) = messages.iter().map(|message| message.seq.get()).max() {
                update.last_read_seq = Set(Some(seen));
            }
            let mentioned = mentioned_since(tx, &agent, cursor, &view).await?;
            if mentioned && AgentState::parse(update.state.as_ref())? == AgentState::Stopped {
                update.state = Set(AgentState::Active.as_str().to_owned());
            }
            BoardReply::Messages {
                messages,
                cursor,
                mentioned,
                head: board_head(tx).await?,
            }
        }
        BoardCommand::Claim {
            agent,
            resources,
            ttl_secs,
            note,
        } => {
            let expires_at = now
                .checked_add(i64::from(ttl_secs))
                .ok_or(BoardError::Invalid("expires_at"))?;
            acquire(tx, agent, resources, now, expires_at, note).await?
        }
        BoardCommand::Release { agent, resources } => {
            let count = claim::Entity::delete_many()
                .filter(claim::Column::Holder.eq(agent.as_str()))
                .filter(claim::Column::ExpiresAt.gt(now))
                .filter(claim::Column::Resource.is_in(resources.iter().map(ResourceKey::as_str)))
                .exec(tx)
                .await?
                .rows_affected;
            BoardReply::Released { count }
        }
        BoardCommand::UpsertTask {
            id,
            title,
            group,
            owner,
            status,
            depends_on,
            priority,
            claimed_resources,
            ..
        } => {
            upsert_task(
                tx,
                TaskWrite {
                    id,
                    title,
                    group,
                    owner,
                    status,
                    depends_on,
                    priority,
                    claimed_resources,
                },
                now,
            )
            .await?
        }
        BoardCommand::SetTaskStatus { id, status, .. } => {
            set_task_status(tx, id, status, now).await?
        }
        BoardCommand::SetGoal { goal, .. } => {
            match goal {
                Some(goal) => {
                    meta::Entity::insert(meta::ActiveModel {
                        key: Set(GOAL_KEY.to_owned()),
                        value: Set(goal),
                    })
                    .on_conflict(
                        OnConflict::column(meta::Column::Key)
                            .update_column(meta::Column::Value)
                            .to_owned(),
                    )
                    .exec(tx)
                    .await?;
                }
                None => {
                    meta::Entity::delete_by_id(GOAL_KEY).exec(tx).await?;
                }
            }
            BoardReply::Overview {
                overview: load_overview(tx).await?,
            }
        }
        BoardCommand::SetPlan { plan, .. } => {
            match plan {
                Some(plan) => {
                    let value = serde_json::to_string(&plan)?;
                    meta::Entity::insert(meta::ActiveModel {
                        key: Set(PLAN_KEY.to_owned()),
                        value: Set(value),
                    })
                    .on_conflict(
                        OnConflict::column(meta::Column::Key)
                            .update_column(meta::Column::Value)
                            .to_owned(),
                    )
                    .exec(tx)
                    .await?;
                }
                None => {
                    meta::Entity::delete_by_id(PLAN_KEY).exec(tx).await?;
                }
            }
            BoardReply::Overview {
                overview: load_overview(tx).await?,
            }
        }
        BoardCommand::UpsertGroup {
            id,
            title,
            position,
            status,
            owner,
            summary,
            ..
        } => {
            if let Some(owner) = &owner {
                registered(tx, owner).await?;
            }
            group::Entity::insert(group::ActiveModel {
                id: Set(id.to_string()),
                title: Set(title),
                position: Set(position),
                status: Set(status.as_str().to_owned()),
                owner: Set(owner.map(|id| id.to_string())),
                summary: Set(summary),
            })
            .on_conflict(
                OnConflict::column(group::Column::Id)
                    .update_columns([
                        group::Column::Title,
                        group::Column::Position,
                        group::Column::Status,
                        group::Column::Owner,
                        group::Column::Summary,
                    ])
                    .to_owned(),
            )
            .exec(tx)
            .await?;
            BoardReply::Overview {
                overview: load_overview(tx).await?,
            }
        }
        BoardCommand::AddArtifact {
            id,
            kind,
            title,
            target,
            task: task_id,
            group: group_id,
            ..
        } => {
            if let Some(task_id) = &task_id {
                task::Entity::find_by_id(task_id.as_str())
                    .one(tx)
                    .await?
                    .ok_or(BoardError::UnknownTask)?;
            }
            if let Some(group_id) = &group_id {
                group::Entity::find_by_id(group_id.as_str())
                    .one(tx)
                    .await?
                    .ok_or(BoardError::Invalid("group"))?;
            }
            let existing = artifact::Entity::find_by_id(&id).one(tx).await?;
            if existing.is_some() {
                return Err(BoardError::Invalid("id").into());
            }
            artifact::Entity::insert(artifact::ActiveModel {
                id: Set(id),
                kind: Set(kind.as_str().to_owned()),
                title: Set(title),
                target: Set(target),
                task_id: Set(task_id.map(|id| id.to_string())),
                group_id: Set(group_id.map(|id| id.to_string())),
                created_at: Set(now),
            })
            .exec(tx)
            .await?;
            BoardReply::Overview {
                overview: load_overview(tx).await?,
            }
        }
        BoardCommand::Reap { resources, .. } => {
            // Every claim or renewal refreshes the holder's `last_seen`, so a holder
            // unseen for longer than its lease always has an expired claim. Expiry
            // is therefore the only condition; a live lease is never reaped.
            let expired = claim::Entity::find()
                .filter(claim::Column::ExpiresAt.lte(now))
                .filter(claim::Column::Resource.is_in(resources.iter().map(ResourceKey::as_str)))
                .order_by_asc(claim::Column::Resource)
                .all(tx)
                .await?;
            claim::Entity::delete_many()
                .filter(claim::Column::ExpiresAt.lte(now))
                .filter(
                    claim::Column::Resource.is_in(expired.iter().map(|row| row.resource.clone())),
                )
                .exec(tx)
                .await?;
            BoardReply::Reaped {
                claims: decode_claims(expired)?,
            }
        }
        BoardCommand::Channel {
            agent,
            op,
            channel,
            topic,
            member,
        } => apply_channel(tx, &row, agent, op, channel, topic, member, now).await?,
        BoardCommand::Join { .. }
        | BoardCommand::SetState { .. }
        | BoardCommand::SetTitle { .. }
        | BoardCommand::SetModel { .. }
        | BoardCommand::Kill { .. }
        | BoardCommand::Status
        | BoardCommand::Graph
        | BoardCommand::Tasks
        | BoardCommand::Overview
        | BoardCommand::CheckStall { .. }
        | BoardCommand::Export => unreachable!(),
    };
    update.update(tx).await?;
    Ok(reply)
}

/// Whether any message in the reader's unacknowledged inbox mentions it,
/// regardless of topic filter or page size.
async fn mentioned_since(
    tx: &DatabaseTransaction,
    id: &AgentId,
    cursor: Option<Seq>,
    view: &ChannelView,
) -> Result<bool, StoreError> {
    let seqs = mention_seqs(tx, id, cursor).await?;
    if seqs.is_empty() {
        return Ok(false);
    }
    // A direct message to someone else can name this agent; it is not visible here.
    Ok(visible_inbox(tx, id, cursor, view, None, false)
        .await?
        .into_iter()
        .any(|row| seqs.contains(&row.seq)))
}

async fn mention_seqs(
    tx: &DatabaseTransaction,
    id: &AgentId,
    cursor: Option<Seq>,
) -> Result<Vec<i64>, StoreError> {
    Ok(mention::Entity::find()
        .select_only()
        .column(mention::Column::Seq)
        .filter(mention::Column::Mentioned.eq(id.as_str()))
        .filter(mention::Column::Seq.gt(cursor.map_or(0, Seq::get)))
        .into_tuple::<i64>()
        .all(tx)
        .await?)
}

fn inbox(id: &AgentId, cursor: Option<Seq>) -> sea_orm::Select<message::Entity> {
    message::Entity::find()
        .filter(message::Column::Sender.ne(id.as_str()))
        .filter(
            Condition::any()
                .add(message::Column::Recipient.is_null())
                .add(message::Column::Recipient.eq(id.as_str())),
        )
        .filter(message::Column::Seq.gt(cursor.map_or(0, Seq::get)))
        .order_by_asc(message::Column::Seq)
}

/// What a read is allowed to return. Default view follows subscriptions.
/// An explicit channel, or `*`, is that history without the subscription gate.
struct ChannelView {
    selector: Option<String>,
    role: String,
    reader: String,
    subscriptions: Vec<(String, i64)>,
    mentioned: Vec<i64>,
}

impl ChannelView {
    async fn load(
        tx: &DatabaseTransaction,
        row: &agent::Model,
        selector: Option<&str>,
    ) -> Result<Self, StoreError> {
        let subscriptions = channel_member::Entity::find()
            .filter(channel_member::Column::AgentId.eq(row.id.as_str()))
            .all(tx)
            .await?
            .into_iter()
            .map(|member| (member.channel, member.subscribed_seq))
            .collect();
        let mentioned = mention::Entity::find()
            .select_only()
            .column(mention::Column::Seq)
            .filter(mention::Column::Mentioned.eq(row.id.as_str()))
            .into_tuple::<i64>()
            .all(tx)
            .await?;
        Ok(Self {
            selector: selector.map(str::to_owned),
            role: row.role.clone(),
            reader: row.id.clone(),
            subscriptions,
            mentioned,
        })
    }

    fn allows(&self, row: &message::Model) -> bool {
        match self.selector.as_deref() {
            Some(ALL_CHANNELS) => true,
            Some(name) => row.channel == name,
            None => {
                let subscribed = self
                    .subscriptions
                    .iter()
                    .find(|(channel, _)| channel == &row.channel)
                    .map(|(_, seq)| *seq);
                default_channel_visible(ChannelSight {
                    reader: &self.reader,
                    role: &self.role,
                    sender: &row.sender,
                    recipient: row.recipient.as_deref(),
                    channel: &row.channel,
                    seq: row.seq,
                    subscribed_seq: subscribed,
                    mentioned: self.mentioned.contains(&row.seq),
                })
            }
        }
    }
}

async fn visible_inbox(
    tx: &DatabaseTransaction,
    id: &AgentId,
    cursor: Option<Seq>,
    view: &ChannelView,
    topic: Option<&str>,
    mentions_only: bool,
) -> Result<Vec<message::Model>, StoreError> {
    let mut query = inbox(id, cursor);
    if let Some(topic) = topic {
        query = query.filter(message::Column::Topic.eq(topic));
    }
    let mentioned = if mentions_only {
        mention_seqs(tx, id, cursor).await?
    } else {
        Vec::new()
    };
    Ok(query
        .all(tx)
        .await?
        .into_iter()
        .filter(|row| view.allows(row))
        .filter(|row| {
            !mentions_only
                || mentioned.contains(&row.seq)
                || row.recipient.as_deref() == Some(id.as_str())
        })
        .collect())
}

async fn require_post_channel(tx: &DatabaseTransaction, channel: &str) -> Result<(), StoreError> {
    if channel == MAIN_CHANNEL {
        return Ok(());
    }
    let row = channel::Entity::find_by_id(channel)
        .one(tx)
        .await?
        .ok_or(BoardError::Invalid("channel"))?;
    if row.archived {
        return Err(BoardError::Invalid("channel").into());
    }
    Ok(())
}

async fn require_read_channel(
    tx: &DatabaseTransaction,
    selector: Option<&str>,
) -> Result<(), StoreError> {
    let Some(name) = selector else {
        return Ok(());
    };
    if name == ALL_CHANNELS || name == MAIN_CHANNEL {
        return Ok(());
    }
    // History stays readable after archive. An unknown name is not a channel.
    channel::Entity::find_by_id(name)
        .one(tx)
        .await?
        .ok_or(BoardError::Invalid("channel"))?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn apply_channel(
    tx: &DatabaseTransaction,
    actor: &agent::Model,
    agent: AgentId,
    op: ChannelOp,
    channel: Option<String>,
    topic: Option<String>,
    member: Option<AgentId>,
    now: i64,
) -> Result<BoardReply, StoreError> {
    match op {
        ChannelOp::List => Ok(BoardReply::Channels {
            channels: list_channels(tx).await?,
        }),
        ChannelOp::Create => {
            let name = channel.ok_or(BoardError::Invalid("channel"))?;
            if channel::Entity::find_by_id(&name).one(tx).await?.is_some() {
                return Err(BoardError::Invalid("channel").into());
            }
            channel::Entity::insert(channel::ActiveModel {
                name: Set(name.clone()),
                topic: Set(topic.unwrap_or_default()),
                created_by: Set(agent.to_string()),
                created_at: Set(now),
                archived: Set(false),
            })
            .exec(tx)
            .await?;
            subscribe_member(tx, &name, &agent).await?;
            Ok(BoardReply::ChannelSaved {
                op,
                channel: Some(name),
            })
        }
        ChannelOp::Archive => {
            let name = channel.ok_or(BoardError::Invalid("channel"))?;
            let row = live_channel(tx, &name).await?;
            let mut update: channel::ActiveModel = row.into();
            update.archived = Set(true);
            update.update(tx).await?;
            Ok(BoardReply::ChannelSaved {
                op,
                channel: Some(name),
            })
        }
        ChannelOp::Subscribe | ChannelOp::Unsubscribe => {
            let name = channel.ok_or(BoardError::Invalid("channel"))?;
            live_channel(tx, &name).await?;
            let target = member.unwrap_or_else(|| agent.clone());
            authorize_channel_move(tx, actor, &target).await?;
            if op == ChannelOp::Subscribe {
                subscribe_member(tx, &name, &target).await?;
            } else {
                channel_member::Entity::delete_many()
                    .filter(channel_member::Column::Channel.eq(name.as_str()))
                    .filter(channel_member::Column::AgentId.eq(target.as_str()))
                    .exec(tx)
                    .await?;
            }
            Ok(BoardReply::ChannelSaved {
                op,
                channel: Some(name),
            })
        }
    }
}

async fn live_channel(tx: &DatabaseTransaction, name: &str) -> Result<channel::Model, StoreError> {
    let row = channel::Entity::find_by_id(name)
        .one(tx)
        .await?
        .ok_or(BoardError::Invalid("channel"))?;
    if row.archived {
        return Err(BoardError::Invalid("channel").into());
    }
    Ok(row)
}

async fn subscribe_member(
    tx: &DatabaseTransaction,
    channel: &str,
    agent: &AgentId,
) -> Result<(), StoreError> {
    registered(tx, agent).await?;
    let head = board_head(tx).await?.map_or(0, Seq::get);
    channel_member::Entity::insert(channel_member::ActiveModel {
        channel: Set(channel.to_owned()),
        agent_id: Set(agent.to_string()),
        subscribed_seq: Set(head),
    })
    .on_conflict(
        OnConflict::columns([
            channel_member::Column::Channel,
            channel_member::Column::AgentId,
        ])
        .update_column(channel_member::Column::SubscribedSeq)
        .to_owned(),
    )
    .exec(tx)
    .await?;
    Ok(())
}

/// A worker may move itself or a helper it spawned. Anyone else needs the
/// coordinator, recorded as a caller whose role is `coordinator`.
async fn authorize_channel_move(
    tx: &DatabaseTransaction,
    actor: &agent::Model,
    target: &AgentId,
) -> Result<(), StoreError> {
    let row = registered(tx, target).await?;
    if actor.id == target.as_str() || row.spawned_by.as_deref() == Some(actor.id.as_str()) {
        return Ok(());
    }
    if actor.role == "coordinator" {
        return Ok(());
    }
    Err(BoardError::NotAuthorized.into())
}

async fn list_channels(tx: &DatabaseTransaction) -> Result<Vec<ChannelInfo>, StoreError> {
    let rows = channel::Entity::find()
        .order_by_asc(channel::Column::CreatedAt)
        .order_by_asc(channel::Column::Name)
        .all(tx)
        .await?;
    let mut channels = Vec::with_capacity(rows.len());
    for row in rows {
        let subscribers = channel_member::Entity::find()
            .filter(channel_member::Column::Channel.eq(row.name.as_str()))
            .count(tx)
            .await?;
        channels.push(ChannelInfo {
            name: row.name,
            topic: row.topic,
            created_by: row.created_by,
            subscribers,
            archived: row.archived,
        });
    }
    Ok(channels)
}

async fn post(
    tx: &DatabaseTransaction,
    candidate: message::ActiveModel,
    from: &AgentId,
    kind: MessageKind,
    now: i64,
) -> Result<BoardReply, StoreError> {
    if let Some(key) = candidate.dedupe_key.as_ref() {
        if let Some(old) = message::Entity::find()
            .filter(message::Column::Sender.eq(from.as_str()))
            .filter(message::Column::DedupeKey.eq(key))
            .one(tx)
            .await?
        {
            if old.topic != *candidate.topic.as_ref()
                || old.recipient != *candidate.recipient.as_ref()
                || old.kind_json != *candidate.kind_json.as_ref()
                || old.body != *candidate.body.as_ref()
                || old.channel != *candidate.channel.as_ref()
            {
                return Err(BoardError::DedupeConflict.into());
            }
            let seq = Seq::try_from(old.seq)?;
            return Ok(BoardReply::Posted {
                seq,
                head: board_head(tx).await?.unwrap_or(seq),
            });
        }
    }
    if let Some(recipient) = candidate.recipient.as_ref() {
        registered(tx, &AgentId::parse(recipient)?).await?;
    }
    if let MessageKind::Reply { to } = kind {
        let original = inbox(from, None)
            .filter(message::Column::Seq.eq(to.get()))
            .filter(message::Column::Topic.eq(candidate.topic.as_ref()))
            .one(tx)
            .await?
            .ok_or(BoardError::InvalidReply)?;
        if original.channel != *candidate.channel.as_ref() {
            return Err(BoardError::InvalidReply.into());
        }
    }
    let body = candidate.body.as_ref().clone();
    let result = message::Entity::insert(candidate).exec(tx).await?;
    let seq = Seq::try_from(result.last_insert_id)?;
    record_mentions(tx, seq, from, &body).await?;
    agent::Entity::update_many()
        .col_expr(agent::Column::LastPostSeq, Expr::value(seq.get()))
        .col_expr(agent::Column::LastPostTime, Expr::value(now))
        .filter(agent::Column::Id.eq(from.as_str()))
        .exec(tx)
        .await?;
    wake_mentioned(tx, seq).await?;
    Ok(BoardReply::Posted {
        seq,
        head: board_head(tx).await?.unwrap_or(seq),
    })
}

/// A mention of a stopped agent is a wake signal: it becomes active.
/// `@all` wakes every stopped agent except the sender. Killed stays killed.
async fn wake_mentioned(tx: &DatabaseTransaction, seq: Seq) -> Result<(), StoreError> {
    let mentioned: Vec<String> = mention::Entity::find()
        .select_only()
        .column(mention::Column::Mentioned)
        .filter(mention::Column::Seq.eq(seq.get()))
        .into_tuple()
        .all(tx)
        .await?;
    if mentioned.is_empty() {
        return Ok(());
    }
    agent::Entity::update_many()
        .col_expr(
            agent::Column::State,
            Expr::value(AgentState::Active.as_str()),
        )
        .filter(agent::Column::Id.is_in(mentioned))
        .filter(agent::Column::State.eq(AgentState::Stopped.as_str()))
        .exec(tx)
        .await?;
    Ok(())
}

async fn authorize(
    tx: &DatabaseTransaction,
    authority: &MemberAuthority,
    target: &AgentId,
) -> Result<agent::Model, StoreError> {
    let row = registered(tx, target).await?;
    if !authority.permits(target, row.spawned_by.as_deref()) {
        return Err(BoardError::NotAuthorized.into());
    }
    if let MemberAuthority::Owner { caller } = authority {
        if caller != target {
            registered(tx, caller).await?;
        }
    }
    Ok(row)
}

async fn board_head(tx: &DatabaseTransaction) -> Result<Option<Seq>, StoreError> {
    Ok(message::Entity::find()
        .select_only()
        .column(message::Column::Seq)
        .order_by_desc(message::Column::Seq)
        .into_tuple::<i64>()
        .one(tx)
        .await?
        .map(Seq::try_from)
        .transpose()?)
}

async fn board_title(tx: &DatabaseTransaction) -> Result<Option<String>, StoreError> {
    Ok(meta::Entity::find_by_id(TITLE_KEY)
        .one(tx)
        .await?
        .map(|row| row.value))
}

async fn stale(tx: &DatabaseTransaction, now: i64) -> Result<Vec<BoardClaim>, StoreError> {
    decode_claims(
        claim::Entity::find()
            .filter(claim::Column::ExpiresAt.lte(now))
            .order_by_asc(claim::Column::Resource)
            .all(tx)
            .await?,
    )
}

/// `@name` matches an agent id. `@all` names every other registered agent.
/// A sender does not mention itself, and an unknown name is not an edge.
fn mention_targets(body: &str) -> Vec<String> {
    let mut targets = Vec::new();
    let bytes = body.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'@' {
            index += 1;
            continue;
        }
        let start = index + 1;
        let end = bytes[start..]
            .iter()
            .position(|byte| !is_agent_char(*byte))
            .map_or(bytes.len(), |len| start + len);
        let token = &body[start..end];
        if !token.is_empty() && token.len() <= 64 && !targets.iter().any(|seen| seen == token) {
            targets.push(token.to_owned());
        }
        index = end.max(start);
    }
    targets
}

fn is_agent_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')
}

async fn record_mentions(
    tx: &DatabaseTransaction,
    seq: Seq,
    from: &AgentId,
    body: &str,
) -> Result<(), StoreError> {
    let tokens = mention_targets(body);
    let addressed = channel_mentions(body);
    if tokens.is_empty() && addressed.is_empty() {
        return Ok(());
    }
    let roster: Vec<String> = agent::Entity::find()
        .order_by_asc(agent::Column::Id)
        .all(tx)
        .await?
        .into_iter()
        .map(|row| row.id)
        .filter(|id| id != from.as_str())
        .collect();
    let mut mentioned = Vec::new();
    for token in tokens {
        if token == "all" {
            for id in &roster {
                if !mentioned.iter().any(|seen: &String| seen == id) {
                    mentioned.push(id.clone());
                }
            }
        } else if roster.iter().any(|id| id == &token)
            && !mentioned.iter().any(|seen: &String| seen == &token)
        {
            mentioned.push(token);
        }
    }
    if !addressed.is_empty() {
        let mut active = Vec::new();
        for name in &addressed {
            if name == MAIN_CHANNEL {
                continue;
            }
            if channel::Entity::find_by_id(name)
                .one(tx)
                .await?
                .is_some_and(|row| !row.archived)
            {
                active.push(name.clone());
            }
        }
        if !active.is_empty() {
            let memberships = channel_member::Entity::find().all(tx).await?;
            for row in agent::Entity::find().all(tx).await? {
                if row.id == from.as_str() {
                    continue;
                }
                let subscribed: Vec<String> = memberships
                    .iter()
                    .filter(|member| member.agent_id == row.id)
                    .map(|member| member.channel.clone())
                    .collect();
                let sees_all = sees_every_channel(&row.role, &row.id);
                if channel_mention_calls(body, &subscribed, sees_all, |name| {
                    active.iter().any(|live| live == name)
                }) && !mentioned.iter().any(|seen| seen == &row.id)
                {
                    mentioned.push(row.id);
                }
            }
        }
    }
    if mentioned.is_empty() {
        return Ok(());
    }
    mention::Entity::insert_many(mentioned.into_iter().map(|target| mention::ActiveModel {
        id: NotSet,
        seq: Set(seq.get()),
        sender: Set(from.to_string()),
        mentioned: Set(target),
    }))
    .exec(tx)
    .await?;
    Ok(())
}

async fn graph(tx: &DatabaseTransaction) -> Result<Vec<BoardEdge>, StoreError> {
    let rows = mention::Entity::find()
        .order_by_asc(mention::Column::Sender)
        .order_by_asc(mention::Column::Mentioned)
        .order_by_asc(mention::Column::Seq)
        .all(tx)
        .await?;
    let mut edges = Vec::<BoardEdge>::new();
    for row in rows {
        let seq = Seq::try_from(row.seq)?;
        if let Some(edge) = edges
            .last_mut()
            .filter(|edge| edge.from.as_str() == row.sender && edge.to.as_str() == row.mentioned)
        {
            edge.count += 1;
            edge.last_seq = seq;
            continue;
        }
        edges.push(BoardEdge {
            from: AgentId::parse(row.sender)?,
            to: AgentId::parse(row.mentioned)?,
            count: 1,
            last_seq: seq,
        });
    }
    Ok(edges)
}

async fn acquire(
    tx: &DatabaseTransaction,
    agent: AgentId,
    resources: Vec<ResourceKey>,
    now: i64,
    expires_at: i64,
    note: String,
) -> Result<BoardReply, StoreError> {
    let held = claim::Entity::find()
        .filter(claim::Column::Resource.is_in(resources.iter().map(ResourceKey::as_str)))
        .filter(claim::Column::ExpiresAt.gt(now))
        .filter(claim::Column::Holder.ne(agent.as_str()))
        .order_by_asc(claim::Column::Resource)
        .all(tx)
        .await?;
    if !held.is_empty() {
        return Ok(BoardReply::ClaimDenied {
            held: decode_claims(held)?,
        });
    }
    let claims: Vec<_> = resources
        .into_iter()
        .map(|resource| BoardClaim {
            resource,
            agent: agent.clone(),
            expires_at,
            note: note.clone(),
        })
        .collect();
    claim::Entity::insert_many(claims.iter().map(|item| claim::ActiveModel {
        resource: Set(item.resource.to_string()),
        holder: Set(item.agent.to_string()),
        expires_at: Set(item.expires_at),
        note: Set(item.note.clone()),
    }))
    .on_conflict(
        OnConflict::column(claim::Column::Resource)
            .update_columns([
                claim::Column::Holder,
                claim::Column::ExpiresAt,
                claim::Column::Note,
            ])
            .to_owned(),
    )
    .exec_without_returning(tx)
    .await?;
    Ok(BoardReply::Claimed { claims })
}

async fn snapshot(
    tx: &DatabaseTransaction,
    now: i64,
) -> Result<(Vec<BoardAgent>, Vec<BoardClaim>), StoreError> {
    let agents = agent::Entity::find()
        .order_by_asc(agent::Column::Id)
        .all(tx)
        .await?
        .into_iter()
        .map(|row| {
            Ok(BoardAgent {
                agent: AgentId::parse(row.id)?,
                harness: row.harness,
                role: row.role,
                state: AgentState::parse(&row.state)?,
                last_seen: row.last_seen,
                model: row.model,
                workspace_mode: WorkspaceMode::parse(&row.workspace_mode)?,
                workspace_path: row.workspace_path,
                spawned_by: row.spawned_by.map(AgentId::parse).transpose()?,
                fork_from: row.fork_from.map(AgentId::parse).transpose()?,
                parked_on: row.parked_on.map(Seq::try_from).transpose()?,
                last_read_seq: row.last_read_seq.map(Seq::try_from).transpose()?,
                last_post_seq: row.last_post_seq.map(Seq::try_from).transpose()?,
                last_post_time: row.last_post_time,
            })
        })
        .collect::<Result<_, BoardError>>()?;
    let claims = claim::Entity::find()
        .filter(claim::Column::ExpiresAt.gt(now))
        .order_by_asc(claim::Column::Resource)
        .all(tx)
        .await?;
    Ok((agents, decode_claims(claims)?))
}

fn decode_claims(rows: Vec<claim::Model>) -> Result<Vec<BoardClaim>, StoreError> {
    rows.into_iter()
        .map(|row| {
            Ok(BoardClaim {
                resource: ResourceKey::parse(row.resource)?,
                agent: AgentId::parse(row.holder)?,
                expires_at: row.expires_at,
                note: row.note,
            })
        })
        .collect()
}

struct TaskWrite {
    id: TaskId,
    title: String,
    group: Option<GroupId>,
    owner: Option<AgentId>,
    status: TaskStatus,
    depends_on: Vec<TaskId>,
    priority: TaskPriority,
    claimed_resources: Vec<ResourceKey>,
}

async fn upsert_task(
    tx: &DatabaseTransaction,
    write: TaskWrite,
    now: i64,
) -> Result<BoardReply, StoreError> {
    if let Some(owner) = &write.owner {
        registered(tx, owner).await?;
    }
    if let Some(group_id) = &write.group {
        group::Entity::find_by_id(group_id.as_str())
            .one(tx)
            .await?
            .ok_or(BoardError::Invalid("group"))?;
    }
    let existing = dependency_map(tx).await?;
    if write
        .depends_on
        .iter()
        .any(|dep| !existing.contains_key(dep))
    {
        return Err(BoardError::UnknownTask.into());
    }
    crate::reject_cycle(&write.id, &write.depends_on, &existing)?;
    let prereq_status = statuses_of(tx, &write.depends_on).await?;
    let status = crate::resolve_status(write.status, &prereq_status);
    let id = write.id.clone();
    task::Entity::insert(task::ActiveModel {
        id: Set(write.id.to_string()),
        title: Set(write.title),
        group_id: Set(write.group.map(|id| id.to_string())),
        owner: Set(write.owner.map(|id| id.to_string())),
        status: Set(status.as_str().to_owned()),
        depends_json: Set(serde_json::to_string(
            &write
                .depends_on
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
        )?),
        priority: Set(write.priority.get()),
        resources_json: Set(serde_json::to_string(
            &write
                .claimed_resources
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
        )?),
        updated_at: Set(now),
    })
    .on_conflict(
        OnConflict::column(task::Column::Id)
            .update_columns([
                task::Column::Title,
                task::Column::GroupId,
                task::Column::Owner,
                task::Column::Status,
                task::Column::DependsJson,
                task::Column::Priority,
                task::Column::ResourcesJson,
                task::Column::UpdatedAt,
            ])
            .to_owned(),
    )
    .exec(tx)
    .await?;
    let unblocked = if status.releases_dependents() {
        unblock_dependents(tx, &id, now).await?
    } else {
        Vec::new()
    };
    Ok(BoardReply::TaskSaved {
        task: load_task(tx, &id).await?,
        unblocked,
    })
}

async fn set_task_status(
    tx: &DatabaseTransaction,
    id: TaskId,
    status: TaskStatus,
    now: i64,
) -> Result<BoardReply, StoreError> {
    let row = task::Entity::find_by_id(id.as_str())
        .one(tx)
        .await?
        .ok_or(BoardError::UnknownTask)?;
    let depends_on = decode_ids(&row.depends_json)?;
    let prereq_status = statuses_of(tx, &depends_on).await?;
    let status = crate::resolve_status(status, &prereq_status);
    let mut update: task::ActiveModel = row.into();
    update.status = Set(status.as_str().to_owned());
    update.updated_at = Set(now);
    update.update(tx).await?;
    let unblocked = if status.releases_dependents() {
        unblock_dependents(tx, &id, now).await?
    } else {
        Vec::new()
    };
    Ok(BoardReply::TaskSaved {
        task: load_task(tx, &id).await?,
        unblocked,
    })
}

async fn unblock_dependents(
    tx: &DatabaseTransaction,
    finished: &TaskId,
    now: i64,
) -> Result<Vec<TaskId>, StoreError> {
    let tasks = load_tasks(tx).await?;
    let ready = crate::newly_unblocked(&tasks, finished);
    let mut unblocked = Vec::new();
    for task in ready {
        task::Entity::update_many()
            .col_expr(
                task::Column::Status,
                Expr::value(TaskStatus::Pending.as_str()),
            )
            .col_expr(task::Column::UpdatedAt, Expr::value(now))
            .filter(task::Column::Id.eq(task.id.as_str()))
            .filter(task::Column::Status.eq(TaskStatus::Blocked.as_str()))
            .exec(tx)
            .await?;
        unblocked.push(task.id.clone());
    }
    Ok(unblocked)
}

async fn dependency_map(
    tx: &DatabaseTransaction,
) -> Result<std::collections::BTreeMap<TaskId, Vec<TaskId>>, StoreError> {
    let mut map = std::collections::BTreeMap::new();
    for row in task::Entity::find().all(tx).await? {
        map.insert(TaskId::parse(row.id)?, decode_ids(&row.depends_json)?);
    }
    Ok(map)
}

async fn statuses_of(
    tx: &DatabaseTransaction,
    ids: &[TaskId],
) -> Result<Vec<TaskStatus>, StoreError> {
    let mut statuses = Vec::with_capacity(ids.len());
    for id in ids {
        let row = task::Entity::find_by_id(id.as_str())
            .one(tx)
            .await?
            .ok_or(BoardError::UnknownTask)?;
        statuses.push(TaskStatus::parse(&row.status)?);
    }
    Ok(statuses)
}

fn decode_ids(json: &str) -> Result<Vec<TaskId>, StoreError> {
    let raw: Vec<String> = serde_json::from_str(json)
        .map_err(|_private| BoardError::Invalid("stored task dependency"))?;
    raw.into_iter()
        .map(TaskId::parse)
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

fn decode_resources(json: &str) -> Result<Vec<ResourceKey>, StoreError> {
    let raw: Vec<String> = serde_json::from_str(json)
        .map_err(|_private| BoardError::Invalid("stored task resource"))?;
    raw.into_iter()
        .map(ResourceKey::parse)
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

async fn load_task(tx: &DatabaseTransaction, id: &TaskId) -> Result<Task, StoreError> {
    let row = task::Entity::find_by_id(id.as_str())
        .one(tx)
        .await?
        .ok_or(BoardError::UnknownTask)?;
    decode_task(tx, row).await
}

async fn load_tasks(tx: &DatabaseTransaction) -> Result<Vec<Task>, StoreError> {
    let rows = task::Entity::find()
        .order_by_desc(task::Column::Priority)
        .order_by_asc(task::Column::Id)
        .all(tx)
        .await?;
    let mut tasks = Vec::with_capacity(rows.len());
    for row in rows {
        tasks.push(decode_task(tx, row).await?);
    }
    Ok(tasks)
}

async fn decode_task(tx: &DatabaseTransaction, row: task::Model) -> Result<Task, StoreError> {
    let refs: Vec<String> = artifact::Entity::find()
        .filter(artifact::Column::TaskId.eq(&row.id))
        .order_by_asc(artifact::Column::CreatedAt)
        .order_by_asc(artifact::Column::Id)
        .all(tx)
        .await?
        .into_iter()
        .map(|row| row.id)
        .collect();
    Ok(Task {
        id: TaskId::parse(row.id)?,
        title: row.title,
        group: row.group_id.map(GroupId::parse).transpose()?,
        owner: row.owner.map(AgentId::parse).transpose()?,
        status: TaskStatus::parse(&row.status)?,
        depends_on: decode_ids(&row.depends_json)?,
        priority: TaskPriority::new(row.priority)?,
        artifact_refs: refs,
        claimed_resources: decode_resources(&row.resources_json)?,
        updated_at: row.updated_at,
    })
}

async fn task_edges(tx: &DatabaseTransaction) -> Result<Vec<TaskEdge>, StoreError> {
    let mut edges = Vec::new();
    for task in load_tasks(tx).await? {
        for to in task.depends_on {
            edges.push(TaskEdge {
                from: task.id.clone(),
                to,
            });
        }
    }
    Ok(edges)
}

async fn load_overview(tx: &DatabaseTransaction) -> Result<Overview, StoreError> {
    let goal = meta::Entity::find_by_id(GOAL_KEY)
        .one(tx)
        .await?
        .map(|row| row.value);
    let groups = group::Entity::find()
        .order_by_asc(group::Column::Position)
        .order_by_asc(group::Column::Id)
        .all(tx)
        .await?
        .into_iter()
        .map(|row| {
            Ok(OverviewGroup {
                id: GroupId::parse(row.id)?,
                title: row.title,
                position: row.position,
                status: GroupStatus::parse(&row.status)?,
                owner: row.owner.map(AgentId::parse).transpose()?,
                summary: row.summary,
            })
        })
        .collect::<Result<Vec<_>, BoardError>>()?;
    let artifacts = artifact::Entity::find()
        .order_by_asc(artifact::Column::CreatedAt)
        .order_by_asc(artifact::Column::Id)
        .all(tx)
        .await?
        .into_iter()
        .map(|row| {
            Ok(Artifact {
                id: row.id,
                kind: ArtifactKind::parse(&row.kind)?,
                title: row.title,
                target: row.target,
                task: row.task_id.map(TaskId::parse).transpose()?,
                group: row.group_id.map(GroupId::parse).transpose()?,
                created_at: row.created_at,
            })
        })
        .collect::<Result<Vec<_>, BoardError>>()?;
    let plan = meta::Entity::find_by_id(PLAN_KEY)
        .one(tx)
        .await?
        .map(|row| serde_json::from_str::<CoordinatorPlan>(&row.value))
        .transpose()?;
    Ok(assemble_overview(goal, groups, artifacts, plan))
}

async fn check_stall(
    tx: &DatabaseTransaction,
    now: i64,
    silence_secs: u32,
    mention_secs: u32,
) -> Result<crate::MonitorReport, StoreError> {
    let last_post_at = message::Entity::find()
        .select_only()
        .column(message::Column::CreatedAt)
        .order_by_desc(message::Column::CreatedAt)
        .order_by_desc(message::Column::Seq)
        .into_tuple::<i64>()
        .one(tx)
        .await?;
    let agents = agent::Entity::find()
        .order_by_desc(agent::Column::LastSeen)
        .all(tx)
        .await?;
    let fallback = agents.iter().find_map(|row| {
        AgentState::parse(&row.state)
            .ok()
            .filter(|state| !state.is_terminal())
            .and(AgentId::parse(row.id.clone()).ok())
    });
    let stale_claims = stale(tx, now).await?;
    let mentions = unacked_mentions(tx, now, mention_secs).await?;
    let tasks = load_tasks(tx).await?;
    let done: std::collections::BTreeSet<&TaskId> = tasks
        .iter()
        .filter(|task| task.status.releases_dependents())
        .map(|task| &task.id)
        .collect();
    let ready_blocked: Vec<Task> = tasks
        .iter()
        .filter(|task| {
            let ready = task.depends_on.iter().all(|dep| done.contains(dep));
            (task.status == TaskStatus::Blocked && ready)
                || (task.status == TaskStatus::Pending && task.owner.is_none() && ready)
        })
        .cloned()
        .collect();
    Ok(stall_report(StallInput {
        now,
        silence_secs,
        mention_secs,
        last_post_at,
        fallback_member: fallback.as_ref(),
        stale_claims: &stale_claims,
        unacked_mentions: &mentions,
        ready_blocked: &ready_blocked,
    }))
}

/// Mention posts older than the SLA whose recipient has not acknowledged them.
/// A broadcast mention counts when any named agent still sits behind it.
async fn unacked_mentions(
    tx: &DatabaseTransaction,
    now: i64,
    mention_secs: u32,
) -> Result<Vec<UnackedMention>, StoreError> {
    let cutoff = now.saturating_sub(i64::from(mention_secs));
    let rows = mention::Entity::find()
        .order_by_asc(mention::Column::Seq)
        .all(tx)
        .await?;
    let mut seen = Vec::new();
    let mut messages = Vec::new();
    for row in rows {
        if !seen.contains(&row.seq) {
            seen.push(row.seq);
        } else {
            continue;
        }
        let message = message::Entity::find_by_id(row.seq).one(tx).await?;
        let Some(message) = message else {
            continue;
        };
        if message.created_at > cutoff {
            continue;
        }
        let named = mention::Entity::find()
            .filter(mention::Column::Seq.eq(row.seq))
            .all(tx)
            .await?;
        let member = if let Some(recipient) = &message.recipient {
            agent_behind(tx, recipient, message.seq)
                .await?
                .then_some(recipient.clone())
        } else {
            let mut waiting = None;
            for edge in &named {
                if agent_behind(tx, &edge.mentioned, message.seq).await? {
                    waiting = Some(edge.mentioned.clone());
                    break;
                }
            }
            waiting
        };
        if let Some(member) = member {
            messages.push(UnackedMention {
                message: decode_message(message)?,
                member: AgentId::parse(member)?,
            });
        }
    }
    Ok(messages)
}

async fn agent_behind(tx: &DatabaseTransaction, id: &str, seq: i64) -> Result<bool, StoreError> {
    Ok(agent::Entity::find_by_id(id)
        .one(tx)
        .await?
        .is_some_and(|row| row.cursor.unwrap_or(0) < seq))
}

fn decode_message(row: message::Model) -> Result<BoardMessage, StoreError> {
    Ok(BoardMessage {
        seq: Seq::try_from(row.seq)?,
        from: AgentId::parse(row.sender)?,
        sender_role: row.sender_role,
        topic: Topic::parse(row.topic)?,
        to: row.recipient.map(AgentId::parse).transpose()?,
        kind: serde_json::from_str(&row.kind_json)
            // A decoder error can quote the private contents of a corrupt row.
            .map_err(|_private_error| BoardError::Invalid("stored message kind"))?,
        body: row.body,
        created_at: row.created_at,
        channel: if row.channel.is_empty() {
            MAIN_CHANNEL.to_owned()
        } else {
            row.channel
        },
    })
}

#[cfg(test)]
mod schema_compat_tests {
    use super::*;

    #[test]
    fn unknown_applied_migration_is_newer_than_binary() {
        let future = "m29991231_000001_future_feature".to_owned();
        let mut applied = migration::known_migrations();
        applied.push(future.clone());
        let err = check_schema_compatibility(applied).expect_err("newer schema");
        assert!(matches!(
            &err,
            StoreError::SchemaNewerThanBinary { unknown } if unknown == &vec![future.clone()]
        ));
        let message = err.to_string();
        assert!(message.contains("database schema is newer than this binary"));
        assert!(message.contains(&future));
        assert!(message.contains("rebuild from current main"));
        assert!(!message.contains("migration file is missing"));
    }

    #[test]
    fn known_applied_migrations_are_compatible() {
        check_schema_compatibility(migration::known_migrations()).expect("compatible");
        check_schema_compatibility(migration::known_migrations().into_iter().take(2))
            .expect("older schema still opens");
    }
}
