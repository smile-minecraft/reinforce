use std::path::Path;

use rusqlite::{Connection, Transaction};

use crate::primitives::{Error, Result};

pub mod access;
pub mod auth;
pub mod catalog;
pub mod content;
pub mod oauth;
pub mod quiz;
pub mod schema;
pub mod search;
pub mod settings;
pub mod study;
pub mod subject_groups;
pub mod sync;
pub mod uploads;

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
        if table_has_column(&transaction, "agent_tokens", "scope")? {
            upgrade_agent_tokens_to_v6(&transaction)?;
        }
        upgrade_proposals_to_v6(&transaction)?;
        if version > 0 && version < 6 {
            auth::migrate_legacy_agent_tokens_setting(&transaction)?;
        }
        if version < 7 {
            retire_plugin_queue(&transaction)?;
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

/// Adds nullable review provenance columns to databases created before v6.
/// Token ids intentionally have no foreign key: revoking a token must keep the
/// historical proposal readable.
fn upgrade_proposals_to_v6(transaction: &Transaction<'_>) -> Result<()> {
    for (column, definition) in [
        ("submitted_by_token_id", "TEXT"),
        ("reviewed_by_user_id", "TEXT REFERENCES users(id)"),
        ("reviewed_by_token_id", "TEXT"),
        ("reviewed_by_name", "TEXT"),
        ("reviewed_at", "TEXT"),
    ] {
        if !table_has_column(transaction, "proposals", column)? {
            transaction.execute(
                &format!("ALTER TABLE proposals ADD COLUMN {column} {definition}"),
                [],
            )?;
        }
    }
    Ok(())
}

/// Rebuilds the v5 token table so every old scope maps to an explicit set.
/// Legacy `read_only` tokens keep study access; `propose` tokens keep the
/// previous upload ability. Neither gains publish or review.
fn upgrade_agent_tokens_to_v6(transaction: &Transaction<'_>) -> Result<()> {
    transaction.execute_batch(
        "CREATE TABLE agent_tokens_v6 (
             id TEXT PRIMARY KEY,
             user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
             name TEXT NOT NULL,
             token_hash TEXT NOT NULL UNIQUE,
             permissions_json TEXT NOT NULL,
             subject_group_id TEXT REFERENCES subject_groups(id) ON DELETE CASCADE,
             created_at TEXT NOT NULL,
             last_used_at TEXT
         );
         CREATE INDEX agent_tokens_v6_user ON agent_tokens_v6 (user_id);
         INSERT INTO agent_tokens_v6 (
             id, user_id, name, token_hash, permissions_json,
             subject_group_id, created_at, last_used_at
         )
         SELECT id, user_id, name, token_hash,
                CASE scope
                    WHEN 'read_only' THEN '[\"read\",\"study\"]'
                    ELSE '[\"read\",\"propose\",\"upload\",\"study\"]'
                END,
                subject_group_id, created_at, last_used_at
         FROM agent_tokens;
         DROP TABLE agent_tokens;
         ALTER TABLE agent_tokens_v6 RENAME TO agent_tokens;",
    )?;
    Ok(())
}

