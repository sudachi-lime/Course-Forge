//! Local SQLite storage: study sessions, the card queue and ingested notes.
//!
//! This is the only module that knows the table layout.

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, TransactionBehavior, params};
use thiserror::Error;

use crate::ingestion::Citation;
use crate::pack::check_slug;
use crate::policy::GatedRequest;

/// Bump this and add a step in `init` whenever the tables change.
const DB_VERSION: i64 = 5;

const MIGRATION_1: &str = "
CREATE TABLE study_sessions (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    mode       TEXT NOT NULL,
    context    TEXT NOT NULL,
    prompt     TEXT NOT NULL,
    attempt    TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE TABLE card_drafts (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    course_code TEXT NOT NULL COLLATE NOCASE,
    front       TEXT NOT NULL,
    back        TEXT NOT NULL,
    status      TEXT NOT NULL DEFAULT 'pending'
                CHECK (status IN ('pending', 'pushed')),
    created_at  TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE (course_code, front)
);
";

const MIGRATION_2: &str = "
CREATE TABLE IF NOT EXISTS content (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    content_hash TEXT NOT NULL UNIQUE,
    content    TEXT NOT NULL,
    source_path TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE TABLE IF NOT EXISTS citations (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    content_id INTEGER NOT NULL,
    text       TEXT NOT NULL,
    source     TEXT NOT NULL,
    citation_type TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    FOREIGN KEY (content_id) REFERENCES content(id)
);
";

#[derive(Debug, Error)]
pub enum DbError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("database version {0} is newer than this program supports; upgrade course-forge")]
    NewerSchema(i64),
    #[error("card {0} cannot be empty")]
    EmptyField(&'static str),
    #[error("invalid course code {0:?}")]
    InvalidCourseCode(String),
    #[error("that course already has a card with this front")]
    DuplicateCard,
    #[error("no pending card with id {0}")]
    NoPendingCard(i64),
}

/// A card waiting to be sent to Anki.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardDraft {
    pub id: i64,
    pub course_code: String,
    pub front: String,
    pub back: String,
}

/// One saved attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    pub id: i64,
    pub mode: String,
    pub context: String,
    pub prompt: String,
    pub attempt: String,
    pub created_at: String,
    /// `None` if no model answered.
    pub feedback: Option<String>,
}

#[derive(Debug)]
pub struct Database {
    conn: Connection,
}

