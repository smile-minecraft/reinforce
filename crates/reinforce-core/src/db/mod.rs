use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Deserialize;

use crate::primitives::{Error, Result};
use crate::timestamp::Timestamp;

pub mod access;
pub mod auth;
pub mod catalog;
pub mod content;
pub mod plugins;
pub mod quiz;
pub mod schema;
pub mod search;
pub mod study;
pub mod subject_groups;
pub mod sync;

pub struct Database {
    connection: Connection,
}

impl Database {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let connection = Connection::open(path)?;
        Self::from_connection(connection)
    }

    pub fn open_in_memory() -> Result<Self> {
        let connection = Connection::open_in_memory()?;
        Self::from_connection(connection)
    }

    fn from_connection(connection: Connection) -> Result<Self> {
        connection.pragma_update(None, "foreign_keys", true)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        let mut database = Self { connection };
        database.migrate()?;
        Ok(database)
    }

    pub fn migrate(&mut self) -> Result<()> {
        let version: i64 = self
            .connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version > i64::from(schema::SCHEMA_VERSION) {
            return Err(Error::UnsupportedSchemaVersion(
                u32::try_from(version).unwrap_or(u32::MAX),
                schema::SCHEMA_VERSION,
            ));
        }
        if version == i64::from(schema::SCHEMA_VERSION) {
            return Ok(());
        }

        let transaction = self.connection.transaction()?;
        if version > 0 && version < 5 {
            upgrade_pre_v5_tables(&transaction)?;
        }
        transaction.execute_batch(schema::SCHEMA)?;
        if version > 0 && version < 5 {
            migrate_legacy_agent_tokens(&transaction)?;
        }
        transaction.pragma_update(None, "user_version", i64::from(schema::SCHEMA_VERSION))?;
        transaction.commit()?;
        Ok(())
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    pub fn connection_mut(&mut self) -> &mut Connection {
        &mut self.connection
    }

    pub fn transaction(&mut self) -> Result<Transaction<'_>> {
        Ok(self.connection.transaction()?)
    }

    pub fn schema_version(&self) -> Result<u32> {
        let version: i64 = self
            .connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        Ok(u32::try_from(version).unwrap_or(u32::MAX))
    }
}

fn table_has_column(connection: &Connection, table: &str, column: &str) -> Result<bool> {
    let mut statement = connection.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn upgrade_pre_v5_tables(transaction: &Transaction<'_>) -> Result<()> {
    if !table_has_column(transaction, "proposals", "submitted_by_user_id")? {
        transaction.execute(
            "ALTER TABLE proposals ADD COLUMN submitted_by_user_id TEXT REFERENCES users(id)",
            [],
        )?;
    }

    if !table_has_column(transaction, "credentials", "disabled_at")? {
        transaction.execute_batch(
            "CREATE TABLE credentials_v5 (
                 user_id TEXT PRIMARY KEY REFERENCES users(id),
                 username TEXT NOT NULL UNIQUE,
                 password_hash TEXT NOT NULL,
                 role TEXT NOT NULL CHECK (role IN ('owner','reviewer','contributor','member','none')),
                 created_at TEXT NOT NULL,
                 disabled_at TEXT
             );
             INSERT INTO credentials_v5 (user_id, username, password_hash, role, created_at, disabled_at)
             SELECT user_id, username, password_hash, role, created_at, NULL FROM credentials;
             DROP TABLE credentials;
             ALTER TABLE credentials_v5 RENAME TO credentials;",
        )?;
    }

    if !table_has_column(transaction, "invites", "id")? {
        transaction.execute_batch(
            "CREATE TABLE invites_v5 (
                 code_hash TEXT PRIMARY KEY,
                 id TEXT NOT NULL UNIQUE,
                 role TEXT NOT NULL DEFAULT 'member' CHECK (role IN ('reviewer','contributor','member','none')),
                 grants_json TEXT NOT NULL DEFAULT '[]',
                 note TEXT,
                 created_by TEXT NOT NULL REFERENCES users(id),
                 created_at TEXT NOT NULL,
                 expires_at TEXT NOT NULL
             );
             INSERT INTO invites_v5 (code_hash, id, role, grants_json, note, created_by, created_at, expires_at)
             SELECT code_hash, 'legacy-' || substr(code_hash, 1, 24), 'member', '[]', NULL, created_by, created_at, expires_at
             FROM invites;
             DROP TABLE invites;
             ALTER TABLE invites_v5 RENAME TO invites;",
        )?;
    }

    Ok(())
}

