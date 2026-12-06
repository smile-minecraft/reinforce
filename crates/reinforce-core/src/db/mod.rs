use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Transaction};

use crate::primitives::{Error, Result};

pub mod access;
pub mod auth;
pub mod catalog;
pub mod comments;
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
        // Table rebuilds drop and rename parent tables while children
        // still reference them by name, which is only safe with
        // enforcement off. The transaction verifies every reference with
        // `foreign_key_check` before committing, and enforcement is
        // restored immediately afterwards either way.
        self.connection.pragma_update(None, "foreign_keys", false)?;
        let outcome = self.migrate_transaction();
        self.connection.pragma_update(None, "foreign_keys", true)?;
        outcome
    }

    fn migrate_transaction(&mut self) -> Result<()> {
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
        if version < 10 {
            upgrade_to_v10(&transaction)?;
        }
        transaction.pragma_update(None, "user_version", i64::from(schema::SCHEMA_VERSION))?;
        let violations: Vec<String> = {
            let mut statement = transaction.prepare("PRAGMA foreign_key_check")?;
            let rows = statement.query_map([], |row| {
                Ok(format!(
                    "{} rowid {:?} references missing {} row {:?}",
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                ))
            })?;
            rows.collect::<std::result::Result<Vec<_>, rusqlite::Error>>()?
        };
        if !violations.is_empty() {
            return Err(Error::InvalidValue(
                "foreign_key_check",
                format!(
                    "migration would break references: {}",
                    violations.join("; ")
                ),
            ));
        }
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

/// Canonical ordering for migrated token permission names; unknown legacy
/// names keep their relative alphabetical order after the known ones.
const TOKEN_PERMISSION_ORDER: [&str; 8] = [
    "read", "write", "upload", "publish", "comment", "study", "review", "admin",
];

/// Maps one stored permission JSON document to the v10 capability names:
/// `propose` and `publish` both become `write` + `publish`, every other
/// name carries over unchanged.
fn migrate_token_permissions(raw: &str) -> Result<String> {
    let names: Vec<String> = serde_json::from_str(raw).map_err(|error| {
        Error::InvalidValue(
            "permissions_json",
            format!("cannot migrate token permissions: {error}"),
        )
    })?;
    let mut mapped: Vec<String> = Vec::new();
    for name in &names {
        match name.as_str() {
            "propose" | "publish" => {
                for expanded in ["write", "publish"] {
                    if !mapped.iter().any(|existing| existing == expanded) {
                        mapped.push(expanded.to_owned());
                    }
                }
            }
            other => {
                if !mapped.iter().any(|existing| existing == other) {
                    mapped.push(other.to_owned());
                }
            }
        }
    }
    mapped.sort_by(|left, right| {
        let rank = |name: &str| {
            TOKEN_PERMISSION_ORDER
                .iter()
                .position(|known| known == &name)
                .unwrap_or(TOKEN_PERMISSION_ORDER.len())
        };
        rank(left).cmp(&rank(right)).then_with(|| left.cmp(right))
    });
    Ok(serde_json::to_string(&mapped)?)
}

fn rewrite_token_permissions(
    transaction: &Transaction<'_>,
    table: &str,
    key_column: &str,
) -> Result<()> {
    let mut statement = transaction.prepare(&format!(
        "SELECT {key_column}, permissions_json FROM {table}"
    ))?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, rusqlite::Error>>()?;
    drop(statement);
    for (key, raw) in rows {
        let migrated = migrate_token_permissions(&raw)?;
        if migrated != raw {
            transaction.execute(
                &format!("UPDATE {table} SET permissions_json = ?2 WHERE {key_column} = ?1"),
                rusqlite::params![key, migrated],
            )?;
        }
    }
    Ok(())
}

/// The v10 upgrade: ownership + visibility on every content table, the
/// three-role model, proposal kind/base payload, comments, and the new
/// token capability names. Runs once (guarded by `user_version < 10`), so
/// re-running `migrate` afterwards is a no-op by construction.
///
/// Existing content becomes public and is attributed to the first owner
/// account (falling back to the first account, then the first user row).
/// Role mapping: owner→admin, reviewer→contributor, contributor→user,
/// member→user, none→user (disabled accounts keep their disabled stamp).
/// Pending proposals become publish requests; every other proposal is a
/// direct-write version record. The subject-grant table is dropped.
fn upgrade_to_v10(transaction: &Transaction<'_>) -> Result<()> {
    // Parent tables are rebuilt by drop and rename while children
    // reference them by name; `migrate` runs this with foreign-key
    // enforcement off (the documented rebuild procedure) and verifies
    // every reference again before committing.

    let site_owner: Option<String> = transaction
        .query_row(
            "SELECT user_id FROM credentials WHERE role = 'owner' ORDER BY created_at LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let site_owner = match site_owner {
        Some(owner) => Some(owner),
        None => transaction
            .query_row(
                "SELECT user_id FROM credentials ORDER BY created_at LIMIT 1",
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
                .optional()?),
    };
    let content_tables = [
        "resources",
        "knowledge_cards",
        "notes",
        "exam_sets",
        "question_groups",
        "question_cards",
    ];
    if site_owner.is_none() {
        for table in content_tables {
            let count: i64 =
                transaction.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })?;
            if count > 0 {
                return Err(Error::InvalidValue(
                    "owner_user_id",
                    format!("cannot migrate {table}: content exists but no user account owns it"),
                ));
            }
        }
    }
    let site_owner_sql = site_owner.as_deref().unwrap_or("");

    // Roles first: credentials are rebuilt with the v10 CHECK constraint.
    transaction.execute_batch(
        "CREATE TABLE credentials_v10 (
             user_id TEXT PRIMARY KEY REFERENCES users(id),
             username TEXT NOT NULL UNIQUE,
             password_hash TEXT NOT NULL,
             role TEXT NOT NULL CHECK (role IN ('user','contributor','admin')),
             created_at TEXT NOT NULL,
             disabled_at TEXT
         );
         INSERT INTO credentials_v10 (user_id, username, password_hash, role, created_at, disabled_at)
         SELECT user_id, username, password_hash,
                CASE role
                    WHEN 'owner' THEN 'admin'
                    WHEN 'admin' THEN 'admin'
                    WHEN 'reviewer' THEN 'contributor'
                    WHEN 'user' THEN 'user'
                    ELSE 'user'
                END,
                created_at, disabled_at
         FROM credentials;
         DROP TABLE credentials;
         ALTER TABLE credentials_v10 RENAME TO credentials;
         CREATE TABLE invites_v10 (
             code_hash TEXT PRIMARY KEY,
             id TEXT NOT NULL UNIQUE,
             role TEXT NOT NULL DEFAULT 'user' CHECK (role IN ('user','contributor')),
             note TEXT,
             created_by TEXT NOT NULL REFERENCES users(id),
             created_at TEXT NOT NULL,
             expires_at TEXT NOT NULL
         );
         INSERT INTO invites_v10 (code_hash, id, role, note, created_by, created_at, expires_at)
         SELECT code_hash, id,
                CASE role WHEN 'reviewer' THEN 'contributor' ELSE 'user' END,
                note, created_by, created_at, expires_at
         FROM invites;
         DROP TABLE invites;
         ALTER TABLE invites_v10 RENAME TO invites;
         DROP TABLE IF EXISTS user_scope_grants;",
    )?;

    // Content tables gain (owner, visibility); all pre-v10 content was
    // shared-store content, so it migrates as public under the site owner.
    // knowledge_cards/question_cards preserve rowids so the external-content
    // FTS indexes stay attached to the same rows after the rename. The owner
    // id is interpolated as a quoted literal so each multi-statement rebuild
    // can run through one `execute_batch` (ids are our own UUID strings).
    let site_owner_literal = format!("'{}'", site_owner_sql.replace('\'', "''"));
    for (_table, rebuild) in [
        (
            "resources",
            "CREATE TABLE resources_v10 (
                 id TEXT PRIMARY KEY,
                 kind TEXT NOT NULL CHECK (kind IN ('pdf','image','audio','video','transcript','web')),
                 title TEXT NOT NULL,
                 sha256 TEXT NOT NULL UNIQUE,
                 byte_size INTEGER NOT NULL CHECK (byte_size >= 0),
                 page_count INTEGER CHECK (page_count IS NULL OR page_count >= 0),
                 width INTEGER CHECK (width IS NULL OR width > 0),
                 height INTEGER CHECK (height IS NULL OR height > 0),
                 license TEXT,
                 attribution_url TEXT,
                 attribution_notice TEXT,
                 sensitivity TEXT NOT NULL CHECK (sensitivity IN ('normal','restricted')),
                 export_policy TEXT NOT NULL CHECK (export_policy IN ('allow','redact','owner_only')),
                 created_at TEXT NOT NULL,
                 owner_user_id TEXT NOT NULL REFERENCES users(id),
                 visibility TEXT NOT NULL CHECK (visibility IN ('private','public'))
             );
             INSERT INTO resources_v10 (id, kind, title, sha256, byte_size, page_count, width, height,
                 license, attribution_url, attribution_notice, sensitivity, export_policy, created_at,
                 owner_user_id, visibility)
             SELECT id, kind, title, sha256, byte_size, page_count, width, height,
                 license, attribution_url, attribution_notice, sensitivity, export_policy, created_at,
                 ?1, 'public'
             FROM resources;
             DROP TABLE resources;
             ALTER TABLE resources_v10 RENAME TO resources;",
        ),
        (
            "knowledge_cards",
            "CREATE TABLE knowledge_cards_v10 (
                 id TEXT PRIMARY KEY,
                 subject TEXT NOT NULL,
                 topics_json TEXT NOT NULL DEFAULT '[]',
                 title TEXT NOT NULL,
                 blocks_json TEXT NOT NULL DEFAULT '[]',
                 search_text TEXT NOT NULL DEFAULT '',
                 anchor_ids_json TEXT NOT NULL DEFAULT '[]',
                 status TEXT NOT NULL CHECK (status IN ('draft','staging','published','archived')),
                 verification TEXT NOT NULL CHECK (verification IN ('unchecked','verified')),
                 unsure_count INTEGER NOT NULL DEFAULT 0 CHECK (unsure_count >= 0),
                 metadata_json TEXT NOT NULL DEFAULT '{}',
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL,
                 owner_user_id TEXT NOT NULL REFERENCES users(id),
                 visibility TEXT NOT NULL CHECK (visibility IN ('private','public'))
             );
             INSERT INTO knowledge_cards_v10 (rowid, id, subject, topics_json, title, blocks_json,
                 search_text, anchor_ids_json, status, verification, unsure_count, metadata_json,
                 created_at, updated_at, owner_user_id, visibility)
             SELECT rowid, id, subject, topics_json, title, blocks_json,
                 search_text, anchor_ids_json, status, verification, unsure_count, metadata_json,
                 created_at, updated_at, ?1, 'public'
             FROM knowledge_cards;
             DROP TABLE knowledge_cards;
             ALTER TABLE knowledge_cards_v10 RENAME TO knowledge_cards;
             CREATE TRIGGER knowledge_cards_fts_insert AFTER INSERT ON knowledge_cards BEGIN
                 INSERT INTO knowledge_cards_fts(rowid, title, subject, search_text)
                 VALUES (new.rowid, new.title, new.subject, new.search_text);
             END;
             CREATE TRIGGER knowledge_cards_fts_delete AFTER DELETE ON knowledge_cards BEGIN
                 INSERT INTO knowledge_cards_fts(knowledge_cards_fts, rowid, title, subject, search_text)
                 VALUES ('delete', old.rowid, old.title, old.subject, old.search_text);
             END;
             CREATE TRIGGER knowledge_cards_fts_update AFTER UPDATE ON knowledge_cards BEGIN
                 INSERT INTO knowledge_cards_fts(knowledge_cards_fts, rowid, title, subject, search_text)
                 VALUES ('delete', old.rowid, old.title, old.subject, old.search_text);
                 INSERT INTO knowledge_cards_fts(rowid, title, subject, search_text)
                 VALUES (new.rowid, new.title, new.subject, new.search_text);
             END;",
        ),
        (
            "notes",
            "CREATE TABLE notes_v10 (
                 id TEXT PRIMARY KEY,
                 subject TEXT NOT NULL,
                 title TEXT NOT NULL,
                 outline_json TEXT NOT NULL DEFAULT '[]',
                 view_settings_json TEXT NOT NULL DEFAULT '{}',
                 status TEXT NOT NULL CHECK (status IN ('draft','staging','published','archived')),
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL,
                 owner_user_id TEXT NOT NULL REFERENCES users(id),
                 visibility TEXT NOT NULL CHECK (visibility IN ('private','public'))
             );
             INSERT INTO notes_v10 (id, subject, title, outline_json, view_settings_json, status,
                 created_at, updated_at, owner_user_id, visibility)
             SELECT id, subject, title, outline_json, view_settings_json, status,
                 created_at, updated_at, ?1, 'public'
             FROM notes;
             DROP TABLE notes;
             ALTER TABLE notes_v10 RENAME TO notes;",
        ),
        (
            "exam_sets",
            "CREATE TABLE exam_sets_v10 (
                 id TEXT PRIMARY KEY,
                 subject TEXT NOT NULL,
                 title TEXT NOT NULL,
                 source_kind TEXT NOT NULL CHECK (source_kind IN ('past_exam','question_bank','original','custom')),
                 exam_year INTEGER,
                 source_resource_id TEXT REFERENCES resources(id),
                 expected_questions INTEGER CHECK (expected_questions IS NULL OR expected_questions >= 0),
                 metadata_json TEXT NOT NULL DEFAULT '{}',
                 is_complete INTEGER NOT NULL CHECK (is_complete IN (0,1)),
                 owner_user_id TEXT NOT NULL REFERENCES users(id),
                 visibility TEXT NOT NULL CHECK (visibility IN ('private','public'))
             );
             INSERT INTO exam_sets_v10 (id, subject, title, source_kind, exam_year, source_resource_id,
                 expected_questions, metadata_json, is_complete, owner_user_id, visibility)
             SELECT id, subject, title, source_kind, exam_year, source_resource_id,
                 expected_questions, metadata_json, is_complete, ?1, 'public'
             FROM exam_sets;
             DROP TABLE exam_sets;
             ALTER TABLE exam_sets_v10 RENAME TO exam_sets;",
        ),
        (
            "question_groups",
            "CREATE TABLE question_groups_v10 (
                 id TEXT PRIMARY KEY,
                 exam_set_id TEXT REFERENCES exam_sets(id),
                 title TEXT,
                 shared_stem_blocks_json TEXT NOT NULL DEFAULT '[]',
                 owner_user_id TEXT NOT NULL REFERENCES users(id),
                 visibility TEXT NOT NULL CHECK (visibility IN ('private','public'))
             );
             INSERT INTO question_groups_v10 (id, exam_set_id, title, shared_stem_blocks_json,
                 owner_user_id, visibility)
             SELECT id, exam_set_id, title, shared_stem_blocks_json, ?1, 'public'
             FROM question_groups;
             DROP TABLE question_groups;
             ALTER TABLE question_groups_v10 RENAME TO question_groups;",
        ),
        (
            "question_cards",
            "CREATE TABLE question_cards_v10 (
                 id TEXT PRIMARY KEY,
                 exam_set_id TEXT REFERENCES exam_sets(id),
                 question_group_id TEXT REFERENCES question_groups(id),
                 question_no INTEGER CHECK (question_no IS NULL OR question_no >= 0),
                 subject TEXT NOT NULL,
                 topics_json TEXT NOT NULL DEFAULT '[]',
                 stem_blocks_json TEXT NOT NULL DEFAULT '[]',
                 explanation_blocks_json TEXT NOT NULL DEFAULT '[]',
                 search_text TEXT NOT NULL DEFAULT '',
                 anchor_ids_json TEXT NOT NULL DEFAULT '[]',
                 question_type TEXT NOT NULL CHECK (question_type IN (
                     'single_choice','multiple_choice','short_answer','vocab','image_qa',
                     'image_occlusion','pin_identify','pin_locate'
                 )),
                 grading_mode TEXT NOT NULL CHECK (grading_mode IN ('exact','any_accepted','voided')),
                 options_json TEXT NOT NULL DEFAULT '[]',
                 answer_json TEXT NOT NULL DEFAULT '[]',
                 accepted_answers_json TEXT NOT NULL DEFAULT '[]',
                 answer_source_kind TEXT NOT NULL CHECK (answer_source_kind IN (
                     'official','peer_note','duplicate_question','inferred','original_authored','unanswered'
                 )),
                 answer_basis TEXT,
                 duplicate_question_id TEXT REFERENCES question_cards(id),
                 status TEXT NOT NULL CHECK (status IN ('draft','staging','published','archived')),
                 verification TEXT NOT NULL CHECK (verification IN ('unchecked','verified')),
                 unsure_count INTEGER NOT NULL DEFAULT 0 CHECK (unsure_count >= 0),
                 metadata_json TEXT NOT NULL DEFAULT '{}',
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL,
                 owner_user_id TEXT NOT NULL REFERENCES users(id),
                 visibility TEXT NOT NULL CHECK (visibility IN ('private','public'))
             );
             INSERT INTO question_cards_v10 (rowid, id, exam_set_id, question_group_id, question_no,
                 subject, topics_json, stem_blocks_json, explanation_blocks_json, search_text,
                 anchor_ids_json, question_type, grading_mode, options_json, answer_json,
                 accepted_answers_json, answer_source_kind, answer_basis, duplicate_question_id,
                 status, verification, unsure_count, metadata_json, created_at, updated_at,
                 owner_user_id, visibility)
             SELECT rowid, id, exam_set_id, question_group_id, question_no,
                 subject, topics_json, stem_blocks_json, explanation_blocks_json, search_text,
                 anchor_ids_json, question_type, grading_mode, options_json, answer_json,
                 accepted_answers_json, answer_source_kind, answer_basis, duplicate_question_id,
                 status, verification, unsure_count, metadata_json, created_at, updated_at,
                 ?1, 'public'
             FROM question_cards;
             DROP TABLE question_cards;
             ALTER TABLE question_cards_v10 RENAME TO question_cards;
             CREATE TRIGGER question_cards_fts_insert AFTER INSERT ON question_cards BEGIN
                 INSERT INTO question_cards_fts(rowid, subject, search_text)
                 VALUES (new.rowid, new.subject, new.search_text);
             END;
             CREATE TRIGGER question_cards_fts_delete AFTER DELETE ON question_cards BEGIN
                 INSERT INTO question_cards_fts(question_cards_fts, rowid, subject, search_text)
                 VALUES ('delete', old.rowid, old.subject, old.search_text);
             END;
             CREATE TRIGGER question_cards_fts_update AFTER UPDATE ON question_cards BEGIN
                 INSERT INTO question_cards_fts(question_cards_fts, rowid, subject, search_text)
                 VALUES ('delete', old.rowid, old.subject, old.search_text);
                 INSERT INTO question_cards_fts(rowid, subject, search_text)
                 VALUES (new.rowid, new.subject, new.search_text);
             END;",
        ),
    ] {
        transaction.execute_batch(&rebuild.replace("?1", &site_owner_literal))?;
    }

    if !table_has_column(transaction, "subject_groups", "owner_user_id")? {
        transaction.execute(
            "ALTER TABLE subject_groups ADD COLUMN owner_user_id TEXT REFERENCES users(id)",
            [],
        )?;
    }

    let kind_expr = if table_has_column(transaction, "proposals", "kind")? {
        "COALESCE(kind, CASE WHEN status = 'pending' THEN 'publish_request' ELSE 'direct' END)"
    } else {
        "CASE WHEN status = 'pending' THEN 'publish_request' ELSE 'direct' END"
    };
    transaction.execute_batch(&format!(
        "CREATE TABLE proposals_v10 (
             id TEXT PRIMARY KEY,
             target_kind TEXT NOT NULL CHECK (target_kind IN (
                 'resource','knowledge_card','note','exam_set','question_group','question_card','edge'
             )),
             target_id TEXT NOT NULL,
             payload_json TEXT NOT NULL,
             submitted_by TEXT NOT NULL,
             submitted_by_user_id TEXT REFERENCES users(id),
             submitted_by_token_id TEXT,
             status TEXT NOT NULL CHECK (status IN ('pending','approved','rejected','withdrawn')),
             kind TEXT CHECK (kind IN ('publish_request','direct')),
             base_payload_json TEXT,
             review_note TEXT,
             reviewed_by_user_id TEXT REFERENCES users(id),
             reviewed_by_token_id TEXT,
             reviewed_by_name TEXT,
             reviewed_at TEXT,
             created_at TEXT NOT NULL,
             updated_at TEXT NOT NULL,
             sync_cursor INTEGER NOT NULL DEFAULT 0
         );
         INSERT INTO proposals_v10 (id, target_kind, target_id, payload_json, submitted_by,
             submitted_by_user_id, submitted_by_token_id, status, kind, base_payload_json,
             review_note, reviewed_by_user_id, reviewed_by_token_id, reviewed_by_name,
             reviewed_at, created_at, updated_at, sync_cursor)
         SELECT id, target_kind, target_id, payload_json, submitted_by,
             submitted_by_user_id, submitted_by_token_id, status,
             {kind_expr},
             NULL,
             review_note, reviewed_by_user_id, reviewed_by_token_id, reviewed_by_name,
             reviewed_at, created_at, updated_at, sync_cursor
         FROM proposals;
         DROP TABLE proposals;
         ALTER TABLE proposals_v10 RENAME TO proposals;
         CREATE INDEX proposals_submitted_by_user_id ON proposals (submitted_by_user_id);
         CREATE TABLE agent_tokens_v10 (
             id TEXT PRIMARY KEY,
             user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
             name TEXT NOT NULL,
             token_hash TEXT NOT NULL UNIQUE,
             permissions_json TEXT NOT NULL,
             created_at TEXT NOT NULL,
             last_used_at TEXT
         );
         INSERT INTO agent_tokens_v10 (id, user_id, name, token_hash, permissions_json, created_at, last_used_at)
         SELECT id, user_id, name, token_hash, permissions_json, created_at, last_used_at
         FROM agent_tokens;
         DROP TABLE agent_tokens;
         ALTER TABLE agent_tokens_v10 RENAME TO agent_tokens;
         CREATE INDEX agent_tokens_user ON agent_tokens (user_id);
         CREATE TABLE oauth_grants_v10 (
             id TEXT PRIMARY KEY,
             client_id TEXT NOT NULL REFERENCES oauth_clients(client_id) ON DELETE CASCADE,
             user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
             permissions_json TEXT NOT NULL,
             resource TEXT,
             created_at TEXT NOT NULL,
             last_used_at TEXT,
             revoked_at TEXT
         );
         INSERT INTO oauth_grants_v10 (id, client_id, user_id, permissions_json, resource, created_at, last_used_at, revoked_at)
         SELECT id, client_id, user_id, permissions_json, resource, created_at, last_used_at, revoked_at
         FROM oauth_grants;
         DROP TABLE oauth_grants;
         ALTER TABLE oauth_grants_v10 RENAME TO oauth_grants;
         CREATE INDEX oauth_grants_user ON oauth_grants (user_id, created_at);
         CREATE INDEX oauth_grants_client ON oauth_grants (client_id);
         CREATE TABLE oauth_auth_codes_v10 (
             code_hash TEXT PRIMARY KEY,
             user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
             client_id TEXT NOT NULL REFERENCES oauth_clients(client_id) ON DELETE CASCADE,
             redirect_uri TEXT NOT NULL,
             permissions_json TEXT NOT NULL,
             resource TEXT,
             code_challenge TEXT NOT NULL,
             created_at TEXT NOT NULL,
             expires_at TEXT NOT NULL
         );
         INSERT INTO oauth_auth_codes_v10 (code_hash, user_id, client_id, redirect_uri, permissions_json,
             resource, code_challenge, created_at, expires_at)
         SELECT code_hash, user_id, client_id, redirect_uri, permissions_json,
             resource, code_challenge, created_at, expires_at
         FROM oauth_auth_codes;
         DROP TABLE oauth_auth_codes;
         ALTER TABLE oauth_auth_codes_v10 RENAME TO oauth_auth_codes;
         CREATE INDEX oauth_auth_codes_expiry ON oauth_auth_codes (expires_at);"
    ))?;

    rewrite_token_permissions(transaction, "agent_tokens", "id")?;
    rewrite_token_permissions(transaction, "oauth_grants", "id")?;
    rewrite_token_permissions(transaction, "oauth_auth_codes", "code_hash")?;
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
            "comments",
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
                 DROP TABLE IF EXISTS user_scope_grants;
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
            "agent_tokens",
            "comments",
        ] {
            assert!(names.contains(&table.to_owned()), "missing table {table}");
        }
        // v10 removes the subject-grant table for good.
        assert!(!names.contains(&"user_scope_grants".to_owned()));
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
            None,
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
                 DROP TABLE IF EXISTS user_scope_grants;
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
            None,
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
                 DROP TABLE IF EXISTS user_scope_grants;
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
        let contributor = auth::create_user(database.connection(), "rev", now).unwrap();
        auth::insert_credential(
            database.connection(),
            &contributor,
            "rev",
            "pw",
            auth::Role::Contributor,
            now,
        )
        .unwrap();

        // Existing invite was preserved with a generated id and user default role.
        let invites = auth::list_invites(database.connection(), now).unwrap();
        assert_eq!(invites.len(), 1);
        assert_eq!(invites[0].role, auth::Role::User);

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
        // v10 permission migration: propose becomes write + publish.
        assert_eq!(
            propose.permissions,
            [P::Read, P::Write, P::Upload, P::Publish, P::Study].into()
        );
        assert!(!read.permissions.contains(&P::Publish));
        assert!(propose.permissions.contains(&P::Write));
        assert!(propose.permissions.contains(&P::Publish));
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
        // The pending legacy proposal becomes a publish request in v10.
        assert_eq!(proposal.kind, crate::ProposalKind::PublishRequest);
        assert!(proposal.base_payload.is_none());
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

        let owner = auth::create_user(database.connection(), "owner", now).expect("user");
        auth::insert_credential(
            database.connection(),
            &owner,
            "owner",
            "pw-hash",
            auth::Role::Admin,
            now,
        )
        .expect("credential");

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
        let proposal_id = seed_version_six_store(&mut database, now);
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
        assert_eq!(database.schema_version().unwrap(), schema::SCHEMA_VERSION);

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
        // The demo proposal approved during seeding keeps its history: it
        // was submitted as a pending request and approved in place.
        let demo_proposal = content::get_proposal(database.connection(), &proposal_id)
            .unwrap()
            .expect("demo proposal kept");
        assert_eq!(demo_proposal.kind, crate::ProposalKind::PublishRequest);
        assert_eq!(
            demo_proposal.status,
            crate::primitives::ProposalStatus::Approved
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
        assert_eq!(database.schema_version().unwrap(), schema::SCHEMA_VERSION);
        assert_eq!(snapshot_tables(database.connection()), after);
    }

    /// A store in the genuine v9 layout — four-role credentials, subject
    /// grants, invite templates, scoped tokens, shared content without
    /// owners, and pending proposals — upgraded to v10 must land exactly
    /// on the contract mapping, and a second migration must change
    /// nothing.
    #[test]
    fn version_nine_database_upgrades_to_v10() {
        let mut database = Database::open_in_memory().unwrap();
        let connection = database.connection_mut();
        connection
            .pragma_update(None, "foreign_keys", false)
            .unwrap();

        // Roll the affected tables back to their v9 shapes (the fresh
        // store already carries users/sessions/study tables in a shape
        // the v10 migration must leave untouched).
        connection
            .execute_batch(
                "DROP TABLE credentials;
                 CREATE TABLE credentials (
                     user_id TEXT PRIMARY KEY REFERENCES users(id),
                     username TEXT NOT NULL UNIQUE,
                     password_hash TEXT NOT NULL,
                     role TEXT NOT NULL CHECK (role IN ('owner','reviewer','contributor','member','none')),
                     created_at TEXT NOT NULL,
                     disabled_at TEXT
                 );
                 DROP TABLE invites;
                 CREATE TABLE invites (
                     code_hash TEXT PRIMARY KEY,
                     id TEXT NOT NULL UNIQUE,
                     role TEXT NOT NULL DEFAULT 'member' CHECK (role IN ('reviewer','contributor','member','none')),
                     grants_json TEXT NOT NULL DEFAULT '[]',
                     note TEXT,
                     created_by TEXT NOT NULL REFERENCES users(id),
                     created_at TEXT NOT NULL,
                     expires_at TEXT NOT NULL
                 );
                 CREATE TABLE user_scope_grants (
                     id TEXT PRIMARY KEY,
                     user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                     scope_kind TEXT NOT NULL CHECK (scope_kind IN ('subject_group','subject')),
                     scope_id TEXT NOT NULL,
                     role TEXT NOT NULL CHECK (role IN ('member','contributor','reviewer')),
                     granted_by TEXT REFERENCES users(id),
                     created_at TEXT NOT NULL,
                     UNIQUE (user_id, scope_kind, scope_id)
                 );
                 DROP TABLE agent_tokens;
                 CREATE TABLE agent_tokens (
                     id TEXT PRIMARY KEY,
                     user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                     name TEXT NOT NULL,
                     token_hash TEXT NOT NULL UNIQUE,
                     permissions_json TEXT NOT NULL,
                     subject_group_id TEXT REFERENCES subject_groups(id) ON DELETE CASCADE,
                     created_at TEXT NOT NULL,
                     last_used_at TEXT
                 );
                 DROP TABLE oauth_grants;
                 CREATE TABLE oauth_grants (
                     id TEXT PRIMARY KEY,
                     client_id TEXT NOT NULL REFERENCES oauth_clients(client_id) ON DELETE CASCADE,
                     user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                     permissions_json TEXT NOT NULL,
                     subject_group_id TEXT REFERENCES subject_groups(id) ON DELETE SET NULL,
                     resource TEXT,
                     created_at TEXT NOT NULL,
                     last_used_at TEXT,
                     revoked_at TEXT
                 );
                 DROP TABLE oauth_auth_codes;
                 CREATE TABLE oauth_auth_codes (
                     code_hash TEXT PRIMARY KEY,
                     user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                     client_id TEXT NOT NULL REFERENCES oauth_clients(client_id) ON DELETE CASCADE,
                     redirect_uri TEXT NOT NULL,
                     permissions_json TEXT NOT NULL,
                     subject_group_id TEXT REFERENCES subject_groups(id) ON DELETE SET NULL,
                     resource TEXT,
                     code_challenge TEXT NOT NULL,
                     created_at TEXT NOT NULL,
                     expires_at TEXT NOT NULL
                 );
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
                     submitted_by_token_id TEXT,
                     status TEXT NOT NULL CHECK (status IN ('pending','approved','rejected')),
                     review_note TEXT,
                     reviewed_by_user_id TEXT REFERENCES users(id),
                     reviewed_by_token_id TEXT,
                     reviewed_by_name TEXT,
                     reviewed_at TEXT,
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL,
                     sync_cursor INTEGER NOT NULL DEFAULT 0
                 );
                 DROP TABLE comments;
                 DROP TABLE resources;
                 CREATE TABLE resources (
                     id TEXT PRIMARY KEY,
                     kind TEXT NOT NULL CHECK (kind IN ('pdf','image','audio','video','transcript','web')),
                     title TEXT NOT NULL,
                     sha256 TEXT NOT NULL UNIQUE,
                     byte_size INTEGER NOT NULL CHECK (byte_size >= 0),
                     page_count INTEGER CHECK (page_count IS NULL OR page_count >= 0),
                     width INTEGER CHECK (width IS NULL OR width > 0),
                     height INTEGER CHECK (height IS NULL OR height > 0),
                     license TEXT,
                     attribution_url TEXT,
                     attribution_notice TEXT,
                     sensitivity TEXT NOT NULL CHECK (sensitivity IN ('normal','restricted')),
                     export_policy TEXT NOT NULL CHECK (export_policy IN ('allow','redact','owner_only')),
                     created_at TEXT NOT NULL
                 );
                 DROP TABLE knowledge_cards;
                 CREATE TABLE knowledge_cards (
                     id TEXT PRIMARY KEY,
                     subject TEXT NOT NULL,
                     topics_json TEXT NOT NULL DEFAULT '[]',
                     title TEXT NOT NULL,
                     blocks_json TEXT NOT NULL DEFAULT '[]',
                     search_text TEXT NOT NULL DEFAULT '',
                     anchor_ids_json TEXT NOT NULL DEFAULT '[]',
                     status TEXT NOT NULL CHECK (status IN ('draft','staging','published','archived')),
                     verification TEXT NOT NULL CHECK (verification IN ('unchecked','verified')),
                     unsure_count INTEGER NOT NULL DEFAULT 0 CHECK (unsure_count >= 0),
                     metadata_json TEXT NOT NULL DEFAULT '{}',
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL
                 );
                 DROP TABLE notes;
                 CREATE TABLE notes (
                     id TEXT PRIMARY KEY,
                     subject TEXT NOT NULL,
                     title TEXT NOT NULL,
                     outline_json TEXT NOT NULL DEFAULT '[]',
                     view_settings_json TEXT NOT NULL DEFAULT '{}',
                     status TEXT NOT NULL CHECK (status IN ('draft','staging','published','archived')),
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL
                 );
                 DROP TABLE exam_sets;
                 CREATE TABLE exam_sets (
                     id TEXT PRIMARY KEY,
                     subject TEXT NOT NULL,
                     title TEXT NOT NULL,
                     source_kind TEXT NOT NULL CHECK (source_kind IN ('past_exam','question_bank','original','custom')),
                     exam_year INTEGER,
                     source_resource_id TEXT REFERENCES resources(id),
                     expected_questions INTEGER CHECK (expected_questions IS NULL OR expected_questions >= 0),
                     metadata_json TEXT NOT NULL DEFAULT '{}',
                     is_complete INTEGER NOT NULL CHECK (is_complete IN (0,1))
                 );
                 DROP TABLE question_groups;
                 CREATE TABLE question_groups (
                     id TEXT PRIMARY KEY,
                     exam_set_id TEXT REFERENCES exam_sets(id),
                     title TEXT,
                     shared_stem_blocks_json TEXT NOT NULL DEFAULT '[]'
                 );
                 DROP TABLE question_cards;
                 CREATE TABLE question_cards (
                     id TEXT PRIMARY KEY,
                     exam_set_id TEXT REFERENCES exam_sets(id),
                     question_group_id TEXT REFERENCES question_groups(id),
                     question_no INTEGER CHECK (question_no IS NULL OR question_no >= 0),
                     subject TEXT NOT NULL,
                     topics_json TEXT NOT NULL DEFAULT '[]',
                     stem_blocks_json TEXT NOT NULL DEFAULT '[]',
                     explanation_blocks_json TEXT NOT NULL DEFAULT '[]',
                     search_text TEXT NOT NULL DEFAULT '',
                     anchor_ids_json TEXT NOT NULL DEFAULT '[]',
                     question_type TEXT NOT NULL CHECK (question_type IN (
                         'single_choice','multiple_choice','short_answer','vocab','image_qa',
                         'image_occlusion','pin_identify','pin_locate'
                     )),
                     grading_mode TEXT NOT NULL CHECK (grading_mode IN ('exact','any_accepted','voided')),
                     options_json TEXT NOT NULL DEFAULT '[]',
                     answer_json TEXT NOT NULL DEFAULT '[]',
                     accepted_answers_json TEXT NOT NULL DEFAULT '[]',
                     answer_source_kind TEXT NOT NULL CHECK (answer_source_kind IN (
                         'official','peer_note','duplicate_question','inferred','original_authored','unanswered'
                     )),
                     answer_basis TEXT,
                     duplicate_question_id TEXT REFERENCES question_cards(id),
                     status TEXT NOT NULL CHECK (status IN ('draft','staging','published','archived')),
                     verification TEXT NOT NULL CHECK (verification IN ('unchecked','verified')),
                     unsure_count INTEGER NOT NULL DEFAULT 0 CHECK (unsure_count >= 0),
                     metadata_json TEXT NOT NULL DEFAULT '{}',
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL
                 );
                 DROP TABLE subject_groups;
                 CREATE TABLE subject_groups (
                     id TEXT PRIMARY KEY,
                     parent_id TEXT REFERENCES subject_groups(id) ON DELETE CASCADE,
                     name TEXT NOT NULL,
                     sort_order INTEGER NOT NULL DEFAULT 0,
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL
                 );
                 PRAGMA user_version = 9;",
            )
            .unwrap();

        // Fixtures. Two owner accounts prove "first owner" selection.
        connection
            .execute_batch(
                "INSERT INTO users (id, display_name, created_at) VALUES
                     ('01900000-0000-7000-8000-000000000101', 'Owner One', '2026-01-01T00:00:00.000000Z'),
                     ('01900000-0000-7000-8000-000000000102', 'Owner Two', '2026-01-03T00:00:00.000000Z'),
                     ('01900000-0000-7000-8000-000000000103', 'Reviewer', '2026-01-02T00:00:00.000000Z'),
                     ('01900000-0000-7000-8000-000000000104', 'Contributor', '2026-01-04T00:00:00.000000Z'),
                     ('01900000-0000-7000-8000-000000000105', 'Member', '2026-01-05T00:00:00.000000Z'),
                     ('01900000-0000-7000-8000-000000000106', 'Disabled', '2026-01-06T00:00:00.000000Z');
                 INSERT INTO credentials (user_id, username, password_hash, role, created_at, disabled_at) VALUES
                     ('01900000-0000-7000-8000-000000000101', 'owner1', 'h', 'owner', '2026-01-01T00:00:00.000000Z', NULL),
                     ('01900000-0000-7000-8000-000000000102', 'owner2', 'h', 'owner', '2026-01-03T00:00:00.000000Z', NULL),
                     ('01900000-0000-7000-8000-000000000103', 'rev', 'h', 'reviewer', '2026-01-02T00:00:00.000000Z', NULL),
                     ('01900000-0000-7000-8000-000000000104', 'con', 'h', 'contributor', '2026-01-04T00:00:00.000000Z', NULL),
                     ('01900000-0000-7000-8000-000000000105', 'mem', 'h', 'member', '2026-01-05T00:00:00.000000Z', NULL),
                     ('01900000-0000-7000-8000-000000000106', 'dis', 'h', 'member', '2026-01-06T00:00:00.000000Z', '2026-02-01T00:00:00.000000Z');
                 INSERT INTO invites (code_hash, id, role, grants_json, note, created_by, created_at, expires_at) VALUES
                     ('hash-rev', 'inv-1', 'reviewer', '[{\"scope_kind\":\"subject\",\"scope_id\":\"physics\",\"role\":\"contributor\"}]', NULL, '01900000-0000-7000-8000-000000000101', '2026-01-07T00:00:00.000000Z', '2027-01-01T00:00:00.000000Z'),
                     ('hash-con', 'inv-2', 'contributor', '[]', 'hello', '01900000-0000-7000-8000-000000000101', '2026-01-08T00:00:00.000000Z', '2027-01-01T00:00:00.000000Z');
                 INSERT INTO user_scope_grants (id, user_id, scope_kind, scope_id, role, granted_by, created_at) VALUES
                     ('grant-1', '01900000-0000-7000-8000-000000000103', 'subject', 'physics', 'contributor', '01900000-0000-7000-8000-000000000101', '2026-01-09T00:00:00.000000Z');
                 INSERT INTO subject_groups (id, parent_id, name, sort_order, created_at, updated_at) VALUES
                     ('01900000-0000-7000-8000-000000000401', NULL, 'Science', 0, '2026-01-01T00:00:00.000000Z', '2026-01-01T00:00:00.000000Z');
                 INSERT INTO resources (id, kind, title, sha256, byte_size, sensitivity, export_policy, created_at) VALUES
                     ('01900000-0000-7000-8000-000000000201', 'pdf', 'Textbook', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 10, 'normal', 'allow', '2026-01-01T00:00:00.000000Z');
                 INSERT INTO exam_sets (id, subject, title, source_kind, source_resource_id, is_complete) VALUES
                     ('01900000-0000-7000-8000-000000000202', 'physics', 'Midterm', 'original', '01900000-0000-7000-8000-000000000201', 1);
                 INSERT INTO question_groups (id, exam_set_id, title, shared_stem_blocks_json) VALUES
                     ('01900000-0000-7000-8000-000000000203', '01900000-0000-7000-8000-000000000202', 'Group', '[]');
                 INSERT INTO question_cards (id, exam_set_id, question_group_id, subject, question_type, grading_mode, answer_source_kind, status, verification, created_at, updated_at) VALUES
                     ('01900000-0000-7000-8000-000000000204', '01900000-0000-7000-8000-000000000202', '01900000-0000-7000-8000-000000000203', 'physics', 'single_choice', 'exact', 'official', 'published', 'unchecked', '2026-01-01T00:00:00.000000Z', '2026-01-01T00:00:00.000000Z');
                 INSERT INTO knowledge_cards (id, subject, title, status, verification, created_at, updated_at) VALUES
                     ('01900000-0000-7000-8000-000000000205', 'physics', 'Card', 'published', 'unchecked', '2026-01-01T00:00:00.000000Z', '2026-01-01T00:00:00.000000Z');
                 INSERT INTO notes (id, subject, title, status, created_at, updated_at) VALUES
                     ('01900000-0000-7000-8000-000000000206', 'physics', 'Note', 'published', '2026-01-01T00:00:00.000000Z', '2026-01-01T00:00:00.000000Z');
                 INSERT INTO proposals (id, target_kind, target_id, payload_json, submitted_by, submitted_by_user_id, status, created_at, updated_at, sync_cursor) VALUES
                     ('01900000-0000-7000-8000-000000000301', 'knowledge_card', '01900000-0000-7000-8000-000000000205', '{}', 'member:rev', '01900000-0000-7000-8000-000000000103', 'pending', '2026-01-10T00:00:00.000000Z', '2026-01-10T00:00:00.000000Z', 1),
                     ('01900000-0000-7000-8000-000000000302', 'note', '01900000-0000-7000-8000-000000000206', '{}', 'owner', '01900000-0000-7000-8000-000000000101', 'approved', '2026-01-11T00:00:00.000000Z', '2026-01-11T00:00:00.000000Z', 2),
                     ('01900000-0000-7000-8000-000000000303', 'knowledge_card', '01900000-0000-7000-8000-000000000205', '{}', 'member:con', '01900000-0000-7000-8000-000000000104', 'rejected', '2026-01-12T00:00:00.000000Z', '2026-01-12T00:00:00.000000Z', 3);
                 INSERT INTO agent_tokens (id, user_id, name, token_hash, permissions_json, subject_group_id, created_at, last_used_at) VALUES
                     ('tok-propose', '01900000-0000-7000-8000-000000000101', 'a', 'h1', '[\"read\",\"propose\",\"upload\",\"study\"]', NULL, '2026-01-01T00:00:00.000000Z', NULL),
                     ('tok-publish-review', '01900000-0000-7000-8000-000000000103', 'b', 'h2', '[\"read\",\"publish\",\"review\"]', NULL, '2026-01-01T00:00:00.000000Z', NULL),
                     ('tok-both', '01900000-0000-7000-8000-000000000105', 'c', 'h3', '[\"read\",\"propose\",\"publish\"]', NULL, '2026-01-01T00:00:00.000000Z', NULL);
                 INSERT INTO oauth_clients (client_id, client_secret_hash, name, redirect_uris_json, is_dynamic, is_confidential, created_by, created_at) VALUES
                     ('client-1', NULL, 'Client', '[]', 0, 0, '01900000-0000-7000-8000-000000000101', '2026-01-01T00:00:00.000000Z');
                 INSERT INTO oauth_grants (id, client_id, user_id, permissions_json, subject_group_id, resource, created_at, last_used_at, revoked_at) VALUES
                     ('ogrant-1', 'client-1', '01900000-0000-7000-8000-000000000101', '[\"read\",\"propose\"]', NULL, NULL, '2026-01-01T00:00:00.000000Z', NULL, NULL);
                 INSERT INTO oauth_auth_codes (code_hash, user_id, client_id, redirect_uri, permissions_json, subject_group_id, resource, code_challenge, created_at, expires_at) VALUES
                     ('code-1', '01900000-0000-7000-8000-000000000101', 'client-1', 'https://example.org/cb', '[\"read\",\"publish\"]', NULL, NULL, 'ch', '2026-01-01T00:00:00.000000Z', '2026-01-02T00:00:00.000000Z');",
            )
            .unwrap();

        database.migrate().unwrap();
        assert_eq!(database.schema_version().unwrap(), 10);
        let connection = database.connection();

        let role_of = |username: &str| -> String {
            connection
                .query_row(
                    "SELECT role FROM credentials WHERE username = ?1",
                    params![username],
                    |row| row.get(0),
                )
                .unwrap()
        };
        assert_eq!(role_of("owner1"), "admin");
        assert_eq!(role_of("owner2"), "admin");
        assert_eq!(role_of("rev"), "contributor");
        assert_eq!(role_of("con"), "user");
        assert_eq!(role_of("mem"), "user");
        assert_eq!(role_of("dis"), "user");
        let disabled_at: Option<String> = connection
            .query_row(
                "SELECT disabled_at FROM credentials WHERE username = 'dis'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(disabled_at.is_some(), "disabled accounts stay disabled");

        let invite_roles: Vec<String> = connection
            .prepare("SELECT role FROM invites ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|row| row.unwrap())
            .collect();
        assert_eq!(invite_roles, ["contributor", "user"]);
        assert!(!table_has_column(connection, "invites", "grants_json").unwrap());

        let tables: Vec<String> = connection
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|row| row.unwrap())
            .collect();
        assert!(!tables.contains(&"user_scope_grants".to_owned()));
        assert!(tables.contains(&"comments".to_owned()));

        for table in [
            "resources",
            "knowledge_cards",
            "notes",
            "exam_sets",
            "question_groups",
            "question_cards",
        ] {
            let (owner, visibility): (String, String) = connection
                .query_row(
                    &format!("SELECT owner_user_id, visibility FROM {table} LIMIT 1"),
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(
                owner, "01900000-0000-7000-8000-000000000101",
                "{table} owner must be the first owner account"
            );
            assert_eq!(visibility, "public", "{table} must migrate to public");
        }
        let group_owner: Option<String> = connection
            .query_row(
                "SELECT owner_user_id FROM subject_groups LIMIT 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(group_owner, None, "existing groups stay on the public tree");

        let proposal_kinds: Vec<(String, Option<String>)> = connection
            .prepare("SELECT status, kind FROM proposals ORDER BY sync_cursor")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(|row| row.unwrap())
            .collect();
        assert_eq!(
            proposal_kinds,
            [
                ("pending".to_owned(), Some("publish_request".to_owned())),
                ("approved".to_owned(), Some("direct".to_owned())),
                ("rejected".to_owned(), Some("direct".to_owned())),
            ]
        );

        assert!(!table_has_column(connection, "agent_tokens", "subject_group_id").unwrap());
        assert!(!table_has_column(connection, "oauth_grants", "subject_group_id").unwrap());
        assert!(!table_has_column(connection, "oauth_auth_codes", "subject_group_id").unwrap());
        let token_perms = |id: &str| -> String {
            connection
                .query_row(
                    "SELECT permissions_json FROM agent_tokens WHERE id = ?1",
                    params![id],
                    |row| row.get(0),
                )
                .unwrap()
        };
        assert_eq!(
            token_perms("tok-propose"),
            "[\"read\",\"write\",\"upload\",\"publish\",\"study\"]"
        );
        assert_eq!(
            token_perms("tok-publish-review"),
            "[\"read\",\"write\",\"publish\",\"review\"]"
        );
        assert_eq!(token_perms("tok-both"), "[\"read\",\"write\",\"publish\"]");
        let grant_perms: String = connection
            .query_row(
                "SELECT permissions_json FROM oauth_grants WHERE id = 'ogrant-1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(grant_perms, "[\"read\",\"write\",\"publish\"]");
        let code_perms: String = connection
            .query_row(
                "SELECT permissions_json FROM oauth_auth_codes WHERE code_hash = 'code-1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(code_perms, "[\"read\",\"write\",\"publish\"]");

        let integrity: String = connection
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(integrity, "ok");

        // Re-running the migration is a no-op.
        let after_first = snapshot_tables(connection);
        database.migrate().unwrap();
        assert_eq!(database.schema_version().unwrap(), 10);
        assert_eq!(snapshot_tables(database.connection()), after_first);
    }
}
