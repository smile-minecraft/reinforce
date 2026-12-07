use std::collections::BTreeSet;
use std::str::FromStr;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::User;
use crate::db::study::insert_user;
use crate::primitives::{Error, Result, UserId};
use crate::timestamp::Timestamp;

/// Global role ordered from lowest to highest privilege. Roles are
/// site-wide; there is no per-subject scoping in the v2 model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Contributor,
    Admin,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Contributor => "contributor",
            Self::Admin => "admin",
        }
    }
}

impl FromStr for Role {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "user" => Ok(Self::User),
            "contributor" => Ok(Self::Contributor),
            "admin" => Ok(Self::Admin),
            _ => Err(Error::InvalidValue("role", value.to_owned())),
        }
    }
}

/// Fine-grained capability of an agent token. `read` is mandatory and
/// `publish` implies `write`; the holder's live account role is still an
/// upper bound on every request (effective rights are the intersection).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentPermission {
    Read,
    Write,
    Upload,
    Publish,
    Comment,
    Study,
    Review,
    Admin,
}

impl AgentPermission {
    pub const ALL: [Self; 8] = [
        Self::Read,
        Self::Write,
        Self::Upload,
        Self::Publish,
        Self::Comment,
        Self::Study,
        Self::Review,
        Self::Admin,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Upload => "upload",
            Self::Publish => "publish",
            Self::Comment => "comment",
            Self::Study => "study",
            Self::Review => "review",
            Self::Admin => "admin",
        }
    }

    pub fn default_set() -> BTreeSet<Self> {
        [Self::Read, Self::Write, Self::Upload, Self::Study]
            .into_iter()
            .collect()
    }

    pub fn for_scope(scope: AgentTokenScope) -> BTreeSet<Self> {
        match scope {
            AgentTokenScope::ReadOnly => [Self::Read, Self::Study].into_iter().collect(),
            AgentTokenScope::Propose => Self::default_set(),
        }
    }
}

impl FromStr for AgentPermission {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "read" => Ok(Self::Read),
            "write" => Ok(Self::Write),
            "upload" => Ok(Self::Upload),
            "publish" => Ok(Self::Publish),
            "comment" => Ok(Self::Comment),
            "study" => Ok(Self::Study),
            "review" => Ok(Self::Review),
            "admin" => Ok(Self::Admin),
            _ => Err(Error::InvalidValue("agent_permission", value.to_owned())),
        }
    }
}

/// Legacy display-only scope derived from a permission set for existing clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentTokenScope {
    ReadOnly,
    Propose,
}

impl AgentTokenScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::Propose => "propose",
        }
    }

    pub fn from_permissions(permissions: &BTreeSet<AgentPermission>) -> Self {
        if permissions.contains(&AgentPermission::Write) {
            Self::Propose
        } else {
            Self::ReadOnly
        }
    }
}

impl FromStr for AgentTokenScope {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "read_only" => Ok(Self::ReadOnly),
            "propose" => Ok(Self::Propose),
            _ => Err(Error::InvalidValue("agent_token_scope", value.to_owned())),
        }
    }
}

pub fn validate_permissions(permissions: &BTreeSet<AgentPermission>) -> Result<()> {
    if !permissions.contains(&AgentPermission::Read) {
        return Err(Error::InvalidValue(
            "permissions",
            "read is required".to_owned(),
        ));
    }
    if permissions.contains(&AgentPermission::Publish)
        && !permissions.contains(&AgentPermission::Write)
    {
        return Err(Error::InvalidValue(
            "permissions",
            "publish requires write".to_owned(),
        ));
    }
    Ok(())
}

fn encode_permissions(permissions: &BTreeSet<AgentPermission>) -> Result<String> {
    validate_permissions(permissions)?;
    Ok(serde_json::to_string(permissions)?)
}

