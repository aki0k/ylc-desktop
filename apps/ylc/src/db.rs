use std::{collections::HashSet, path::Path, sync::{Arc, Mutex, PoisonError, mpsc::{self, SyncSender}}, thread::{self, JoinHandle}, time::{Duration, SystemTime, UNIX_EPOCH}};

use rusqlite::{Connection, OptionalExtension as _, params};
use ylc_core::ChannelId;
use ylc_server::{BlockUserRequest, BlockedUserRecord, ModerationLogEntry, ModerationLogQuery};

const LOG_LIMIT: u16 = 500;
const LOG_QUEUE: usize = 256;

const SCHEMA: &str = "
CREATE TABLE blocked_users (
	channel_id TEXT PRIMARY KEY NOT NULL,
	author_name TEXT,
	reason TEXT,
	last_message TEXT,
	blocked_at INTEGER NOT NULL,
	updated_at INTEGER NOT NULL
);
CREATE INDEX idx_blocked_users_blocked_at ON blocked_users (blocked_at DESC);
CREATE TABLE moderation_log (
	id INTEGER PRIMARY KEY AUTOINCREMENT,
	message_id TEXT UNIQUE,
	channel_id TEXT,
	author_name TEXT NOT NULL,
	message_text TEXT NOT NULL,
	action TEXT NOT NULL,
	reason_kind TEXT NOT NULL,
	reason_detail TEXT,
	created_at INTEGER NOT NULL
);
CREATE INDEX idx_moderation_log_created_at ON moderation_log (created_at DESC);
CREATE INDEX idx_moderation_log_channel_id ON moderation_log (channel_id);
PRAGMA user_version = 1;
";

pub(crate) struct SqliteStore(Mutex<Connection>);

