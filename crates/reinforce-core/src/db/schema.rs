pub const SCHEMA_VERSION: u32 = 10;

pub const SCHEMA: &str = r#"
-- Content Store: shared, source-grounded entities.
CREATE TABLE IF NOT EXISTS resources (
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

CREATE TABLE IF NOT EXISTS anchors (
    id TEXT PRIMARY KEY,
    resource_id TEXT NOT NULL REFERENCES resources(id),
    anchor_kind TEXT NOT NULL CHECK (anchor_kind IN ('pdf_page','rect','media_span')),
    pdf_page INTEGER CHECK (pdf_page IS NULL OR pdf_page >= 0),
    printed_page INTEGER CHECK (printed_page IS NULL OR printed_page >= 0),
    legend_pdf_page INTEGER CHECK (legend_pdf_page IS NULL OR legend_pdf_page >= 0),
    x REAL, y REAL, w REAL, h REAL,
    start_ms INTEGER, end_ms INTEGER,
    CHECK (anchor_kind != 'pdf_page' OR pdf_page IS NOT NULL),
    CHECK (anchor_kind != 'rect' OR (
        x IS NOT NULL AND y IS NOT NULL AND w IS NOT NULL AND h IS NOT NULL
        AND x >= 0.0 AND x <= 1.0 AND y >= 0.0 AND y <= 1.0
        AND w > 0.0 AND h > 0.0 AND x + w <= 1.0 AND y + h <= 1.0
    )),
    CHECK (anchor_kind != 'media_span' OR (
        start_ms IS NOT NULL AND end_ms IS NOT NULL AND end_ms > start_ms
    ))
);

CREATE TABLE IF NOT EXISTS knowledge_cards (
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

CREATE TABLE IF NOT EXISTS notes (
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

CREATE TABLE IF NOT EXISTS exam_sets (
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

CREATE TABLE IF NOT EXISTS question_groups (
    id TEXT PRIMARY KEY,
    exam_set_id TEXT REFERENCES exam_sets(id),
    title TEXT,
    shared_stem_blocks_json TEXT NOT NULL DEFAULT '[]',
    owner_user_id TEXT NOT NULL REFERENCES users(id),
    visibility TEXT NOT NULL CHECK (visibility IN ('private','public'))
);

-- Nested subject folders for the library view. A group owns a sorted set of
-- subject names; bundles inherit every subject of their descendants so a drill
-- can be scoped to one folder at any depth. A NULL owner is the shared public
-- tree; a set owner scopes the folder to that account's private tree.
CREATE TABLE IF NOT EXISTS subject_groups (
    id TEXT PRIMARY KEY,
    parent_id TEXT REFERENCES subject_groups(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    owner_user_id TEXT REFERENCES users(id)
);

CREATE INDEX IF NOT EXISTS subject_groups_parent ON subject_groups (parent_id, sort_order, name);

CREATE TABLE IF NOT EXISTS subject_group_subjects (
    group_id TEXT NOT NULL REFERENCES subject_groups(id) ON DELETE CASCADE,
    subject TEXT NOT NULL,
    PRIMARY KEY (group_id, subject)
);

CREATE INDEX IF NOT EXISTS subject_group_subjects_subject ON subject_group_subjects (subject);

CREATE TABLE IF NOT EXISTS question_cards (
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

CREATE TABLE IF NOT EXISTS edges (
    id TEXT PRIMARY KEY,
    edge_type TEXT NOT NULL CHECK (edge_type IN ('tests','confusable_with','prerequisite','variant_of')),
    from_kind TEXT NOT NULL CHECK (from_kind IN ('card','question','option')),
    from_id TEXT NOT NULL,
    from_option_key TEXT,
    from_key TEXT NOT NULL,
    to_kind TEXT NOT NULL CHECK (to_kind IN ('card','question','option')),
    to_id TEXT NOT NULL,
    to_option_key TEXT,
    to_key TEXT NOT NULL,
    created_at TEXT NOT NULL,
    CHECK (from_kind = 'option' OR from_option_key IS NULL),
    CHECK (to_kind = 'option' OR to_option_key IS NULL)
);

CREATE UNIQUE INDEX IF NOT EXISTS edges_identity ON edges (
    edge_type, from_key, to_key
);

CREATE INDEX IF NOT EXISTS edges_from_key ON edges (from_key);
CREATE INDEX IF NOT EXISTS edges_to_key ON edges (to_key);

CREATE TABLE IF NOT EXISTS proposals (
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

CREATE INDEX IF NOT EXISTS proposals_submitted_by_user_id ON proposals (submitted_by_user_id);

-- Sidebar comments on public content. `entity_kind` uses the proposal target
-- wire names (for example 'knowledge_card'); `anchor_json` is a W3C
-- TextQuoteSelector and is NULL for whole-document comments. Rows are
-- soft-deleted (`deleted_at`) and never hard-deleted, so reply threads keep
-- their structure.
CREATE TABLE IF NOT EXISTS comments (
    id TEXT PRIMARY KEY,
    entity_kind TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    parent_id TEXT REFERENCES comments(id) ON DELETE CASCADE,
    author_user_id TEXT NOT NULL REFERENCES users(id),
    author_token_id TEXT,
    body TEXT NOT NULL,
    anchor_json TEXT,
    resolved_at TEXT,
    resolved_by_user_id TEXT REFERENCES users(id),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT
);

CREATE INDEX IF NOT EXISTS comments_entity ON comments (entity_kind, entity_id, created_at, id);
CREATE INDEX IF NOT EXISTS comments_parent ON comments (parent_id);

-- Who introduced a resource file. A contributor who uploaded a file may
-- reference it in their own proposals before any card links to it; the row is
-- written once on insert and never reassigned, so a duplicate upload of the
-- same bytes never transfers that access.
CREATE TABLE IF NOT EXISTS resource_uploads (
    resource_id TEXT NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    -- Empty for an upload from a browser session.
    token_id TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    PRIMARY KEY (resource_id, user_id, token_id)
);

CREATE INDEX IF NOT EXISTS resource_uploads_user ON resource_uploads (user_id);

-- One-time upload tickets behind `resource_upload_begin`. The plaintext secret
-- lives only in the returned URL; the row keeps its SHA-256 hash, the token and
-- account it is bound to, the declared metadata and the enforced limits. A row
-- is deleted atomically when an upload starts, so a replayed URL cannot store a
-- second file, and `expires_at` bounds how long an unused URL stays valid.
CREATE TABLE IF NOT EXISTS upload_tickets (
    ticket_hash TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    token_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('pdf','image','audio','video','transcript','web')),
    title TEXT NOT NULL,
    mime TEXT NOT NULL,
    max_bytes INTEGER NOT NULL CHECK (max_bytes > 0),
    page_count INTEGER CHECK (page_count IS NULL OR page_count >= 0),
    width INTEGER CHECK (width IS NULL OR width > 0),
    height INTEGER CHECK (height IS NULL OR height > 0),
    license TEXT,
    attribution_url TEXT,
    attribution_notice TEXT,
    sensitivity TEXT NOT NULL CHECK (sensitivity IN ('normal','restricted')),
    export_policy TEXT NOT NULL CHECK (export_policy IN ('allow','redact','owner_only')),
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS upload_tickets_user ON upload_tickets (user_id);
CREATE INDEX IF NOT EXISTS upload_tickets_expiry ON upload_tickets (expires_at);

-- Study Store: per-user, append-only and deterministically derivable.
CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY,
    display_name TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS app_settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS credentials (
    user_id TEXT PRIMARY KEY REFERENCES users(id),
    username TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('user','contributor','admin')),
    created_at TEXT NOT NULL,
    disabled_at TEXT
);

CREATE TABLE IF NOT EXISTS sessions (
    token_hash TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id),
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS sessions_user_id ON sessions (user_id);

CREATE TABLE IF NOT EXISTS invites (
    code_hash TEXT PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    role TEXT NOT NULL DEFAULT 'user' CHECK (role IN ('user','contributor')),
    note TEXT,
    created_by TEXT NOT NULL REFERENCES users(id),
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS agent_tokens (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    permissions_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    last_used_at TEXT
);

CREATE INDEX IF NOT EXISTS agent_tokens_user ON agent_tokens (user_id);

-- MCP OAuth 2.1. A client is either pre-registered by the owner (static) or
-- registered through RFC 7591 dynamic client registration; both end up in the
-- same table so one authorization path serves every client. The client secret,
-- the authorization code and both token kinds are stored as SHA-256 hashes
-- only, exactly like agent tokens and sessions.
CREATE TABLE IF NOT EXISTS oauth_clients (
    client_id TEXT PRIMARY KEY,
    client_secret_hash TEXT,
    name TEXT NOT NULL,
    redirect_uris_json TEXT NOT NULL DEFAULT '[]',
    is_dynamic INTEGER NOT NULL CHECK (is_dynamic IN (0,1)),
    is_confidential INTEGER NOT NULL CHECK (is_confidential IN (0,1)),
    created_by TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at TEXT NOT NULL,
    CHECK (is_confidential = 0 OR client_secret_hash IS NOT NULL)
);

CREATE INDEX IF NOT EXISTS oauth_clients_created ON oauth_clients (created_at);

-- One row per (user, client) consent. A grant carries the permission set the
-- user approved, so every access token resolves through the same
-- `AccessPolicy` an agent token uses.
CREATE TABLE IF NOT EXISTS oauth_grants (
    id TEXT PRIMARY KEY,
    client_id TEXT NOT NULL REFERENCES oauth_clients(client_id) ON DELETE CASCADE,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    permissions_json TEXT NOT NULL,
    resource TEXT,
    created_at TEXT NOT NULL,
    last_used_at TEXT,
    revoked_at TEXT
);

CREATE INDEX IF NOT EXISTS oauth_grants_user ON oauth_grants (user_id, created_at);
CREATE INDEX IF NOT EXISTS oauth_grants_client ON oauth_grants (client_id);

-- A single-use, 60-second authorization code. Consuming it deletes the row, so
-- a replayed code can never mint a second grant, and the PKCE challenge that
-- protects the exchange travels with the code.
CREATE TABLE IF NOT EXISTS oauth_auth_codes (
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

CREATE INDEX IF NOT EXISTS oauth_auth_codes_expiry ON oauth_auth_codes (expires_at);

-- Issued access and refresh tokens, hashed. A refresh token is rotated by
-- stamping `rotated_at`; presenting one that is already stamped revokes the
-- whole grant, which is how a stolen refresh token is contained.
CREATE TABLE IF NOT EXISTS oauth_tokens (
    token_hash TEXT PRIMARY KEY,
    grant_id TEXT NOT NULL REFERENCES oauth_grants(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('access','refresh')),
    scope TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    rotated_at TEXT,
    revoked_at TEXT
);

CREATE INDEX IF NOT EXISTS oauth_tokens_grant ON oauth_tokens (grant_id);
CREATE INDEX IF NOT EXISTS oauth_tokens_expiry ON oauth_tokens (expires_at);

CREATE TABLE IF NOT EXISTS attempt_logs (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id),
    card_id TEXT NOT NULL,
    direction TEXT NOT NULL CHECK (direction IN ('default','forward','reverse')),
    session_mode TEXT NOT NULL CHECK (session_mode IN (
        'daily_due','full_exam','topic_drill','practical_exam','weakness_drill'
    )),
    submitted_payload TEXT NOT NULL DEFAULT '{}',
    is_correct INTEGER NOT NULL CHECK (is_correct IN (0,1)),
    duration_ms INTEGER NOT NULL CHECK (duration_ms >= 0),
    confidence TEXT NOT NULL CHECK (confidence IN ('certain','split','guessed')),
    error_tags_json TEXT NOT NULL DEFAULT '[]',
    created_at TEXT NOT NULL,
    sync_cursor INTEGER NOT NULL DEFAULT 0,
    affects_scheduling INTEGER NOT NULL DEFAULT 1 CHECK (affects_scheduling IN (0,1))
);

CREATE INDEX IF NOT EXISTS attempt_logs_replay ON attempt_logs (user_id, card_id, direction, created_at);

CREATE INDEX IF NOT EXISTS attempt_logs_sync ON attempt_logs (user_id, sync_cursor, id);

CREATE TRIGGER IF NOT EXISTS attempt_logs_no_update
BEFORE UPDATE ON attempt_logs
BEGIN
    SELECT RAISE(ABORT, 'attempt logs are append-only');
END;

CREATE TRIGGER IF NOT EXISTS attempt_logs_no_delete
BEFORE DELETE ON attempt_logs
BEGIN
    SELECT RAISE(ABORT, 'attempt logs are append-only');
END;

CREATE TABLE IF NOT EXISTS card_scheduling (
    user_id TEXT NOT NULL REFERENCES users(id),
    card_id TEXT NOT NULL,
    direction TEXT NOT NULL CHECK (direction IN ('default','forward','reverse')),
    stability REAL NOT NULL CHECK (stability >= 0.0),
    difficulty REAL NOT NULL CHECK (difficulty >= 0.0),
    reps INTEGER NOT NULL CHECK (reps >= 0),
    lapses INTEGER NOT NULL CHECK (lapses >= 0),
    state TEXT NOT NULL CHECK (state IN ('new','learning','review','relearning')),
    last_review_at TEXT,
    due_at TEXT,
    desired_retention REAL NOT NULL CHECK (desired_retention > 0.0 AND desired_retention < 1.0),
    updated_at TEXT NOT NULL,
    PRIMARY KEY (user_id, card_id, direction)
);

CREATE TABLE IF NOT EXISTS user_card_meta (
    user_id TEXT NOT NULL REFERENCES users(id),
    card_id TEXT NOT NULL,
    starred INTEGER NOT NULL CHECK (starred IN (0,1)),
    personal_tags_json TEXT NOT NULL DEFAULT '[]',
    personal_note TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (user_id, card_id)
);

-- Device sync bookkeeping. These tables never touch the append-only attempt
-- log or the mutable personal rows: a failed request only leaves the work
-- marked as pending, so retrying a batch is always safe.
CREATE TABLE IF NOT EXISTS sync_state (
    user_id TEXT PRIMARY KEY REFERENCES users(id),
    remote_user_id TEXT NOT NULL,
    pull_cursor INTEGER NOT NULL DEFAULT 0 CHECK (pull_cursor >= 0),
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sync_attempt_uploads (
    attempt_id TEXT PRIMARY KEY REFERENCES attempt_logs(id),
    uploaded_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sync_meta_uploads (
    user_id TEXT NOT NULL REFERENCES users(id),
    card_id TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (user_id, card_id)
);

-- External-content FTS5 with the trigram tokenizer so CJK substring queries work.
-- Only readable text is indexed; topics are flattened by the writer.
CREATE VIRTUAL TABLE IF NOT EXISTS knowledge_cards_fts USING fts5(
    title, subject, search_text,
    content='knowledge_cards', content_rowid='rowid', tokenize='trigram'
);

CREATE TRIGGER IF NOT EXISTS knowledge_cards_fts_insert AFTER INSERT ON knowledge_cards BEGIN
    INSERT INTO knowledge_cards_fts(rowid, title, subject, search_text)
    VALUES (new.rowid, new.title, new.subject, new.search_text);
END;

CREATE TRIGGER IF NOT EXISTS knowledge_cards_fts_delete AFTER DELETE ON knowledge_cards BEGIN
    INSERT INTO knowledge_cards_fts(knowledge_cards_fts, rowid, title, subject, search_text)
    VALUES ('delete', old.rowid, old.title, old.subject, old.search_text);
END;

CREATE TRIGGER IF NOT EXISTS knowledge_cards_fts_update AFTER UPDATE ON knowledge_cards BEGIN
    INSERT INTO knowledge_cards_fts(knowledge_cards_fts, rowid, title, subject, search_text)
    VALUES ('delete', old.rowid, old.title, old.subject, old.search_text);
    INSERT INTO knowledge_cards_fts(rowid, title, subject, search_text)
    VALUES (new.rowid, new.title, new.subject, new.search_text);
END;

CREATE VIRTUAL TABLE IF NOT EXISTS question_cards_fts USING fts5(
    subject, search_text,
    content='question_cards', content_rowid='rowid', tokenize='trigram'
);

CREATE TRIGGER IF NOT EXISTS question_cards_fts_insert AFTER INSERT ON question_cards BEGIN
    INSERT INTO question_cards_fts(rowid, subject, search_text)
    VALUES (new.rowid, new.subject, new.search_text);
END;

CREATE TRIGGER IF NOT EXISTS question_cards_fts_delete AFTER DELETE ON question_cards BEGIN
    INSERT INTO question_cards_fts(question_cards_fts, rowid, subject, search_text)
    VALUES ('delete', old.rowid, old.subject, old.search_text);
END;

CREATE TRIGGER IF NOT EXISTS question_cards_fts_update AFTER UPDATE ON question_cards BEGIN
    INSERT INTO question_cards_fts(question_cards_fts, rowid, subject, search_text)
    VALUES ('delete', old.rowid, old.subject, old.search_text);
    INSERT INTO question_cards_fts(rowid, subject, search_text)
    VALUES (new.rowid, new.subject, new.search_text);
END;
"#;