#[derive(Deserialize)]
struct LegacyNamedAgentToken {
    id: String,
    name: String,
    hash: String,
    created_at: Timestamp,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum LegacyAgentTokenEntry {
    Named(LegacyNamedAgentToken),
    LegacyHash(String),
}

fn migrate_legacy_agent_tokens(transaction: &Transaction<'_>) -> Result<()> {
    const SETTING_KEY: &str = "agent_token_hashes";
    let Some(raw): Option<String> = transaction
        .query_row(
            "SELECT value FROM app_settings WHERE key = ?1",
            params![SETTING_KEY],
            |row| row.get(0),
        )
        .optional()?
    else {
        return Ok(());
    };

    let owner_id: Option<String> = transaction
        .query_row(
            "SELECT user_id FROM credentials WHERE role = 'owner' ORDER BY created_at LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?
        .or(transaction
            .query_row(
                "SELECT id FROM users ORDER BY created_at LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?);

    let Some(owner_id) = owner_id else {
        return Ok(());
    };

    let entries: Vec<LegacyAgentTokenEntry> = match serde_json::from_str(&raw) {
        Ok(entries) => entries,
        Err(_) => return Ok(()),
    };
    let fallback_epoch = "1970-01-01T00:00:00.000000Z";
    for entry in entries {
        let (id, name, hash, created_at) = match entry {
            LegacyAgentTokenEntry::Named(record) => (
                record.id,
                record.name,
                record.hash,
                record.created_at.as_str().to_owned(),
            ),
            LegacyAgentTokenEntry::LegacyHash(hash) => {
                let prefix = &hash[..hash.len().min(12)];
                (
                    format!("legacy-{prefix}"),
                    "mcp-http".to_owned(),
                    hash,
                    fallback_epoch.to_owned(),
                )
            }
        };
        transaction.execute(
            "INSERT OR IGNORE INTO agent_tokens (
                 id, user_id, name, token_hash, scope, subject_group_id, created_at, last_used_at
             ) VALUES (?1, ?2, ?3, ?4, 'propose', NULL, ?5, NULL)",
            params![id, owner_id, name, hash, created_at],
        )?;
    }

    transaction.execute(
        "DELETE FROM app_settings WHERE key = ?1",
        params![SETTING_KEY],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_is_idempotent() {
        let mut database = Database::open_in_memory().unwrap();
        assert_eq!(database.schema_version().unwrap(), schema::SCHEMA_VERSION);
        database.migrate().unwrap();
        let names: Vec<String> = database
            .connection()
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|name| name.unwrap())
            .collect();
        for table in [
            "resources",
            "anchors",
            "knowledge_cards",
            "notes",
            "exam_sets",
            "question_groups",
            "subject_groups",
            "subject_group_subjects",
            "question_cards",
            "edges",
            "proposals",
            "users",
            "app_settings",
            "credentials",
            "sessions",
            "invites",
            "user_scope_grants",
            "agent_tokens",
            "attempt_logs",
            "card_scheduling",
            "user_card_meta",
            "sync_state",
            "sync_attempt_uploads",
            "sync_meta_uploads",
            "plugin_jobs",
        ] {
            assert!(names.contains(&table.to_owned()), "missing table {table}");
        }
    }

    #[test]
    fn version_two_database_upgrades_to_current() {
        let mut database = Database::open_in_memory().unwrap();
        // A v2 store predates the plugin queue: same schema minus that table,
        // with the marker rolled back the way an older binary left it.
        database
            .connection()
            .execute_batch("DROP TABLE plugin_jobs; PRAGMA user_version = 2;")
            .unwrap();
        assert_eq!(database.schema_version().unwrap(), 2);

        database.migrate().unwrap();
        assert_eq!(database.schema_version().unwrap(), schema::SCHEMA_VERSION);

        let tables: Vec<String> = database
            .connection()
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|name| name.unwrap())
            .collect();
        assert!(tables.contains(&"plugin_jobs".to_owned()));
        let indexes: Vec<String> = database
            .connection()
            .prepare("SELECT name FROM sqlite_master WHERE type = 'index' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|name| name.unwrap())
            .collect();
        assert!(indexes.contains(&"plugin_jobs_queue".to_owned()));
        assert!(indexes.contains(&"plugin_jobs_plugin".to_owned()));

        // The upgraded store can immediately hold queue rows.
        let job = crate::plugin::PluginJob::queued(
            "fake",
            "ingest_pdf",
            serde_json::json!({"resource_id": "r1"}),
            1,
        );
        plugins::insert_job(database.connection(), &job).expect("insert after upgrade");
        assert!(
            plugins::get_job(database.connection(), &job.id)
                .expect("read")
                .is_some()
        );
    }

    #[test]
    fn version_three_database_upgrades_to_four() {
        let mut database = Database::open_in_memory().unwrap();
        // A v3 store predates nested subject groups: same schema minus those
        // tables, with the marker rolled back the way an older binary left it.
        database
            .connection()
            .execute_batch(
                "DROP TABLE agent_tokens;
                 DROP TABLE user_scope_grants;
                 DROP TABLE subject_group_subjects;
                 DROP TABLE subject_groups;
                 PRAGMA user_version = 3;",
            )
            .unwrap();
        assert_eq!(database.schema_version().unwrap(), 3);

        database.migrate().unwrap();
        assert_eq!(database.schema_version().unwrap(), schema::SCHEMA_VERSION);

        let indexes: Vec<String> = database
            .connection()
            .prepare("SELECT name FROM sqlite_master WHERE type = 'index' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|name| name.unwrap())
            .collect();
        assert!(indexes.contains(&"subject_groups_parent".to_owned()));
        assert!(indexes.contains(&"subject_group_subjects_subject".to_owned()));

        let now: crate::Timestamp = "2026-01-01T00:00:00.000000Z".parse().unwrap();
        let group = subject_groups::create_subject_group(
            database.connection(),
            None,
            "自然科",
            &["physics".to_owned()],
            0,
            now,
        )
        .expect("create after upgrade");
        assert_eq!(group.subjects, vec!["physics".to_owned()]);
        assert!(
            subject_groups::get_subject_group(database.connection(), &group.id)
                .expect("read")
                .is_some()
        );
    }

    #[test]
    fn version_four_database_upgrades_to_five_and_migrates_legacy_tokens() {
        let mut database = Database::open_in_memory().unwrap();
        let now: crate::Timestamp = "2026-01-01T00:00:00.000000Z".parse().unwrap();
        let owner = auth::create_user(database.connection(), "owner", now).unwrap();

        // Simulate a v4 database layout with old credentials, invites, and
        // legacy agent_token_hashes in app_settings.
        database
            .connection()
            .execute_batch(
                "DROP TABLE agent_tokens;
                 DROP TABLE user_scope_grants;
                 DROP TABLE invites;
                 DROP TABLE credentials;
                 CREATE TABLE credentials (
                     user_id TEXT PRIMARY KEY REFERENCES users(id),
                     username TEXT NOT NULL UNIQUE,
                     password_hash TEXT NOT NULL,
                     role TEXT NOT NULL CHECK (role IN ('owner','member')),
                     created_at TEXT NOT NULL
                 );
                 CREATE TABLE invites (
                     code_hash TEXT PRIMARY KEY,
                     created_by TEXT NOT NULL REFERENCES users(id),
                     created_at TEXT NOT NULL,
                     expires_at TEXT NOT NULL
                 );
                 PRAGMA user_version = 4;",
            )
            .unwrap();

        database
            .connection()
            .execute(
                "INSERT INTO credentials (user_id, username, password_hash, role, created_at)
                 VALUES (?1, 'owner', 'pw-hash', 'owner', ?2)",
                params![owner, now],
            )
            .unwrap();
        database
            .connection()
            .execute(
                "INSERT INTO invites (code_hash, created_by, created_at, expires_at)
                 VALUES ('legacy-invite-hash', ?1, ?2, ?3)",
                params![owner, now, now.plus_days(7.0)],
            )
            .unwrap();
        auth::set_setting(
            database.connection(),
            "agent_token_hashes",
            r#"[{"id":"tok-named","name":"claude","hash":"hash-named","created_at":"2026-01-01T00:00:00.000000Z"},"hash-legacy-only"]"#,
        )
        .unwrap();

        database.migrate().unwrap();
        assert_eq!(database.schema_version().unwrap(), 5);

        // New roles can now be inserted into credentials.
        let reviewer = auth::create_user(database.connection(), "rev", now).unwrap();
        auth::insert_credential(
            database.connection(),
            &reviewer,
            "rev",
            "pw",
            auth::Role::Reviewer,
            now,
        )
        .unwrap();

        // Existing invite was preserved with a generated id and member default role.
        let invites = auth::list_invites(database.connection(), now).unwrap();
        assert_eq!(invites.len(), 1);
        assert_eq!(invites[0].role, auth::Role::Member);

        // Legacy agent_token_hashes were migrated into agent_tokens and cleared.
        assert!(
            auth::get_setting(database.connection(), "agent_token_hashes")
                .unwrap()
                .is_none()
        );
        let tokens = auth::list_agent_tokens_for_user(database.connection(), &owner).unwrap();
        assert_eq!(tokens.len(), 2);
        assert!(
            tokens
                .iter()
                .any(|token| token.id == "tok-named" && token.name == "claude")
        );
        assert!(tokens.iter().any(|token| token.name == "mcp-http"));
    }
}