/// Retires the out-of-process plugin work queue (schema v7).
///
/// The queue and its indexes are gone in v7. `IF EXISTS` keeps the step safe for
/// stores that never had the table (fresh installs and v2 stores that predate
/// it), and the caller already wraps every step in one transaction, so a
/// failure leaves the database at its previous version for a later retry.
fn retire_plugin_queue(transaction: &Transaction<'_>) -> Result<()> {
    transaction.execute_batch(
        "DROP INDEX IF EXISTS plugin_jobs_queue;
         DROP INDEX IF EXISTS plugin_jobs_plugin;
         DROP TABLE IF EXISTS plugin_jobs;",
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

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
            "oauth_clients",
            "oauth_auth_codes",
            "oauth_grants",
            "oauth_tokens",
            "attempt_logs",
            "card_scheduling",
            "user_card_meta",
            "sync_state",
            "sync_attempt_uploads",
            "sync_meta_uploads",
        ] {
            assert!(names.contains(&table.to_owned()), "missing table {table}");
        }
        // v7 dropped the retired plugin queue for new stores as well.
        assert!(!names.contains(&"plugin_jobs".to_owned()));
    }

    #[test]
    fn version_two_database_upgrades_to_current() {
        let mut database = Database::open_in_memory().unwrap();
        // A v2 store predates nested subject groups, tokens and the retired
        // plugin queue: the same schema minus those tables, with the marker
        // rolled back the way an older binary left it.
        database
            .connection()
            .execute_batch(
                "DROP TABLE IF EXISTS plugin_jobs;
                 DROP TABLE agent_tokens;
                 DROP TABLE user_scope_grants;
                 DROP TABLE subject_group_subjects;
                 DROP TABLE subject_groups;
                 PRAGMA user_version = 2;",
            )
            .unwrap();
        assert_eq!(database.schema_version().unwrap(), 2);

        database.migrate().unwrap();
        assert_eq!(database.schema_version().unwrap(), schema::SCHEMA_VERSION);

        let names: Vec<String> = database
            .connection()
            .prepare("SELECT name FROM sqlite_master ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|name| name.unwrap())
            .collect();
        for table in [
            "subject_groups",
            "subject_group_subjects",
            "user_scope_grants",
            "agent_tokens",
        ] {
            assert!(names.contains(&table.to_owned()), "missing table {table}");
        }
        // v7 retires the queue, so the upgraded store must not recreate it.
        assert!(!names.contains(&"plugin_jobs".to_owned()));
        assert!(!names.contains(&"plugin_jobs_queue".to_owned()));
        assert!(!names.contains(&"plugin_jobs_plugin".to_owned()));

        // The upgraded store accepts new content immediately.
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
        assert!(
            subject_groups::get_subject_group(database.connection(), &group.id)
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
        assert_eq!(database.schema_version().unwrap(), schema::SCHEMA_VERSION);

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

    #[test]
    fn version_five_tokens_and_proposals_upgrade_to_v6() {
        let mut database = Database::open_in_memory().unwrap();
        let now: crate::Timestamp = "2026-01-01T00:00:00.000000Z".parse().unwrap();
        let owner = auth::create_user(database.connection(), "owner", now).unwrap();

        // Rebuild a genuine v5 layout: tokens still carry a `scope` column and
        // proposals have no review provenance columns yet.
        database
            .connection()
            .execute_batch(
                "DROP TABLE agent_tokens;
                 CREATE TABLE agent_tokens (
                     id TEXT PRIMARY KEY,
                     user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                     name TEXT NOT NULL,
                     token_hash TEXT NOT NULL UNIQUE,
                     scope TEXT NOT NULL CHECK (scope IN ('read_only','propose')),
                     subject_group_id TEXT REFERENCES subject_groups(id) ON DELETE CASCADE,
                     created_at TEXT NOT NULL,
                     last_used_at TEXT
                 );
                 CREATE INDEX agent_tokens_user ON agent_tokens (user_id);
                 DROP TABLE proposals;
                 CREATE TABLE proposals (
                     id TEXT PRIMARY KEY,
                     target_kind TEXT NOT NULL CHECK (target_kind IN (
                         'resource','knowledge_card','note','exam_set','question_group','question_card','edge'
                     )),
                     target_id TEXT NOT NULL,
                     payload_json TEXT NOT NULL,
                     submitted_by TEXT NOT NULL,
                     submitted_by_user_id TEXT REFERENCES users(id),
                     status TEXT NOT NULL CHECK (status IN ('pending','approved','rejected')),
                     review_note TEXT,
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL,
                     sync_cursor INTEGER NOT NULL DEFAULT 0
                 );
                 CREATE INDEX proposals_submitted_by_user_id ON proposals (submitted_by_user_id);
                 PRAGMA user_version = 5;",
            )
            .unwrap();
        for (id, hash, scope) in [
            ("read-token", "hash-read", "read_only"),
            ("propose-token", "hash-propose", "propose"),
        ] {
            database
                .connection()
                .execute(
                    "INSERT INTO agent_tokens
                     (id, user_id, name, token_hash, scope, subject_group_id, created_at, last_used_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, NULL)",
                    params![id, owner, id, hash, scope, now],
                )
                .unwrap();
        }
        let legacy_proposal = crate::ProposalId::generate();
        database
            .connection()
            .execute(
                "INSERT INTO proposals (
                     id, target_kind, target_id, payload_json, submitted_by,
                     submitted_by_user_id, status, review_note, created_at, updated_at, sync_cursor
                 ) VALUES (?1, 'note', ?2, '{}', 'agent:v5', ?3, 'pending', 'legacy note', ?4, ?4, 7)",
                params![
                    legacy_proposal.as_str(),
                    uuid::Uuid::now_v7().to_string(),
                    owner,
                    now
                ],
            )
            .unwrap();

        database.migrate().unwrap();
        assert_eq!(database.schema_version().unwrap(), schema::SCHEMA_VERSION);

        // Tokens keep their identity and gain an explicit permission set.
        let tokens = auth::list_all_agent_tokens(database.connection()).unwrap();
        let read = tokens
            .iter()
            .find(|token| token.id == "read-token")
            .unwrap();
        let propose = tokens
            .iter()
            .find(|token| token.id == "propose-token")
            .unwrap();
        use crate::auth::AgentPermission as P;
        assert_eq!(read.permissions, [P::Read, P::Study].into());
        assert_eq!(
            propose.permissions,
            [P::Read, P::Propose, P::Upload, P::Study].into()
        );
        assert!(!read.permissions.contains(&P::Publish));
        assert!(!propose.permissions.contains(&P::Publish));
        assert!(!read.permissions.contains(&P::Review));
        assert!(!propose.permissions.contains(&P::Review));
        assert!(
            auth::resolve_agent_token_by_hash(database.connection(), "hash-read")
                .unwrap()
                .is_some()
        );

        // The old proposal survives untouched and the new columns stay null.
        let proposal = content::get_proposal(database.connection(), &legacy_proposal)
            .unwrap()
            .expect("legacy proposal kept");
        assert_eq!(proposal.review_note.as_deref(), Some("legacy note"));
        assert_eq!(proposal.sync_cursor, 7);
        assert!(proposal.submitted_by_token_id.is_none());
        assert!(proposal.reviewed_by_user_id.is_none());
        assert!(proposal.reviewed_by_token_id.is_none());
        assert!(proposal.reviewed_by_name.is_none());
        assert!(proposal.reviewed_at.is_none());

        // The new upload-provenance table exists and accepts rows.
        assert!(table_has_column(&database.connection, "resource_uploads", "user_id").unwrap());
    }

    /// The exact v6 queue layout an older binary left behind.
    const V6_PLUGIN_QUEUE: &str = "
        CREATE TABLE plugin_jobs (
            id TEXT PRIMARY KEY,
            plugin TEXT NOT NULL,
            capability TEXT NOT NULL,
            input_json TEXT NOT NULL,
            status TEXT NOT NULL CHECK (status IN (
                'queued','running','succeeded','failed','cancelled'
            )),
            attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
            max_attempts INTEGER NOT NULL CHECK (max_attempts >= 1),
            cancel_requested INTEGER NOT NULL DEFAULT 0 CHECK (cancel_requested IN (0,1)),
            progress REAL NOT NULL DEFAULT 0.0 CHECK (progress >= 0.0 AND progress <= 1.0),
            progress_message TEXT,
            proposal_id TEXT REFERENCES proposals(id),
            error_json TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            started_at TEXT,
            finished_at TEXT
        );
        CREATE INDEX plugin_jobs_queue ON plugin_jobs (status, created_at, id);
        CREATE INDEX plugin_jobs_plugin ON plugin_jobs (plugin, status, created_at);
    ";

    const DEMO_BATCH: &str = include_str!("../../../../fixtures/demo/bundle.jsonl");

    /// Every row of every table, keyed by table name, in a comparable form.
    /// Rows come back sorted so the only thing a comparison can report is a
    /// real content change.
    fn snapshot_tables(connection: &Connection) -> std::collections::BTreeMap<String, Vec<String>> {
        let names: Vec<String> = connection
            .prepare(
                "SELECT name FROM sqlite_master
                 WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|name| name.unwrap())
            .collect();
        let mut snapshot = std::collections::BTreeMap::new();
        for name in names {
            let mut statement = connection
                .prepare(&format!("SELECT * FROM \"{name}\""))
                .unwrap();
            let columns = statement.column_count();
            let mut rows = statement
                .query_map([], |row| {
                    let mut values = Vec::with_capacity(columns);
                    for index in 0..columns {
                        let value = row.get::<_, rusqlite::types::Value>(index)?;
                        values.push(format!("{value:?}"));
                    }
                    Ok(values.join("|"))
                })
                .unwrap()
                .collect::<std::result::Result<Vec<_>, _>>()
                .unwrap();
            rows.sort();
            snapshot.insert(name, rows);
        }
        snapshot
    }

    /// Fills a database with user data across the store, then rewinds the
    /// marker and re-creates the v6 queue with rows in several states.
    fn seed_version_six_store(database: &mut Database, now: crate::Timestamp) -> crate::ProposalId {
        use crate::proposal::{
            ApprovalOptions, ApprovalOutcome, BatchOperation, SubmitOutcome, approve_batch,
            submit_batch,
        };
        use crate::validation::Actor;

        let operations = DEMO_BATCH
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str::<BatchOperation>(line).expect("demo operation"))
            .collect::<Vec<_>>();
        let proposal = match submit_batch(database.connection_mut(), Actor::Owner, operations)
            .expect("submit demo batch")
        {
            SubmitOutcome::Accepted { proposal } => *proposal,
            SubmitOutcome::Rejected { errors } => panic!("demo batch rejected: {errors:?}"),
        };
        match approve_batch(
            database.connection_mut(),
            &proposal.id,
            ApprovalOptions {
                reviewer: Actor::Owner,
                promote_verified: true,
            },
        )
        .expect("approve demo batch")
        {
            ApprovalOutcome::Applied { .. } => {}
            ApprovalOutcome::Rejected { errors, .. } => {
                panic!("demo batch not applied: {errors:?}")
            }
        }

        let owner = auth::create_user(database.connection(), "owner", now).expect("user");
        auth::insert_credential(
            database.connection(),
            &owner,
            "owner",
            "pw-hash",
            auth::Role::Owner,
            now,
        )
        .expect("credential");
        auth::insert_session(
            database.connection(),
            "session-hash",
            &owner,
            now,
            now.plus_days(7.0),
        )
        .expect("session");
        auth::insert_invite(
            database.connection(),
            "invite-hash",
            &owner,
            now,
            now.plus_days(7.0),
        )
        .expect("invite");
        auth::insert_agent_token(
            database.connection(),
            &auth::NewAgentToken {
                id: "token-v6",
                user_id: &owner,
                name: "claude",
                token_hash: "token-hash",
                permissions: auth::AgentPermission::default_set(),
                subject_group_id: None,
                created_at: now,
            },
        )
        .expect("token");
        auth::set_setting(database.connection(), "store_marker", "v6").expect("setting");
        database
            .connection()
            .execute(
                "INSERT INTO attempt_logs (
                     id, user_id, card_id, direction, session_mode, submitted_payload,
                     is_correct, duration_ms, confidence, error_tags_json, created_at,
                     sync_cursor, affects_scheduling
                 ) VALUES ('attempt-v6', ?1, 'card-v6', 'default', 'daily_due', '{}',
                     1, 1200, 'certain', '[]', ?2, 3, 1)",
                params![owner, now],
            )
            .expect("attempt log");
        database
            .connection()
            .execute(
                "INSERT INTO sync_state (user_id, remote_user_id, pull_cursor, updated_at)
                 VALUES (?1, 'remote-v6', 3, ?2)",
                params![owner, now],
            )
            .expect("sync state");
        database
            .connection()
            .execute(
                "INSERT INTO card_scheduling (
                     user_id, card_id, direction, stability, difficulty, reps, lapses,
                     state, last_review_at, due_at, desired_retention, updated_at
                 ) VALUES (?1, 'card-v6', 'default', 1.5, 4.0, 1, 0,
                     'review', ?2, ?2, 0.9, ?2)",
                params![owner, now],
            )
            .expect("scheduling");
        database
            .connection()
            .execute(
                "INSERT INTO user_card_meta (
                     user_id, card_id, starred, personal_tags_json, personal_note, updated_at
                 ) VALUES (?1, 'card-v6', 1, '[\"exam\"]', NULL, ?2)",
                params![owner, now],
            )
            .expect("card meta");

        // A genuine v6 store still has the retired queue with live rows, and
        // predates the OAuth tables the v9 migration adds.
        database
            .connection()
            .execute_batch(V6_PLUGIN_QUEUE)
            .expect("v6 queue");
        database
            .connection()
            .execute_batch(
                "DROP TABLE oauth_tokens;
                 DROP TABLE oauth_auth_codes;
                 DROP TABLE oauth_grants;
                 DROP TABLE oauth_clients;",
            )
            .expect("v6 store predates OAuth");
        for (id, status, attempts, proposal_id) in [
            ("job-queued", "queued", 0, None),
            ("job-running", "running", 1, None),
            ("job-succeeded", "succeeded", 1, Some(proposal.id.clone())),
            ("job-cancelled", "cancelled", 1, None),
        ] {
            database
                .connection()
                .execute(
                    "INSERT INTO plugin_jobs (
                         id, plugin, capability, input_json, status, attempts, max_attempts,
                         cancel_requested, progress, progress_message, proposal_id, error_json,
                         created_at, updated_at, started_at, finished_at
                     ) VALUES (?1, 'mineru', 'ingest_pdf', '{\"resource_id\":\"r1\"}', ?2, ?3, 2,
                         0, 0.0, NULL, ?4, NULL, ?5, ?5, ?5, NULL)",
                    params![id, status, attempts, proposal_id, now],
                )
                .expect("queue row");
        }
        database
            .connection()
            .execute_batch("PRAGMA user_version = 6;")
            .expect("v6 marker");
        proposal.id
    }

    #[test]
    fn version_six_database_drops_the_plugin_queue_and_keeps_every_row() {
        let mut database = Database::open_in_memory().unwrap();
        let now: crate::Timestamp = "2026-01-01T00:00:00.000000Z".parse().unwrap();
        seed_version_six_store(&mut database, now);
        assert_eq!(database.schema_version().unwrap(), 6);
        let before = snapshot_tables(database.connection());
        for table in [
            "users",
            "agent_tokens",
            "proposals",
            "resources",
            "knowledge_cards",
            "question_cards",
            "app_settings",
            "plugin_jobs",
        ] {
            assert!(
                !before.get(table).expect("table exists").is_empty(),
                "fixture must seed {table}"
            );
        }
        assert_eq!(before["plugin_jobs"].len(), 4);

        database.migrate().unwrap();
        assert_eq!(database.schema_version().unwrap(), 9);

        let after = snapshot_tables(database.connection());
        assert!(
            !after.contains_key("plugin_jobs"),
            "v7 must drop the retired queue table"
        );
        let removed: Vec<&String> = before
            .keys()
            .filter(|table| !after.contains_key(*table))
            .collect();
        assert_eq!(
            removed,
            vec!["plugin_jobs"],
            "the queue must be the only table removed"
        );
        for table in [
            "oauth_clients",
            "oauth_auth_codes",
            "oauth_grants",
            "oauth_tokens",
        ] {
            assert!(
                after.get(table).is_some_and(Vec::is_empty),
                "v9 must add {table} and start it empty"
            );
        }
        assert_eq!(
            after.len(),
            before.len() - 1 + 4,
            "only the queue is removed and only the OAuth tables are added"
        );
        for (table, rows) in &before {
            if table == "plugin_jobs" {
                continue;
            }
            assert_eq!(
                after.get(table).map(Vec::as_slice),
                Some(rows.as_slice()),
                "table {table} changed while dropping the queue"
            );
        }

        let names: Vec<String> = database
            .connection()
            .prepare("SELECT name FROM sqlite_master ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|name| name.unwrap())
            .collect();
        assert!(!names.contains(&"plugin_jobs_queue".to_owned()));
        assert!(!names.contains(&"plugin_jobs_plugin".to_owned()));

        let violations: Vec<String> = database
            .connection()
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        assert!(
            violations.is_empty(),
            "foreign key violations: {violations:?}"
        );
        let integrity: String = database
            .connection()
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(integrity, "ok");

        // Running the migration again is a no-op: same rows, same version.
        database.migrate().unwrap();
        assert_eq!(database.schema_version().unwrap(), 9);
        assert_eq!(snapshot_tables(database.connection()), after);
    }
}