fn decode_permissions(
    raw: &str,
    column: usize,
) -> std::result::Result<BTreeSet<AgentPermission>, rusqlite::Error> {
    let permissions: BTreeSet<AgentPermission> = serde_json::from_str(raw)
        .map_err(|error| sql_conversion_error(column, Error::from(error)))?;
    validate_permissions(&permissions).map_err(|error| sql_conversion_error(column, error))?;
    Ok(permissions)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Credential {
    pub user_id: UserId,
    pub username: String,
    pub password_hash: String,
    pub role: Role,
    pub disabled_at: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionAuth {
    pub user_id: UserId,
    pub role: Role,
    pub expires_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteSummary {
    pub id: String,
    pub role: Role,
    pub note: Option<String>,
    pub created_by: UserId,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserAccount {
    pub user_id: UserId,
    pub username: String,
    pub display_name: String,
    pub role: Role,
    pub disabled_at: Option<Timestamp>,
    pub created_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentTokenRecord {
    pub id: String,
    pub user_id: UserId,
    pub name: String,
    pub permissions: BTreeSet<AgentPermission>,
    pub created_at: Timestamp,
    pub last_used_at: Option<Timestamp>,
}

impl AgentTokenRecord {
    pub fn scope(&self) -> AgentTokenScope {
        AgentTokenScope::from_permissions(&self.permissions)
    }
}

fn sql_conversion_error(column: usize, error: Error) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, Box::new(error))
}

pub fn get_setting(connection: &Connection, key: &str) -> Result<Option<String>> {
    connection
        .query_row(
            "SELECT value FROM app_settings WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .optional()
        .map_err(Into::into)
}

pub fn set_setting(connection: &Connection, key: &str, value: &str) -> Result<()> {
    connection.execute(
        "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

pub fn delete_setting(connection: &Connection, key: &str) -> Result<()> {
    connection.execute("DELETE FROM app_settings WHERE key = ?1", params![key])?;
    Ok(())
}

pub fn user_by_id(connection: &Connection, id: &UserId) -> Result<Option<User>> {
    connection
        .query_row(
            "SELECT id, display_name, created_at FROM users WHERE id = ?1",
            params![id],
            |row| {
                Ok(User {
                    id: row.get(0)?,
                    display_name: row.get(1)?,
                    created_at: row.get(2)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
}

pub fn create_user(connection: &Connection, display_name: &str, now: Timestamp) -> Result<UserId> {
    let id = UserId::generate();
    insert_user(
        connection,
        &User {
            id: id.clone(),
            display_name: display_name.to_owned(),
            created_at: now,
        },
    )?;
    Ok(id)
}

/// Makes sure a store that imported another store's content can point at the
/// account that owns it.
///
/// Content snapshots keep the `owner_user_id` the server recorded, and the
/// ownership columns are foreign keys, so a device that syncs a shared library
/// needs a local row per remote owner. The placeholder carries no credential:
/// the account still cannot sign in on this device, it only names the owner.
/// Accounts that already exist locally are left untouched.
pub fn ensure_remote_owner(connection: &Connection, owner: &UserId) -> Result<()> {
    if user_by_id(connection, owner)?.is_some() {
        return Ok(());
    }
    insert_user(
        connection,
        &User {
            id: owner.clone(),
            display_name: owner.as_str(),
            created_at: Timestamp::now(),
        },
    )
}

pub fn insert_credential(
    connection: &Connection,
    user_id: &UserId,
    username: &str,
    password_hash: &str,
    role: Role,
    now: Timestamp,
) -> Result<()> {
    connection.execute(
        "INSERT INTO credentials (user_id, username, password_hash, role, created_at, disabled_at)
         VALUES (?1, ?2, ?3, ?4, ?5, NULL)",
        params![user_id, username, password_hash, role.as_str(), now],
    )?;
    Ok(())
}

pub fn credential_by_username(
    connection: &Connection,
    username: &str,
) -> Result<Option<Credential>> {
    connection
        .query_row(
            "SELECT user_id, username, password_hash, role, disabled_at
             FROM credentials WHERE username = ?1",
            params![username],
            |row| {
                Ok(Credential {
                    user_id: row.get(0)?,
                    username: row.get(1)?,
                    password_hash: row.get(2)?,
                    role: Role::from_str(&row.get::<_, String>(3)?)
                        .map_err(|error| sql_conversion_error(3, error))?,
                    disabled_at: row.get(4)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
}

pub fn credential_by_user_id(
    connection: &Connection,
    user_id: &UserId,
) -> Result<Option<Credential>> {
    connection
        .query_row(
            "SELECT user_id, username, password_hash, role, disabled_at
             FROM credentials WHERE user_id = ?1",
            params![user_id],
            |row| {
                Ok(Credential {
                    user_id: row.get(0)?,
                    username: row.get(1)?,
                    password_hash: row.get(2)?,
                    role: Role::from_str(&row.get::<_, String>(3)?)
                        .map_err(|error| sql_conversion_error(3, error))?,
                    disabled_at: row.get(4)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
}

pub fn admin_exists(connection: &Connection) -> Result<bool> {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM credentials WHERE role = 'admin' AND disabled_at IS NULL)",
            [],
            |row| row.get::<_, i64>(0),
        )
        .map(|value| value != 0)
        .map_err(Into::into)
}

fn active_admin_count(connection: &Connection) -> Result<i64> {
    connection
        .query_row(
            "SELECT COUNT(*) FROM credentials WHERE role = 'admin' AND disabled_at IS NULL",
            [],
            |row| row.get(0),
        )
        .map_err(Into::into)
}

/// The first (earliest-created) administrator account, used to attribute
/// content that predates ownership columns and as the write-path fallback
/// when a submission carries no account identity.
pub fn first_admin_user_id(connection: &Connection) -> Result<Option<UserId>> {
    connection
        .query_row(
            "SELECT user_id FROM credentials WHERE role = 'admin' ORDER BY created_at, user_id LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(Into::into)
}

/// Resolves the `owner_user_id` for a content write: the preferred account
/// when it exists, otherwise the first administrator, otherwise the first
/// credential account, otherwise the first user row. Errors only when the
/// store has no user at all.
pub fn resolve_content_owner(
    connection: &Connection,
    preferred: Option<&UserId>,
) -> Result<UserId> {
    if let Some(user_id) = preferred
        && user_by_id(connection, user_id)?.is_some()
    {
        return Ok(user_id.clone());
    }
    if let Some(admin_id) = first_admin_user_id(connection)? {
        return Ok(admin_id);
    }
    let first_account: Option<UserId> = connection
        .query_row(
            "SELECT user_id FROM credentials ORDER BY created_at, user_id LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(account) = first_account {
        return Ok(account);
    }
    // Single-user stores may carry only the owner user row (no login
    // credential at all); content still needs an owner to point at.
    let first_user: Option<UserId> = connection
        .query_row(
            "SELECT id FROM users ORDER BY created_at, id LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    first_user.ok_or_else(|| {
        Error::InvalidValue(
            "owner_user_id",
            "no user account exists to own this content".to_owned(),
        )
    })
}

pub fn list_accounts(connection: &Connection) -> Result<Vec<UserAccount>> {
    let mut statement = connection.prepare(
        "SELECT c.user_id, c.username, u.display_name, c.role, c.disabled_at, c.created_at
         FROM credentials c
         JOIN users u ON u.id = c.user_id
         ORDER BY c.created_at, c.username",
    )?;
    let rows = statement.query_map([], |row| {
        Ok(UserAccount {
            user_id: row.get(0)?,
            username: row.get(1)?,
            display_name: row.get(2)?,
            role: Role::from_str(&row.get::<_, String>(3)?)
                .map_err(|error| sql_conversion_error(3, error))?,
            disabled_at: row.get(4)?,
            created_at: row.get(5)?,
        })
    })?;
    rows.collect::<std::result::Result<Vec<_>, rusqlite::Error>>()
        .map_err(Into::into)
}

pub fn get_account(connection: &Connection, user_id: &UserId) -> Result<Option<UserAccount>> {
    let account = connection
        .query_row(
            "SELECT c.user_id, c.username, u.display_name, c.role, c.disabled_at, c.created_at
             FROM credentials c
             JOIN users u ON u.id = c.user_id
             WHERE c.user_id = ?1",
            params![user_id],
            |row| {
                Ok(UserAccount {
                    user_id: row.get(0)?,
                    username: row.get(1)?,
                    display_name: row.get(2)?,
                    role: Role::from_str(&row.get::<_, String>(3)?)
                        .map_err(|error| sql_conversion_error(3, error))?,
                    disabled_at: row.get(4)?,
                    created_at: row.get(5)?,
                })
            },
        )
        .optional()?;
    Ok(account)
}

pub fn update_account_role(
    connection: &Connection,
    user_id: &UserId,
    new_role: Role,
) -> Result<bool> {
    let Some(existing) = credential_by_user_id(connection, user_id)? else {
        return Ok(false);
    };
    if existing.role == Role::Admin
        && existing.disabled_at.is_none()
        && new_role != Role::Admin
        && active_admin_count(connection)? <= 1
    {
        return Err(Error::InvalidValue(
            "role",
            "cannot demote the last active admin".to_owned(),
        ));
    }
    let updated = connection.execute(
        "UPDATE credentials SET role = ?2 WHERE user_id = ?1",
        params![user_id, new_role.as_str()],
    )?;
    Ok(updated > 0)
}

pub fn set_account_disabled(
    connection: &Connection,
    user_id: &UserId,
    disabled_at: Option<Timestamp>,
) -> Result<bool> {
    let Some(existing) = credential_by_user_id(connection, user_id)? else {
        return Ok(false);
    };
    if existing.role == Role::Admin
        && existing.disabled_at.is_none()
        && disabled_at.is_some()
        && active_admin_count(connection)? <= 1
    {
        return Err(Error::InvalidValue(
            "disabled",
            "cannot disable the last active admin".to_owned(),
        ));
    }
    let updated = connection.execute(
        "UPDATE credentials SET disabled_at = ?2 WHERE user_id = ?1",
        params![user_id, disabled_at],
    )?;
    if disabled_at.is_some() {
        delete_user_sessions(connection, user_id)?;
    }
    Ok(updated > 0)
}

pub fn update_password_hash(
    connection: &Connection,
    user_id: &UserId,
    password_hash: &str,
) -> Result<bool> {
    let updated = connection.execute(
        "UPDATE credentials SET password_hash = ?2 WHERE user_id = ?1",
        params![user_id, password_hash],
    )?;
    Ok(updated > 0)
}

pub fn insert_session(
    connection: &Connection,
    token_hash: &str,
    user_id: &UserId,
    created_at: Timestamp,
    expires_at: Timestamp,
) -> Result<()> {
    connection.execute(
        "INSERT INTO sessions (token_hash, user_id, created_at, expires_at)
         VALUES (?1, ?2, ?3, ?4)",
        params![token_hash, user_id, created_at, expires_at],
    )?;
    Ok(())
}

pub fn session_by_token_hash(
    connection: &Connection,
    token_hash: &str,
    now: Timestamp,
) -> Result<Option<SessionAuth>> {
    connection
        .query_row(
            "SELECT s.user_id, c.role, s.expires_at
             FROM sessions s JOIN credentials c ON c.user_id = s.user_id
             WHERE s.token_hash = ?1 AND s.expires_at > ?2 AND c.disabled_at IS NULL",
            params![token_hash, now],
            |row| {
                Ok(SessionAuth {
                    user_id: row.get(0)?,
                    role: Role::from_str(&row.get::<_, String>(1)?)
                        .map_err(|error| sql_conversion_error(1, error))?,
                    expires_at: row.get(2)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
}

pub fn delete_session(connection: &Connection, token_hash: &str) -> Result<()> {
    connection.execute(
        "DELETE FROM sessions WHERE token_hash = ?1",
        params![token_hash],
    )?;
    Ok(())
}

pub fn delete_user_sessions(connection: &Connection, user_id: &UserId) -> Result<usize> {
    let deleted =
        connection.execute("DELETE FROM sessions WHERE user_id = ?1", params![user_id])?;
    Ok(deleted)
}

/// Revokes every session of `user_id` except the one identified by
/// `keep_token_hash`, so a password change can sign out other devices without
/// signing out the caller.
pub fn delete_user_sessions_except(
    connection: &Connection,
    user_id: &UserId,
    keep_token_hash: &str,
) -> Result<usize> {
    let deleted = connection.execute(
        "DELETE FROM sessions WHERE user_id = ?1 AND token_hash <> ?2",
        params![user_id, keep_token_hash],
    )?;
    Ok(deleted)
}

pub fn delete_expired_sessions(connection: &Connection, now: Timestamp) -> Result<()> {
    connection.execute("DELETE FROM sessions WHERE expires_at <= ?1", params![now])?;
    Ok(())
}

/// `app_settings` key prefix for one account's outstanding reset link.
///
/// A reset link is short-lived and single-use, so it rides in the existing
/// key-value settings table instead of a table of its own: one row per account,
/// replaced by the next generation and deleted the moment it is spent.
const PASSWORD_RESET_SETTING_PREFIX: &str = "password_reset:";

fn password_reset_setting_key(user_id: &UserId) -> String {
    format!("{PASSWORD_RESET_SETTING_PREFIX}{user_id}")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StoredPasswordReset {
    user_id: UserId,
    token_hash: String,
    expires_at: Timestamp,
}

/// Stores (or replaces) the one outstanding reset link of an account. Only the
/// token hash is kept, exactly like a session.
pub fn set_password_reset_token(
    connection: &Connection,
    user_id: &UserId,
    token_hash: &str,
    expires_at: Timestamp,
) -> Result<()> {
    let stored = StoredPasswordReset {
        user_id: user_id.clone(),
        token_hash: token_hash.to_owned(),
        expires_at,
    };
    set_setting(
        connection,
        &password_reset_setting_key(user_id),
        &serde_json::to_string(&stored)?,
    )
}

/// Withdraws whatever reset link the account still holds.
pub fn delete_password_reset_token(connection: &Connection, user_id: &UserId) -> Result<()> {
    delete_setting(connection, &password_reset_setting_key(user_id))
}

fn stored_password_resets(connection: &Connection) -> Result<Vec<(String, StoredPasswordReset)>> {
    let mut statement =
        connection.prepare("SELECT key, value FROM app_settings WHERE key LIKE ?1 ORDER BY key")?;
    let rows = statement.query_map(
        params![format!("{PASSWORD_RESET_SETTING_PREFIX}%")],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )?;
    let mut resets = Vec::new();
    for row in rows {
        let (key, raw) = row?;
        // A key that no longer parses is a stale row from an older build; it
        // cannot authenticate anything, so it is skipped rather than fatal.
        if let Ok(stored) = serde_json::from_str::<StoredPasswordReset>(&raw) {
            resets.push((key, stored));
        }
    }
    Ok(resets)
}

/// Drops reset links whose deadline has passed. Callers run it before storing a
/// new link so abandoned requests cannot accumulate rows.
pub fn prune_expired_password_resets(connection: &Connection, now: Timestamp) -> Result<usize> {
    let mut dropped: usize = 0;
    for (key, stored) in stored_password_resets(connection)? {
        if stored.expires_at <= now {
            delete_setting(connection, &key)?;
            dropped += 1;
        }
    }
    Ok(dropped)
}

/// Spends a reset link: rewrites the password and revokes every session of the
/// account in one transaction. Returns `None` when the token is unknown, was
/// already used, or has expired, so a link can never apply twice.
pub fn consume_password_reset(
    connection: &mut Connection,
    token_hash: &str,
    now: Timestamp,
    password_hash: &str,
) -> Result<Option<UserId>> {
    let transaction = connection.transaction()?;
    let matched = {
        let mut statement = transaction
            .prepare("SELECT key, value FROM app_settings WHERE key LIKE ?1 ORDER BY key")?;
        let rows = statement.query_map(
            params![format!("{PASSWORD_RESET_SETTING_PREFIX}%")],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )?;
        let mut matched: Option<(String, UserId)> = None;
        for row in rows {
            let (key, raw) = row?;
            let Ok(stored) = serde_json::from_str::<StoredPasswordReset>(&raw) else {
                continue;
            };
            if stored.token_hash == token_hash && stored.expires_at > now {
                matched = Some((key, stored.user_id));
                break;
            }
        }
        matched
    };
    let Some((key, user_id)) = matched else {
        return Ok(None);
    };
    update_password_hash(&transaction, &user_id, password_hash)?;
    delete_setting(&transaction, &key)?;
    delete_user_sessions(&transaction, &user_id)?;
    transaction.commit()?;
    Ok(Some(user_id))
}

pub struct NewInvite<'a> {
    pub code_hash: &'a str,
    pub role: Role,
    pub note: Option<&'a str>,
    pub created_by: &'a UserId,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
}

pub fn insert_invite(
    connection: &Connection,
    code_hash: &str,
    created_by: &UserId,
    created_at: Timestamp,
    expires_at: Timestamp,
) -> Result<()> {
    insert_invite_with_role(
        connection,
        &NewInvite {
            code_hash,
            role: Role::User,
            note: None,
            created_by,
            created_at,
            expires_at,
        },
    )?;
    Ok(())
}

pub fn insert_invite_with_role(
    connection: &Connection,
    invite: &NewInvite<'_>,
) -> Result<InviteSummary> {
    if invite.role == Role::Admin {
        return Err(Error::InvalidValue(
            "role",
            "invites cannot grant admin role".to_owned(),
        ));
    }
    let id = Uuid::now_v7().to_string();
    let note = invite
        .note
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    connection.execute(
        "INSERT INTO invites (code_hash, id, role, note, created_by, created_at, expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            invite.code_hash,
            id,
            invite.role.as_str(),
            note,
            invite.created_by,
            invite.created_at,
            invite.expires_at,
        ],
    )?;
    Ok(InviteSummary {
        id,
        role: invite.role,
        note,
        created_by: invite.created_by.clone(),
        created_at: invite.created_at,
        expires_at: invite.expires_at,
    })
}

pub fn list_invites(connection: &Connection, now: Timestamp) -> Result<Vec<InviteSummary>> {
    let mut statement = connection.prepare(
        "SELECT id, role, note, created_by, created_at, expires_at
         FROM invites
         WHERE expires_at > ?1
         ORDER BY created_at DESC",
    )?;
    let rows = statement.query_map(params![now], |row| {
        Ok(InviteSummary {
            id: row.get(0)?,
            role: Role::from_str(&row.get::<_, String>(1)?)
                .map_err(|error| sql_conversion_error(1, error))?,
            note: row.get(2)?,
            created_by: row.get(3)?,
            created_at: row.get(4)?,
            expires_at: row.get(5)?,
        })
    })?;
    rows.collect::<std::result::Result<Vec<_>, rusqlite::Error>>()
        .map_err(Into::into)
}

pub fn delete_invite_by_id(connection: &Connection, invite_id: &str) -> Result<bool> {
    let deleted = connection.execute("DELETE FROM invites WHERE id = ?1", params![invite_id])?;
    Ok(deleted > 0)
}

/// Consumes a valid invite in one transaction so a code can never be used twice.
pub fn consume_invite(
    connection: &mut Connection,
    code_hash: &str,
    now: Timestamp,
) -> Result<Option<UserId>> {
    let transaction = connection.transaction()?;
    let created_by: Option<UserId> = transaction
        .query_row(
            "SELECT created_by FROM invites WHERE code_hash = ?1 AND expires_at > ?2",
            params![code_hash, now],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(created_by) = created_by {
        transaction.execute(
            "DELETE FROM invites WHERE code_hash = ?1",
            params![code_hash],
        )?;
        transaction.commit()?;
        Ok(Some(created_by))
    } else {
        Ok(None)
    }
}

/// Consumes a valid invite and creates the account with the invite's role in
/// one transaction so a failed registration cannot burn a one-time code.
pub fn register_with_invite(
    connection: &mut Connection,
    code_hash: &str,
    now: Timestamp,
    username: &str,
    password_hash: &str,
) -> Result<Option<UserId>> {
    let transaction = connection.transaction()?;
    let invite: Option<Role> = transaction
        .query_row(
            "SELECT role FROM invites WHERE code_hash = ?1 AND expires_at > ?2",
            params![code_hash, now],
            |row| {
                Role::from_str(&row.get::<_, String>(0)?)
                    .map_err(|error| sql_conversion_error(0, error))
            },
        )
        .optional()?;
    let Some(role) = invite else {
        return Ok(None);
    };
    if credential_by_username(&transaction, username)?.is_some() {
        return Err(Error::InvalidValue(
            "username",
            "username is already taken".to_owned(),
        ));
    }
    let user_id = create_user(&transaction, username, now)?;
    insert_credential(&transaction, &user_id, username, password_hash, role, now)?;
    transaction.execute(
        "DELETE FROM invites WHERE code_hash = ?1",
        params![code_hash],
    )?;
    transaction.commit()?;
    Ok(Some(user_id))
}

pub struct NewAgentToken<'a> {
    pub id: &'a str,
    pub user_id: &'a UserId,
    pub name: &'a str,
    pub token_hash: &'a str,
    pub permissions: BTreeSet<AgentPermission>,
    pub created_at: Timestamp,
}

pub fn insert_agent_token(
    connection: &Connection,
    token: &NewAgentToken<'_>,
) -> Result<AgentTokenRecord> {
    let permissions_json = encode_permissions(&token.permissions)?;
    connection.execute(
        "INSERT INTO agent_tokens (
             id, user_id, name, token_hash, permissions_json, created_at, last_used_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL)",
        params![
            token.id,
            token.user_id,
            token.name,
            token.token_hash,
            permissions_json,
            token.created_at,
        ],
    )?;
    Ok(AgentTokenRecord {
        id: token.id.to_owned(),
        user_id: token.user_id.clone(),
        name: token.name.to_owned(),
        permissions: token.permissions.clone(),
        created_at: token.created_at,
        last_used_at: None,
    })
}

fn map_agent_token_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AgentTokenRecord> {
    let permissions_json: String = row.get(3)?;
    Ok(AgentTokenRecord {
        id: row.get(0)?,
        user_id: row.get(1)?,
        name: row.get(2)?,
        permissions: decode_permissions(&permissions_json, 3)?,
        created_at: row.get(4)?,
        last_used_at: row.get(5)?,
    })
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

/// Migrates any legacy `agent_token_hashes` JSON stored in `app_settings` into
/// the `agent_tokens` table, attributing them to the first admin account.
pub fn migrate_legacy_agent_tokens_setting(connection: &Connection) -> Result<()> {
    const SETTING_KEY: &str = "agent_token_hashes";
    let Some(raw) = get_setting(connection, SETTING_KEY)? else {
        return Ok(());
    };
    let owner_id: Option<String> = connection
        .query_row(
            "SELECT user_id FROM credentials WHERE role = 'admin' ORDER BY created_at LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?
        .or(connection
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
        connection.execute(
            "INSERT OR IGNORE INTO agent_tokens (
                 id, user_id, name, token_hash, permissions_json, created_at, last_used_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL)",
            params![
                id,
                owner_id,
                name,
                hash,
                serde_json::to_string(&AgentPermission::default_set())?,
                created_at
            ],
        )?;
    }
    delete_setting(connection, SETTING_KEY)?;
    Ok(())
}

pub fn list_agent_tokens_for_user(
    connection: &Connection,
    user_id: &UserId,
) -> Result<Vec<AgentTokenRecord>> {
    migrate_legacy_agent_tokens_setting(connection)?;
    let mut statement = connection.prepare(
        "SELECT id, user_id, name, permissions_json, created_at, last_used_at
         FROM agent_tokens
         WHERE user_id = ?1
         ORDER BY created_at, id",
    )?;
    let rows = statement.query_map(params![user_id], map_agent_token_row)?;
    rows.collect::<std::result::Result<Vec<_>, rusqlite::Error>>()
        .map_err(Into::into)
}

pub fn list_all_agent_tokens(connection: &Connection) -> Result<Vec<AgentTokenRecord>> {
    migrate_legacy_agent_tokens_setting(connection)?;
    let mut statement = connection.prepare(
        "SELECT id, user_id, name, permissions_json, created_at, last_used_at
         FROM agent_tokens
         ORDER BY created_at, id",
    )?;
    let rows = statement.query_map([], map_agent_token_row)?;
    rows.collect::<std::result::Result<Vec<_>, rusqlite::Error>>()
        .map_err(Into::into)
}

pub fn get_agent_token_by_id(
    connection: &Connection,
    id: &str,
) -> Result<Option<AgentTokenRecord>> {
    migrate_legacy_agent_tokens_setting(connection)?;
    connection
        .query_row(
            "SELECT id, user_id, name, permissions_json, created_at, last_used_at
             FROM agent_tokens
             WHERE id = ?1",
            params![id],
            map_agent_token_row,
        )
        .optional()
        .map_err(Into::into)
}

/// Resolves an agent token hash only when its owning user account is not disabled.
pub fn resolve_agent_token_by_hash(
    connection: &Connection,
    token_hash: &str,
) -> Result<Option<AgentTokenRecord>> {
    migrate_legacy_agent_tokens_setting(connection)?;
    connection
        .query_row(
            "SELECT t.id, t.user_id, t.name, t.permissions_json, t.created_at, t.last_used_at
             FROM agent_tokens t
             LEFT JOIN credentials c ON c.user_id = t.user_id
             WHERE t.token_hash = ?1 AND (c.user_id IS NULL OR c.disabled_at IS NULL)",
            params![token_hash],
            map_agent_token_row,
        )
        .optional()
        .map_err(Into::into)
}

pub fn touch_agent_token_last_used(
    connection: &Connection,
    id: &str,
    now: Timestamp,
) -> Result<()> {
    connection.execute(
        "UPDATE agent_tokens SET last_used_at = ?2 WHERE id = ?1",
        params![id, now],
    )?;
    Ok(())
}

pub fn delete_agent_token_by_id(
    connection: &Connection,
    id: &str,
    owner_user_id: Option<&UserId>,
) -> Result<bool> {
    migrate_legacy_agent_tokens_setting(connection)?;
    let deleted = match owner_user_id {
        Some(user_id) => connection.execute(
            "DELETE FROM agent_tokens WHERE id = ?1 AND user_id = ?2",
            params![id, user_id],
        )?,
        None => connection.execute("DELETE FROM agent_tokens WHERE id = ?1", params![id])?,
    };
    Ok(deleted > 0)
}

pub fn delete_agent_token_by_hash(
    connection: &Connection,
    token_hash: &str,
    owner_user_id: Option<&UserId>,
) -> Result<bool> {
    migrate_legacy_agent_tokens_setting(connection)?;
    let deleted = match owner_user_id {
        Some(user_id) => connection.execute(
            "DELETE FROM agent_tokens WHERE token_hash = ?1 AND user_id = ?2",
            params![token_hash, user_id],
        )?,
        None => connection.execute(
            "DELETE FROM agent_tokens WHERE token_hash = ?1",
            params![token_hash],
        )?,
    };
    Ok(deleted > 0)
}

pub struct AgentTokenUpdate<'a> {
    pub name: Option<&'a str>,
    pub permissions: Option<&'a BTreeSet<AgentPermission>>,
}

/// Updates the mutable fields of one token without changing its secret.
pub fn update_agent_token(
    connection: &mut Connection,
    id: &str,
    update: AgentTokenUpdate<'_>,
) -> Result<Option<AgentTokenRecord>> {
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let Some(existing) = get_agent_token_by_id(&transaction, id)? else {
        return Ok(None);
    };
    let name = update.name.unwrap_or(&existing.name).to_owned();
    let permissions = update
        .permissions
        .cloned()
        .unwrap_or_else(|| existing.permissions.clone());
    transaction.execute(
        "UPDATE agent_tokens
         SET name = ?2, permissions_json = ?3
         WHERE id = ?1",
        params![id, name, encode_permissions(&permissions)?],
    )?;
    let updated = get_agent_token_by_id(&transaction, id)?;
    transaction.commit()?;
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Database;

    #[test]
    fn invite_is_single_use_and_sessions_expire() {
        let mut database = Database::open_in_memory().unwrap();
        let connection = database.connection_mut();
        let now = Timestamp::now();
        let owner = create_user(connection, "owner", now).unwrap();
        insert_credential(connection, &owner, "owner", "hash", Role::Admin, now).unwrap();
        insert_invite(connection, "hash", &owner, now, now.plus_days(1.0)).unwrap();
        assert_eq!(
            consume_invite(connection, "hash", now).unwrap(),
            Some(owner.clone())
        );
        assert_eq!(consume_invite(connection, "hash", now).unwrap(), None);

        insert_session(connection, "session", &owner, now, now.plus_days(1.0)).unwrap();
        assert!(
            session_by_token_hash(connection, "session", now)
                .unwrap()
                .is_some()
        );
        delete_expired_sessions(connection, now.plus_days(2.0)).unwrap();
        assert!(
            session_by_token_hash(connection, "session", now.plus_days(2.0))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn session_revocation_can_keep_the_calling_session() {
        let database = Database::open_in_memory().unwrap();
        let now = Timestamp::now();
        let alice = create_user(database.connection(), "alice", now).unwrap();
        insert_credential(
            database.connection(),
            &alice,
            "alice",
            "hash",
            Role::User,
            now,
        )
        .unwrap();
        let bob = create_user(database.connection(), "bob", now).unwrap();
        insert_credential(database.connection(), &bob, "bob", "hash", Role::User, now).unwrap();
        for (token, user) in [("keep", &alice), ("revoke", &alice), ("bob-session", &bob)] {
            insert_session(database.connection(), token, user, now, now.plus_days(1.0)).unwrap();
        }

        let revoked = delete_user_sessions_except(database.connection(), &alice, "keep").unwrap();
        assert_eq!(revoked, 1);
        assert!(
            session_by_token_hash(database.connection(), "keep", now)
                .unwrap()
                .is_some()
        );
        assert!(
            session_by_token_hash(database.connection(), "revoke", now)
                .unwrap()
                .is_none()
        );
        // Sessions of other accounts are untouched.
        assert!(
            session_by_token_hash(database.connection(), "bob-session", now)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn invite_applies_role_on_registration() {
        let mut database = Database::open_in_memory().unwrap();
        let now = Timestamp::now();
        let owner = create_user(database.connection(), "owner", now).unwrap();
        insert_credential(
            database.connection(),
            &owner,
            "owner",
            "hash",
            Role::Admin,
            now,
        )
        .unwrap();

        let invite = insert_invite_with_role(
            database.connection(),
            &NewInvite {
                code_hash: "invite-hash-1",
                role: Role::Contributor,
                note: Some("Anatomy study group"),
                created_by: &owner,
                created_at: now,
                expires_at: now.plus_days(1.0),
            },
        )
        .unwrap();
        assert_eq!(invite.role, Role::Contributor);
        assert_eq!(list_invites(database.connection(), now).unwrap().len(), 1);

        let user_id = register_with_invite(
            database.connection_mut(),
            "invite-hash-1",
            now,
            "alice",
            "pw-hash",
        )
        .unwrap()
        .expect("registered user");

        let account = get_account(database.connection(), &user_id)
            .unwrap()
            .expect("account");
        assert_eq!(account.role, Role::Contributor);
    }

    #[test]
    fn cannot_demote_or_disable_last_admin_and_disable_invalidates_sessions_and_tokens() {
        let database = Database::open_in_memory().unwrap();
        let now = Timestamp::now();
        let owner = create_user(database.connection(), "owner", now).unwrap();
        insert_credential(
            database.connection(),
            &owner,
            "owner",
            "hash",
            Role::Admin,
            now,
        )
        .unwrap();
        assert!(update_account_role(database.connection(), &owner, Role::User).is_err());
        assert!(set_account_disabled(database.connection(), &owner, Some(now)).is_err());

        let member = create_user(database.connection(), "bob", now).unwrap();
        insert_credential(
            database.connection(),
            &member,
            "bob",
            "hash",
            Role::Contributor,
            now,
        )
        .unwrap();
        insert_session(
            database.connection(),
            "bob-sess",
            &member,
            now,
            now.plus_days(1.0),
        )
        .unwrap();
        insert_agent_token(
            database.connection(),
            &NewAgentToken {
                id: "tok-1",
                user_id: &member,
                name: "bob-mcp",
                token_hash: "hash-bob",
                permissions: AgentPermission::default_set(),
                created_at: now,
            },
        )
        .unwrap();

        assert!(
            resolve_agent_token_by_hash(database.connection(), "hash-bob")
                .unwrap()
                .is_some()
        );
        set_account_disabled(database.connection(), &member, Some(now)).unwrap();
        assert!(
            session_by_token_hash(database.connection(), "bob-sess", now)
                .unwrap()
                .is_none()
        );
        assert!(
            resolve_agent_token_by_hash(database.connection(), "hash-bob")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn permission_sets_require_read_and_publish_implies_write() {
        let without_read: BTreeSet<_> = [AgentPermission::Write].into();
        assert!(validate_permissions(&without_read).is_err());
        let publish_only: BTreeSet<_> = [AgentPermission::Read, AgentPermission::Publish].into();
        assert!(validate_permissions(&publish_only).is_err());
        let valid: BTreeSet<_> = [
            AgentPermission::Read,
            AgentPermission::Write,
            AgentPermission::Publish,
        ]
        .into();
        assert!(validate_permissions(&valid).is_ok());
        assert_eq!(
            AgentTokenScope::from_permissions(&valid),
            AgentTokenScope::Propose
        );
        let read_only = AgentPermission::for_scope(AgentTokenScope::ReadOnly);
        assert_eq!(
            read_only,
            [AgentPermission::Read, AgentPermission::Study].into()
        );
    }

    #[test]
    fn token_update_changes_only_supplied_fields() {
        let mut database = Database::open_in_memory().unwrap();
        let now = Timestamp::now();
        let owner = create_user(database.connection(), "owner", now).unwrap();
        insert_credential(
            database.connection(),
            &owner,
            "owner",
            "hash",
            Role::Admin,
            now,
        )
        .unwrap();
        insert_agent_token(
            database.connection(),
            &NewAgentToken {
                id: "tok-update",
                user_id: &owner,
                name: "original",
                token_hash: "hash-update",
                permissions: AgentPermission::default_set(),
                created_at: now,
            },
        )
        .unwrap();

        let renamed = update_agent_token(
            database.connection_mut(),
            "tok-update",
            AgentTokenUpdate {
                name: Some("renamed"),
                permissions: None,
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(renamed.name, "renamed");
        assert_eq!(renamed.permissions, AgentPermission::default_set());

        let narrowed: BTreeSet<AgentPermission> = [AgentPermission::Read, AgentPermission::Study]
            .into_iter()
            .collect();
        let repermissioned = update_agent_token(
            database.connection_mut(),
            "tok-update",
            AgentTokenUpdate {
                name: None,
                permissions: Some(&narrowed),
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(repermissioned.name, "renamed");
        assert_eq!(
            repermissioned.permissions,
            [AgentPermission::Read, AgentPermission::Study].into()
        );
    }

    #[test]
    fn password_reset_is_single_use_and_revokes_every_session() {
        let mut database = Database::open_in_memory().unwrap();
        let now = Timestamp::now();
        let alice = create_user(database.connection(), "alice", now).unwrap();
        insert_credential(
            database.connection(),
            &alice,
            "alice",
            "old-hash",
            Role::User,
            now,
        )
        .unwrap();
        for token in ["phone", "laptop"] {
            insert_session(
                database.connection(),
                token,
                &alice,
                now,
                now.plus_days(1.0),
            )
            .unwrap();
        }

        set_password_reset_token(
            database.connection(),
            &alice,
            "reset-hash",
            now.plus_days(1.0),
        )
        .unwrap();
        let consumed =
            consume_password_reset(database.connection_mut(), "reset-hash", now, "new-hash")
                .unwrap();
        assert_eq!(consumed, Some(alice.clone()));
        assert_eq!(
            credential_by_user_id(database.connection(), &alice)
                .unwrap()
                .expect("credential")
                .password_hash,
            "new-hash"
        );
        for token in ["phone", "laptop"] {
            assert!(
                session_by_token_hash(database.connection(), token, now)
                    .unwrap()
                    .is_none(),
                "every session must be revoked by a reset"
            );
        }
        // The same link cannot be spent twice, and another attempt changes no
        // password.
        assert_eq!(
            consume_password_reset(database.connection_mut(), "reset-hash", now, "other-hash")
                .unwrap(),
            None
        );
        assert_eq!(
            credential_by_user_id(database.connection(), &alice)
                .unwrap()
                .expect("credential")
                .password_hash,
            "new-hash"
        );
    }

    #[test]
    fn expired_password_reset_is_rejected_and_pruned() {
        let mut database = Database::open_in_memory().unwrap();
        let now = Timestamp::now();
        let bob = create_user(database.connection(), "bob", now).unwrap();
        insert_credential(
            database.connection(),
            &bob,
            "bob",
            "old-hash",
            Role::User,
            now,
        )
        .unwrap();
        set_password_reset_token(
            database.connection(),
            &bob,
            "stale-hash",
            now.plus_days(-0.01),
        )
        .unwrap();

        assert_eq!(
            consume_password_reset(database.connection_mut(), "stale-hash", now, "new-hash")
                .unwrap(),
            None
        );
        assert_eq!(
            credential_by_user_id(database.connection(), &bob)
                .unwrap()
                .expect("credential")
                .password_hash,
            "old-hash"
        );
        assert_eq!(
            prune_expired_password_resets(database.connection(), now).unwrap(),
            1
        );
        assert_eq!(
            prune_expired_password_resets(database.connection(), now).unwrap(),
            0
        );
    }

    #[test]
    fn a_new_reset_link_replaces_the_previous_one() {
        let mut database = Database::open_in_memory().unwrap();
        let now = Timestamp::now();
        let carol = create_user(database.connection(), "carol", now).unwrap();
        insert_credential(
            database.connection(),
            &carol,
            "carol",
            "old-hash",
            Role::User,
            now,
        )
        .unwrap();
        set_password_reset_token(database.connection(), &carol, "first", now.plus_days(1.0))
            .unwrap();
        set_password_reset_token(database.connection(), &carol, "second", now.plus_days(1.0))
            .unwrap();

        assert_eq!(
            consume_password_reset(database.connection_mut(), "first", now, "first-hash").unwrap(),
            None,
            "the superseded link must not work"
        );
        assert_eq!(
            consume_password_reset(database.connection_mut(), "second", now, "second-hash")
                .unwrap(),
            Some(carol)
        );
    }
}
