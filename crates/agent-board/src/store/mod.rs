//! Private agent coordination, isolated from the application ledger.
#![forbid(unsafe_code)]

mod entities;
mod migration;

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{
    brief_body, AgentId, AgentState, BoardAgent, BoardClaim, BoardCommand, BoardEdge, BoardError,
    BoardMessage, BoardReply, MessageKind, ResourceKey, Seq, Topic, BRIEF_TOPIC,
};
use sea_orm::{
    sea_query::OnConflict, ActiveModelTrait, ColumnTrait, Condition, Database, DatabaseConnection,
    DatabaseTransaction, EntityTrait, NotSet, QueryFilter, QueryOrder, QuerySelect, Set,
};
use sea_orm_migration::{MigratorTrait, SchemaManager};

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
}
use entities::{agent, claim, mention, message};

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
        } => {
            // Only the agent row changes: claims keep their holder and expiry.
            agent::Entity::insert(agent::ActiveModel {
                id: Set(id.to_string()),
                harness: Set(harness.clone()),
                role: Set(role.clone()),
                state: Set(state.as_str().to_owned()),
                last_seen: Set(now),
                cursor: Set(None),
            })
            .on_conflict(
                OnConflict::column(agent::Column::Id)
                    .update_columns([
                        agent::Column::Harness,
                        agent::Column::Role,
                        agent::Column::State,
                        agent::Column::LastSeen,
                    ])
                    .to_owned(),
            )
            .exec(tx)
            .await?;
            let (agents, claims) = snapshot(tx, now).await?;
            return Ok(BoardReply::Joined { agents, claims });
        }
        BoardCommand::Status => {
            let (agents, claims) = snapshot(tx, now).await?;
            let stale_claims = decode_claims(
                claim::Entity::find()
                    .filter(claim::Column::ExpiresAt.lte(now))
                    .order_by_asc(claim::Column::Resource)
                    .all(tx)
                    .await?,
            )?;
            return Ok(BoardReply::Status {
                agents,
                claims,
                stale_claims,
            });
        }
        BoardCommand::Graph => {
            return Ok(BoardReply::Graph {
                edges: graph(tx).await?,
            });
        }
        BoardCommand::Export => {
            let (agents, claims) = snapshot(tx, now).await?;
            let stale_claims = decode_claims(
                claim::Entity::find()
                    .filter(claim::Column::ExpiresAt.lte(now))
                    .order_by_asc(claim::Column::Resource)
                    .all(tx)
                    .await?,
            )?;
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
            });
        }
        BoardCommand::Post { from, .. } => from,
        BoardCommand::Brief { agent, .. }
        | BoardCommand::Read { agent, .. }
        | BoardCommand::Claim { agent, .. }
        | BoardCommand::Release { agent, .. }
        | BoardCommand::Reap { agent, .. } => agent,
    };
    let row = registered(tx, actor).await?;
    let mut cursor = row.cursor.map(Seq::try_from).transpose()?;
    let mut update: agent::ActiveModel = row.into();
    update.last_seen = Set(now);
    let reply = match cmd {
        BoardCommand::Post {
            from,
            topic,
            to,
            kind,
            body,
            dedupe_key,
        } => {
            let candidate = message::ActiveModel {
                seq: NotSet,
                sender: Set(from.to_string()),
                topic: Set(topic.to_string()),
                recipient: Set(to.map(|id| id.to_string())),
                kind_json: Set(serde_json::to_string(&kind)?),
                body: Set(body),
                dedupe_key: Set(dedupe_key),
                created_at: Set(now),
            };
            post(tx, candidate, &from, kind).await?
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
                sender: Set(agent.to_string()),
                topic: Set(BRIEF_TOPIC.to_owned()),
                recipient: Set(None),
                kind_json: Set(serde_json::to_string(&MessageKind::Request)?),
                body: Set(brief_body(&worker, &role, &body)),
                dedupe_key: Set(None),
                created_at: Set(now),
            };
            post(tx, candidate, &agent, MessageKind::Request).await?
        }
        BoardCommand::Read {
            agent,
            ack_through,
            topic,
            limit,
        } => {
            if let Some(ack) = ack_through.filter(|&ack| Some(ack) > cursor) {
                // Only an inbox sequence in the next page can move the global cursor.
                let page = inbox(&agent, cursor)
                    .select_only()
                    .column(message::Column::Seq)
                    .limit(u64::from(crate::MAX_PAGE_SIZE))
                    .into_tuple::<i64>()
                    .all(tx)
                    .await?;
                if !page.contains(&ack.get()) {
                    return Err(BoardError::Invalid("ack_through").into());
                }
                cursor = Some(ack);
                update.cursor = Set(Some(ack.get()));
            }
            let mut query = inbox(&agent, cursor);
            if let Some(topic) = topic {
                query = query.filter(message::Column::Topic.eq(topic.as_str()));
            }
            let messages = query
                .limit(u64::from(limit))
                .all(tx)
                .await?
                .into_iter()
                .map(decode_message)
                .collect::<Result<_, _>>()?;
            let mentioned = mentioned_since(tx, &agent, cursor).await?;
            BoardReply::Messages {
                messages,
                cursor,
                mentioned,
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
        BoardCommand::Join { .. }
        | BoardCommand::Status
        | BoardCommand::Graph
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
) -> Result<bool, StoreError> {
    let seqs = mention::Entity::find()
        .select_only()
        .column(mention::Column::Seq)
        .filter(mention::Column::Mentioned.eq(id.as_str()))
        .filter(mention::Column::Seq.gt(cursor.map_or(0, Seq::get)))
        .into_tuple::<i64>()
        .all(tx)
        .await?;
    if seqs.is_empty() {
        return Ok(false);
    }
    // A direct message to someone else can name this agent; it is not visible here.
    Ok(inbox(id, cursor)
        .filter(message::Column::Seq.is_in(seqs))
        .one(tx)
        .await?
        .is_some())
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

async fn post(
    tx: &DatabaseTransaction,
    candidate: message::ActiveModel,
    from: &AgentId,
    kind: MessageKind,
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
            {
                return Err(BoardError::DedupeConflict.into());
            }
            return Ok(BoardReply::Posted {
                seq: Seq::try_from(old.seq)?,
            });
        }
    }
    if let Some(recipient) = candidate.recipient.as_ref() {
        registered(tx, &AgentId::parse(recipient)?).await?;
    }
    if let MessageKind::Reply { to } = kind {
        inbox(from, None)
            .filter(message::Column::Seq.eq(to.get()))
            .filter(message::Column::Topic.eq(candidate.topic.as_ref()))
            .one(tx)
            .await?
            .ok_or(BoardError::InvalidReply)?;
    }
    let body = candidate.body.as_ref().clone();
    let result = message::Entity::insert(candidate).exec(tx).await?;
    let seq = Seq::try_from(result.last_insert_id)?;
    record_mentions(tx, seq, from, &body).await?;
    Ok(BoardReply::Posted { seq })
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
    if tokens.is_empty() {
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

fn decode_message(row: message::Model) -> Result<BoardMessage, StoreError> {
    Ok(BoardMessage {
        seq: Seq::try_from(row.seq)?,
        from: AgentId::parse(row.sender)?,
        topic: Topic::parse(row.topic)?,
        to: row.recipient.map(AgentId::parse).transpose()?,
        kind: serde_json::from_str(&row.kind_json)
            // A decoder error can quote the private contents of a corrupt row.
            .map_err(|_private_error| BoardError::Invalid("stored message kind"))?,
        body: row.body,
        created_at: row.created_at,
    })
}