impl SqliteStore {
	pub fn open(path: &Path) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
		if let Some(parent) = path.parent() {
			std::fs::create_dir_all(parent)?;
		}
		let existed = path.exists();
		prepare_private_file(path)?;
		let mut db = Connection::open(path)?;
		db.busy_timeout(Duration::from_secs(5))?;
		let version: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
		match version {
			0 => {
				if existed {
					let backup = path.with_extension(format!("pre-migration-{}.db", epoch_ms()));
					prepare_private_file(&backup)?;
					db.execute("VACUUM INTO ?1", [backup.to_string_lossy().as_ref()])?;
				}
				let tx = db.transaction()?;
				tx.execute_batch(SCHEMA)?;
				tx.commit()?;
			}
			1 => {}
			_ => return Err(format!("unsupported moderation database version {version}").into()),
		}
		db.pragma_update(None, "journal_mode", "WAL")?;
		db.pragma_update(None, "synchronous", "NORMAL")?;
		db.pragma_update(None, "foreign_keys", "ON")?;
		Ok(Self(Mutex::new(db)))
	}

	pub fn import_blocks(&self, ids: &[String]) -> rusqlite::Result<()> {
		let mut db = self.0.lock().unwrap_or_else(PoisonError::into_inner);
		let tx = db.transaction()?;
		for id in ids.iter().filter_map(|raw| ChannelId::parse(raw)) {
			tx.execute(
				"INSERT OR IGNORE INTO blocked_users (channel_id, blocked_at, updated_at) VALUES (?1, ?2, ?2)",
				params![id.as_str(), epoch_ms()],
			)?;
		}
		tx.commit()
	}

	pub fn blocked_users(&self) -> rusqlite::Result<Vec<BlockedUserRecord>> {
		let db = self.0.lock().unwrap_or_else(PoisonError::into_inner);
		let mut stmt = db.prepare(
			"SELECT channel_id, author_name, reason, last_message, blocked_at, updated_at
			 FROM blocked_users ORDER BY blocked_at DESC, channel_id",
		)?;
		stmt
			.query_map([], |row| {
				Ok(BlockedUserRecord {
					channel_id:   row.get(0)?,
					author_name:  row.get(1)?,
					reason:       row.get(2)?,
					last_message: row.get(3)?,
					blocked_at:   row.get(4)?,
					updated_at:   row.get(5)?,
				})
			})?
			.collect()
	}

	pub fn block(&self, id: &ChannelId, req: &BlockUserRequest) -> rusqlite::Result<bool> {
		let mut db = self.0.lock().unwrap_or_else(PoisonError::into_inner);
		let tx = db.transaction()?;
		let exists = tx
			.query_row("SELECT 1 FROM blocked_users WHERE channel_id = ?1", [id.as_str()], |row| {
				row.get::<_, i64>(0)
			})
			.optional()?
			.is_some();
		let name = bounded(req.name.as_deref(), 256);
		let reason = bounded(req.reason.as_deref(), 256);
		let message = bounded(req.message_text.as_deref(), 16_384);
		tx.execute(
			"INSERT INTO blocked_users (channel_id, author_name, reason, last_message, blocked_at, updated_at)
			VALUES (?1, ?2, ?3, ?4, ?5, ?5)
			ON CONFLICT(channel_id) DO UPDATE SET
				author_name = coalesce(excluded.author_name, author_name),
				reason = coalesce(excluded.reason, reason),
				last_message = coalesce(excluded.last_message, last_message),
				updated_at = excluded.updated_at",
			params![id.as_str(), name, reason, message, epoch_ms()],
		)?;
		tx.commit()?;
		Ok(!exists)
	}

	pub fn unblock(&self, id: &ChannelId) -> rusqlite::Result<bool> {
		let db = self.0.lock().unwrap_or_else(PoisonError::into_inner);
		db.execute("DELETE FROM blocked_users WHERE channel_id = ?1", [id.as_str()]).map(|n| n > 0)
	}

	pub fn replace_blocks(&self, ids: &[ChannelId]) -> rusqlite::Result<()> {
		let mut db = self.0.lock().unwrap_or_else(PoisonError::into_inner);
		let tx = db.transaction()?;
		let existing = {
			let mut stmt = tx.prepare("SELECT channel_id FROM blocked_users")?;
			stmt.query_map([], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?
		};
		let target: HashSet<_> = ids.iter().map(ChannelId::as_str).collect();
		for id in existing {
			if !target.contains(id.as_str()) {
				tx.execute("DELETE FROM blocked_users WHERE channel_id = ?1", [&id])?;
			}
		}
		for id in target {
			tx.execute(
				"INSERT OR IGNORE INTO blocked_users (channel_id, blocked_at, updated_at) VALUES (?1, ?2, ?2)",
				params![id, epoch_ms()],
			)?;
		}
		tx.commit()
	}

	fn write_log(&self, entries: &[ModerationLogEntry]) -> rusqlite::Result<()> {
		let mut db = self.0.lock().unwrap_or_else(PoisonError::into_inner);
		let tx = db.transaction()?;
		{
			let mut insert = tx.prepare(
				"INSERT INTO moderation_log
					(message_id, channel_id, author_name, message_text, action, reason_kind, reason_detail, created_at)
				VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
				ON CONFLICT(message_id) DO UPDATE SET
					action = excluded.action, reason_kind = excluded.reason_kind,
					reason_detail = excluded.reason_detail, created_at = excluded.created_at",
			)?;
			for entry in entries {
				insert.execute(params![
					entry.message_id,
					entry.channel_id,
					entry.author_name,
					entry.message_text,
					entry.action,
					entry.reason_kind,
					entry.reason_detail,
					entry.created_at
				])?;
			}
		}
		tx.execute(
			"DELETE FROM moderation_log WHERE id IN (
				SELECT id FROM moderation_log ORDER BY created_at DESC, id DESC LIMIT -1 OFFSET ?1
			)",
			[LOG_LIMIT],
		)?;
		tx.commit()
	}

	pub fn moderation_log(
		&self,
		query: &ModerationLogQuery,
	) -> rusqlite::Result<Vec<ModerationLogEntry>> {
		let q = bounded(query.q.as_deref(), 256).map(str::to_lowercase);
		let db = self.0.lock().unwrap_or_else(PoisonError::into_inner);
		let mut stmt = db.prepare(
			"SELECT id, message_id, channel_id, author_name, message_text, action, reason_kind, reason_detail, created_at
			 FROM moderation_log WHERE (?1 IS NULL OR reason_kind = ?1)
			 ORDER BY created_at DESC, id DESC",
		)?;
		let rows = stmt.query_map([query.reason.as_deref()], |row| {
			Ok(ModerationLogEntry {
				id:            row.get(0)?,
				message_id:    row.get(1)?,
				channel_id:    row.get(2)?,
				author_name:   row.get(3)?,
				message_text:  row.get(4)?,
				action:        row.get(5)?,
				reason_kind:   row.get(6)?,
				reason_detail: row.get(7)?,
				created_at:    row.get(8)?,
			})
		})?;
		let mut result = Vec::new();
		for row in rows {
			let row = row?;
			if q.as_ref().is_none_or(|needle| {
				[
					row.author_name.as_str(),
					row.channel_id.as_deref().unwrap_or_default(),
					row.message_text.as_str(),
				]
				.iter()
				.any(|text| text.to_lowercase().contains(needle))
			}) {
				result.push(row);
				if result.len() >= query.limit.unwrap_or(100).clamp(1, usize::from(LOG_LIMIT)) {
					break;
				}
			}
		}
		Ok(result)
	}

	fn clear_log(&self) -> rusqlite::Result<()> {
		let db = self.0.lock().unwrap_or_else(PoisonError::into_inner);
		db.execute("DELETE FROM moderation_log", []).map(|_| ())
	}
}