impl Database {
    /// Open or create the database. The parent directory must exist.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, DbError> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self, DbError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self, DbError> {
        conn.busy_timeout(Duration::from_secs(5))?;
        // Immediate: two processes starting at once cannot both migrate.
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > DB_VERSION {
            return Err(DbError::NewerSchema(version));
        }
        if version == 0 {
            set_aside_old_card_table(&tx)?;
            tx.execute_batch(MIGRATION_1)?;
        }
        // Version 2 databases may be missing these tables, because an earlier
        // build marked new databases as 2 without creating them. The statements
        // use IF NOT EXISTS, so running them again is harmless.
        if version < 3 {
            tx.execute_batch(MIGRATION_2)?;
        }
        // Version 4 renamed the "socratic_quiz" mode to "quiz".
        if version < 4 {
            tx.execute(
                "UPDATE study_sessions SET mode = 'quiz' WHERE mode = 'socratic_quiz'",
                [],
            )?;
        }
        // Version 5 keeps the model's feedback next to the attempt.
        if version < 5 {
            tx.execute_batch("ALTER TABLE study_sessions ADD COLUMN feedback TEXT")?;
        }
        tx.pragma_update(None, "user_version", DB_VERSION)?;
        tx.commit()?;
        Ok(Self { conn })
    }

    /// Only accepts a request that passed the study gate.
    pub fn record_session(&self, request: &GatedRequest) -> Result<i64, DbError> {
        self.conn.execute(
            "INSERT INTO study_sessions (mode, context, prompt, attempt)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                request.mode().as_str(),
                request.context().as_str(),
                request.prompt(),
                request.attempt()
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn save_feedback(&self, session_id: i64, feedback: &str) -> Result<(), DbError> {
        self.conn.execute(
            "UPDATE study_sessions SET feedback = ?1 WHERE id = ?2",
            params![feedback, session_id],
        )?;
        Ok(())
    }

    /// Newest first.
    pub fn sessions(&self) -> Result<Vec<SessionSummary>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, mode, context, prompt, attempt, created_at, feedback
             FROM study_sessions ORDER BY id DESC",
        )?;
        let rows = stmt.query_map([], read_session)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// One saved attempt, or `None` if there is no such ID.
    pub fn session(&self, id: i64) -> Result<Option<SessionSummary>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, mode, context, prompt, attempt, created_at, feedback
             FROM study_sessions WHERE id = ?1",
        )?;
        let mut rows = stmt.query_map([id], read_session)?;
        Ok(rows.next().transpose()?)
    }

    pub fn add_card_draft(
        &self,
        course_code: &str,
        front: &str,
        back: &str,
    ) -> Result<i64, DbError> {
        check_slug("course_code", course_code)
            .map_err(|_| DbError::InvalidCourseCode(course_code.into()))?;
        let (front, back) = (front.trim(), back.trim());
        if front.is_empty() {
            return Err(DbError::EmptyField("front"));
        }
        if back.is_empty() {
            return Err(DbError::EmptyField("back"));
        }
        let inserted = self.conn.execute(
            "INSERT INTO card_drafts (course_code, front, back) VALUES (?1, ?2, ?3)
             ON CONFLICT (course_code, front) DO NOTHING",
            params![course_code, front, back],
        )?;
        if inserted == 0 {
            return Err(DbError::DuplicateCard);
        }
        Ok(self.conn.last_insert_rowid())
    }

    /// Oldest first.
    pub fn pending_cards(&self) -> Result<Vec<CardDraft>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, course_code, front, back FROM card_drafts
             WHERE status = 'pending' ORDER BY id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(CardDraft {
                id: row.get(0)?,
                course_code: row.get(1)?,
                front: row.get(2)?,
                back: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn discard_card(&self, id: i64) -> Result<(), DbError> {
        let deleted = self.conn.execute(
            "DELETE FROM card_drafts WHERE id = ?1 AND status = 'pending'",
            params![id],
        )?;
        if deleted == 0 {
            return Err(DbError::NoPendingCard(id));
        }
        Ok(())
    }

    /// Call once Anki has confirmed it added the card. Never before.
    pub fn mark_card_pushed(&self, id: i64) -> Result<(), DbError> {
        let updated = self.conn.execute(
            "UPDATE card_drafts SET status = 'pushed' WHERE id = ?1 AND status = 'pending'",
            params![id],
        )?;
        if updated == 0 {
            return Err(DbError::NoPendingCard(id));
        }
        Ok(())
    }

    /// Save a note and its citations together. Returns `false`, changing
    /// nothing, if the same text was saved before.
    pub fn insert_content(
        &self,
        content_hash: &str,
        content: &str,
        source_path: &str,
        citations: &[Citation],
    ) -> Result<bool, DbError> {
        // One transaction, so a failure can't leave a note without its
        // citations (which would then be skipped as a duplicate forever).
        let tx = self.conn.unchecked_transaction()?;
        let inserted = tx.execute(
            "INSERT INTO content (content_hash, content, source_path) VALUES (?1, ?2, ?3)
             ON CONFLICT (content_hash) DO NOTHING",
            params![content_hash, content, source_path],
        )?;
        if inserted == 0 {
            return Ok(false);
        }
        let content_id = tx.last_insert_rowid();
        for citation in citations {
            tx.execute(
                "INSERT INTO citations (content_id, text, source, citation_type)
                 VALUES (?1, ?2, ?3, ?4)",
                params![content_id, citation.text, source_path, citation.kind],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }
}

/// Turns a `study_sessions` row into a struct. The column order must match the
/// queries above.
fn read_session(row: &rusqlite::Row) -> rusqlite::Result<SessionSummary> {
    Ok(SessionSummary {
        id: row.get(0)?,
        mode: row.get(1)?,
        context: row.get(2)?,
        prompt: row.get(3)?,
        attempt: row.get(4)?,
        created_at: row.get(5)?,
        feedback: row.get(6)?,
    })
}

/// An earlier `card sync` could create `card_drafts` with a different layout
/// before the database was set up. Rename it, keeping whatever is in it.
fn set_aside_old_card_table(conn: &Connection) -> Result<(), DbError> {
    let old: i64 = conn.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('card_drafts') WHERE name = 'deck_name'",
        [],
        |row| row.get(0),
    )?;
    if old > 0 {
        conn.execute_batch("ALTER TABLE card_drafts RENAME TO card_drafts_old")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::{StudyMode, StudyRequest, WorkContext, enforce_study_gate};

    fn db() -> Database {
        Database::open_in_memory().unwrap()
    }

    fn temp_db(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("cf-{name}-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    #[test]
    fn records_a_gated_session() {
        let db = db();
        let gated = enforce_study_gate(StudyRequest {
            mode: StudyMode::Quiz,
            context: WorkContext::Practice,
            prompt: "TCP".into(),
            attempt: "it opens connections using three".into(),
        })
        .unwrap();
        let id = db.record_session(&gated).unwrap();
        let sessions = db.sessions().unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, id);
        assert_eq!(sessions[0].mode, "quiz");
        assert_eq!(sessions[0].context, "practice");
    }

    #[test]
    fn stages_lists_and_discards_cards() {
        let db = db();
        let id = db
            .add_card_draft("EX-NET101", "  Port for SSH? ", "22")
            .unwrap();
        assert_eq!(db.pending_cards().unwrap()[0].front, "Port for SSH?");
        db.discard_card(id).unwrap();
        assert!(db.pending_cards().unwrap().is_empty());
        assert!(matches!(
            db.discard_card(id),
            Err(DbError::NoPendingCard(_))
        ));
    }

    #[test]
    fn rejects_duplicate_empty_and_unsafe_cards() {
        let db = db();
        db.add_card_draft("EX-NET101", "q", "a").unwrap();
        assert!(matches!(
            db.add_card_draft("ex-net101", " q ", "other"),
            Err(DbError::DuplicateCard)
        ));
        assert!(matches!(
            db.add_card_draft("EX-NET101", " ", "a"),
            Err(DbError::EmptyField("front"))
        ));
        assert!(matches!(
            db.add_card_draft("EX-NET101", "q2", ""),
            Err(DbError::EmptyField("back"))
        ));
        assert!(matches!(
            db.add_card_draft("../x", "q", "a"),
            Err(DbError::InvalidCourseCode(_))
        ));
        assert_eq!(db.pending_cards().unwrap().len(), 1);
    }

    #[test]
    fn data_survives_reopening() {
        let path = temp_db("reopen");
        Database::open(&path)
            .unwrap()
            .add_card_draft("C1", "q", "a")
            .unwrap();
        assert_eq!(
            Database::open(&path)
                .unwrap()
                .pending_cards()
                .unwrap()
                .len(),
            1
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn refuses_a_newer_database() {
        let path = temp_db("newer");
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", DB_VERSION + 1)
            .unwrap();
        assert!(matches!(
            Database::open(&path),
            Err(DbError::NewerSchema(6))
        ));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn new_and_broken_databases_get_every_table() {
        // A brand new database.
        assert!(db().insert_content("h", "text", "a.md", &[]).unwrap());

        // One left half-built by the old migration bug.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broken.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(MIGRATION_1).unwrap();
        conn.pragma_update(None, "user_version", 2).unwrap();
        drop(conn);

        let repaired = Database::open(&path).unwrap();
        assert!(repaired.insert_content("h", "text", "a.md", &[]).unwrap());
        assert!(!repaired.insert_content("h", "text", "a.md", &[]).unwrap());
    }

    #[test]
    fn old_card_table_is_set_aside_not_destroyed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE card_drafts (id INTEGER, deck_name TEXT);
                 INSERT INTO card_drafts VALUES (1, 'keep me');",
            )
            .unwrap();

        let db = Database::open(&path).unwrap();
        db.add_card_draft("C1", "q", "a").unwrap();
        let kept: String = db
            .conn
            .query_row("SELECT deck_name FROM card_drafts_old", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, "keep me");
    }

    #[test]
    fn old_quiz_history_is_renamed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v3.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(MIGRATION_1).unwrap();
        conn.execute_batch(MIGRATION_2).unwrap();
        conn.execute_batch(
            "INSERT INTO study_sessions (mode, context, prompt, attempt)
             VALUES ('socratic_quiz', 'practice', 'TCP', 'kept')",
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 3).unwrap();
        drop(conn);

        let session = Database::open(&path).unwrap().session(1).unwrap().unwrap();
        assert_eq!(
            (session.mode.as_str(), session.attempt.as_str()),
            ("quiz", "kept")
        );
    }
}