#[cfg(unix)]
fn prepare_private_file(path: &Path) -> std::io::Result<()> {
	use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};

	let file =
		std::fs::OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(path)?;
	file.set_permissions(std::fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
#[expect(clippy::unnecessary_wraps, reason = "keeps the signature of the fallible Unix version")]
fn prepare_private_file(_path: &Path) -> std::io::Result<()> { Ok(()) }

fn bounded(raw: Option<&str>, max: usize) -> Option<&str> {
	let raw = raw?.trim();
	if raw.is_empty() {
		return None;
	}
	let end = raw.char_indices().nth(max).map_or(raw.len(), |(index, _)| index);
	Some(&raw[..end])
}

pub(crate) fn epoch_ms() -> i64 {
	let millis = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
	i64::try_from(millis).unwrap_or(i64::MAX)
}

enum LogCommand {
	Record(ModerationLogEntry),
	Flush(mpsc::Sender<()>),
	Clear(mpsc::Sender<rusqlite::Result<()>>),
	Stop,
}

pub(crate) struct AuditWriter {
	tx:     SyncSender<LogCommand>,
	worker: Option<JoinHandle<()>>,
}

impl AuditWriter {
	pub fn start(db: Arc<SqliteStore>) -> std::io::Result<Self> {
		let (tx, rx) = mpsc::sync_channel(LOG_QUEUE);
		let worker = thread::Builder::new().name("ylc-moderation-log".to_owned()).spawn(move || {
			let mut pending = None;
			while let Some(command) = pending.take().or_else(|| rx.recv().ok()) {
				match command {
					LogCommand::Record(entry) => {
						let mut batch = vec![entry];
						while batch.len() < LOG_QUEUE {
							match rx.try_recv() {
								Ok(LogCommand::Record(entry)) => batch.push(entry),
								Ok(next) => {
									pending = Some(next);
									break;
								}
								Err(_) => break,
							}
						}
						if let Err(error) = db.write_log(&batch) {
							tracing::error!(%error, rows = batch.len(), "Could not write moderation audit");
						}
					}
					LogCommand::Flush(reply) => {
						let _ = reply.send(());
					}
					LogCommand::Clear(reply) => {
						let _ = reply.send(db.clear_log());
					}
					LogCommand::Stop => break,
				}
			}
		})?;
		Ok(Self { tx, worker: Some(worker) })
	}

	pub fn recorder(&self) -> impl Fn(ModerationLogEntry) + Send + Sync + 'static {
		let tx = self.tx.clone();
		move |entry| {
			if tx.try_send(LogCommand::Record(entry)).is_err() {
				tracing::warn!("Moderation audit queue could not accept an entry");
			}
		}
	}

	pub fn flush(&self) -> rusqlite::Result<()> {
		let (reply, rx) = mpsc::channel();
		self.tx.send(LogCommand::Flush(reply)).map_err(|_| rusqlite::Error::InvalidQuery)?;
		rx.recv().map_err(|_| rusqlite::Error::InvalidQuery)
	}

	pub fn clear(&self) -> rusqlite::Result<()> {
		let (reply, rx) = mpsc::channel();
		self.tx.send(LogCommand::Clear(reply)).map_err(|_| rusqlite::Error::InvalidQuery)?;
		rx.recv().map_err(|_| rusqlite::Error::InvalidQuery)?
	}
}

impl Drop for AuditWriter {
	fn drop(&mut self) {
		let _ = self.tx.send(LogCommand::Stop);
		if let Some(worker) = self.worker.take() {
			let _ = worker.join();
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn retains_newest_500_entries_and_queries_original_text() {
		let connection = Connection::open_in_memory().unwrap();
		connection.execute_batch(SCHEMA).unwrap();
		let store = SqliteStore(Mutex::new(connection));
		let entries: Vec<_> = (1..=510)
			.map(|id| ModerationLogEntry {
				id:            0,
				message_id:    Some(format!("message-{id}")),
				channel_id:    None,
				author_name:   "@author".to_owned(),
				message_text:  format!("Nội dung {id}"),
				action:        "mask".to_owned(),
				reason_kind:   "custom".to_owned(),
				reason_detail: None,
				created_at:    id,
			})
			.collect();
		store.write_log(&entries).unwrap();
		let query = ModerationLogQuery { limit: Some(1_000), ..Default::default() };
		let retained = store.moderation_log(&query).unwrap();
		assert_eq!(retained.len(), 500);
		assert_eq!(retained.first().unwrap().created_at, 510);
		assert_eq!(retained.last().unwrap().created_at, 11);

		let query = ModerationLogQuery {
			q:      Some("NỘI DUNG 509".to_owned()),
			reason: Some("custom".to_owned()),
			limit:  Some(1),
		};
		assert_eq!(store.moderation_log(&query).unwrap()[0].created_at, 509);
		assert!(
			store
				.moderation_log(&ModerationLogQuery { reason: Some("spam".to_owned()), ..query })
				.unwrap()
				.is_empty()
		);
	}
}
