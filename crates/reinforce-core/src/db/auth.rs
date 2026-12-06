use std::collections::BTreeSet;
use std::str::FromStr;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::User;
use crate::db::study::insert_user;
use crate::db::subject_groups::get_subject_group;
use crate::primitives::{Error, Result, SubjectGroupId, UserId};
use crate::timestamp::Timestamp;

/// Global role ordered from lowest to highest privilege.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    None,
    Member,
    Contributor,
    Reviewer,
    Owner,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Member => "member",
            Self::Contributor => "contributor",
            Self::Reviewer => "reviewer",
            Self::Owner => "owner",
        }
    }
}

impl FromStr for Role {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "none" => Ok(Self::None),
            "member" => Ok(Self::Member),
            "contributor" => Ok(Self::Contributor),
            "reviewer" => Ok(Self::Reviewer),
            "owner" => Ok(Self::Owner),
            _ => Err(Error::InvalidValue("role", value.to_owned())),
        }
    }
}

/// Role that can be granted on a specific subject group or subject.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopeRole {
    Member,
    Contributor,
    Reviewer,
}

impl ScopeRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Member => "member",
            Self::Contributor => "contributor",
            Self::Reviewer => "reviewer",
        }
    }

    pub fn into_role(self) -> Role {
        match self {
            Self::Member => Role::Member,
            Self::Contributor => Role::Contributor,
            Self::Reviewer => Role::Reviewer,
        }
    }
}

impl FromStr for ScopeRole {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "member" => Ok(Self::Member),
            "contributor" => Ok(Self::Contributor),
            "reviewer" => Ok(Self::Reviewer),
            _ => Err(Error::InvalidValue("scope_role", value.to_owned())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopeKind {
    SubjectGroup,
    Subject,
}

impl ScopeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SubjectGroup => "subject_group",
            Self::Subject => "subject",
        }
    }
}

impl FromStr for ScopeKind {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "subject_group" => Ok(Self::SubjectGroup),
            "subject" => Ok(Self::Subject),
            _ => Err(Error::InvalidValue("scope_kind", value.to_owned())),
        }
    }
}

/// Fine-grained capability of an MCP agent token. `read` is mandatory and
/// `publish` implies `propose`; the holder's live account role is still an
/// upper bound on every request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentPermission {
    Read,
    Propose,
    Upload,
    Publish,
    Study,
    Review,
}

impl AgentPermission {
    pub const ALL: [Self; 6] = [
        Self::Read,
        Self::Propose,
        Self::Upload,
        Self::Publish,
        Self::Study,
        Self::Review,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Propose => "propose",
            Self::Upload => "upload",
            Self::Publish => "publish",
            Self::Study => "study",
            Self::Review => "review",
        }
    }

    pub fn default_set() -> BTreeSet<Self> {
        [Self::Read, Self::Propose, Self::Upload, Self::Study]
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
            "propose" => Ok(Self::Propose),
            "upload" => Ok(Self::Upload),
            "publish" => Ok(Self::Publish),
            "study" => Ok(Self::Study),
            "review" => Ok(Self::Review),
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
        if permissions.contains(&AgentPermission::Propose) {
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
        && !permissions.contains(&AgentPermission::Propose)
    {
        return Err(Error::InvalidValue(
            "permissions",
            "publish requires propose".to_owned(),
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
pub struct ScopeGrant {
    pub id: String,
    pub user_id: UserId,
    pub scope_kind: ScopeKind,
    pub scope_id: String,
    pub role: ScopeRole,
    pub granted_by: Option<UserId>,
    pub created_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteGrantSpec {
    pub scope_kind: ScopeKind,
    pub scope_id: String,
    pub role: ScopeRole,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteSummary {
    pub id: String,
    pub role: Role,
    pub grants: Vec<InviteGrantSpec>,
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
    pub grants: Vec<ScopeGrant>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentTokenRecord {
    pub id: String,
    pub user_id: UserId,
    pub name: String,
    pub permissions: BTreeSet<AgentPermission>,
    pub subject_group_id: Option<SubjectGroupId>,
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

pub fn owner_exists(connection: &Connection) -> Result<bool> {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM credentials WHERE role = 'owner' AND disabled_at IS NULL)",
            [],
            |row| row.get::<_, i64>(0),
        )
        .map(|value| value != 0)
        .map_err(Into::into)
}

fn active_owner_count(connection: &Connection) -> Result<i64> {
    connection
        .query_row(
            "SELECT COUNT(*) FROM credentials WHERE role = 'owner' AND disabled_at IS NULL",
            [],
            |row| row.get(0),
        )
        .map_err(Into::into)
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
            grants: Vec::new(),
        })
    })?;
    let mut accounts = Vec::new();
    for row in rows {
        let mut account = row?;
        account.grants = list_user_grants(connection, &account.user_id)?;
        accounts.push(account);
    }
    Ok(accounts)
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
                    grants: Vec::new(),
                })
            },
        )
        .optional()?;
    let Some(mut account) = account else {
        return Ok(None);
    };
    account.grants = list_user_grants(connection, &account.user_id)?;
    Ok(Some(account))
}

pub fn update_account_role(
    connection: &Connection,
    user_id: &UserId,
    new_role: Role,
) -> Result<bool> {
    let Some(existing) = credential_by_user_id(connection, user_id)? else {
        return Ok(false);
    };
    if existing.role == Role::Owner
        && existing.disabled_at.is_none()
        && new_role != Role::Owner
        && active_owner_count(connection)? <= 1
    {
        return Err(Error::InvalidValue(
            "role",
            "cannot demote the last active owner".to_owned(),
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
    if existing.role == Role::Owner
        && existing.disabled_at.is_none()
        && disabled_at.is_some()
        && active_owner_count(connection)? <= 1
    {
        return Err(Error::InvalidValue(
            "disabled",
            "cannot disable the last active owner".to_owned(),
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

fn validate_scope_target(
    connection: &Connection,
    scope_kind: ScopeKind,
    scope_id: &str,
) -> Result<String> {
    let trimmed = scope_id.trim();
    if trimmed.is_empty() {
        return Err(Error::InvalidValue(
            "scope_id",
            "scope_id must not be empty".to_owned(),
        ));
    }
    if scope_kind == ScopeKind::SubjectGroup {
        let group_id: SubjectGroupId = trimmed.parse()?;
        if get_subject_group(connection, &group_id)?.is_none() {
            return Err(Error::InvalidValue(
                "scope_id",
                format!("subject group {group_id} does not exist"),
            ));
        }
    }
    Ok(trimmed.to_owned())
}

pub fn list_user_grants(connection: &Connection, user_id: &UserId) -> Result<Vec<ScopeGrant>> {
    let mut statement = connection.prepare(
        "SELECT id, user_id, scope_kind, scope_id, role, granted_by, created_at
         FROM user_scope_grants
         WHERE user_id = ?1
         ORDER BY scope_kind, scope_id",
    )?;
    let rows = statement.query_map(params![user_id], |row| {
        Ok(ScopeGrant {
            id: row.get(0)?,
            user_id: row.get(1)?,
            scope_kind: ScopeKind::from_str(&row.get::<_, String>(2)?)
                .map_err(|error| sql_conversion_error(2, error))?,
            scope_id: row.get(3)?,
            role: ScopeRole::from_str(&row.get::<_, String>(4)?)
                .map_err(|error| sql_conversion_error(4, error))?,
            granted_by: row.get(5)?,
            created_at: row.get(6)?,
        })
    })?;
    rows.collect::<std::result::Result<Vec<_>, rusqlite::Error>>()
        .map_err(Into::into)
}

pub fn upsert_user_grant(
    connection: &Connection,
    user_id: &UserId,
    scope_kind: ScopeKind,
    scope_id: &str,
    role: ScopeRole,
    granted_by: Option<&UserId>,
    now: Timestamp,
) -> Result<ScopeGrant> {
    let scope_id = validate_scope_target(connection, scope_kind, scope_id)?;
    let id = Uuid::now_v7().to_string();
    connection.execute(
        "INSERT INTO user_scope_grants (id, user_id, scope_kind, scope_id, role, granted_by, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(user_id, scope_kind, scope_id)
         DO UPDATE SET role = excluded.role, granted_by = excluded.granted_by",
        params![
            id,
            user_id,
            scope_kind.as_str(),
            scope_id,
            role.as_str(),
            granted_by,
            now,
        ],
    )?;
    connection
        .query_row(
            "SELECT id, user_id, scope_kind, scope_id, role, granted_by, created_at
             FROM user_scope_grants
             WHERE user_id = ?1 AND scope_kind = ?2 AND scope_id = ?3",
            params![user_id, scope_kind.as_str(), scope_id],
            |row| {
                Ok(ScopeGrant {
                    id: row.get(0)?,
                    user_id: row.get(1)?,
                    scope_kind: ScopeKind::from_str(&row.get::<_, String>(2)?)
                        .map_err(|error| sql_conversion_error(2, error))?,
                    scope_id: row.get(3)?,
                    role: ScopeRole::from_str(&row.get::<_, String>(4)?)
                        .map_err(|error| sql_conversion_error(4, error))?,
                    granted_by: row.get(5)?,
                    created_at: row.get(6)?,
                })
            },
        )
        .map_err(Into::into)
}

pub fn delete_user_grant(connection: &Connection, grant_id: &str) -> Result<bool> {
    let deleted = connection.execute(
        "DELETE FROM user_scope_grants WHERE id = ?1",
        params![grant_id],
    )?;
    Ok(deleted > 0)
}

pub fn replace_user_grants_in_tx(
    connection: &Connection,
    user_id: &UserId,
    grants: &[InviteGrantSpec],
    granted_by: Option<&UserId>,
    now: Timestamp,
) -> Result<Vec<ScopeGrant>> {
    connection.execute(
        "DELETE FROM user_scope_grants WHERE user_id = ?1",
        params![user_id],
    )?;
    for grant in grants {
        upsert_user_grant(
            connection,
            user_id,
            grant.scope_kind,
            &grant.scope_id,
            grant.role,
            granted_by,
            now,
        )?;
    }
    list_user_grants(connection, user_id)
}

pub fn replace_user_grants(
    connection: &mut Connection,
    user_id: &UserId,
    grants: &[InviteGrantSpec],
    granted_by: Option<&UserId>,
    now: Timestamp,
) -> Result<Vec<ScopeGrant>> {
    let transaction = connection.transaction()?;
    let stored = replace_user_grants_in_tx(&transaction, user_id, grants, granted_by, now)?;
    transaction.commit()?;
    Ok(stored)
}

pub struct NewInvite<'a> {
    pub code_hash: &'a str,
    pub role: Role,
    pub grants: &'a [InviteGrantSpec],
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
    insert_invite_with_template(
        connection,
        &NewInvite {
            code_hash,
            role: Role::Member,
            grants: &[],
            note: None,
            created_by,
            created_at,
            expires_at,
        },
    )?;
    Ok(())
}

pub fn insert_invite_with_template(
    connection: &Connection,
    invite: &NewInvite<'_>,
) -> Result<InviteSummary> {
    if invite.role == Role::Owner {
        return Err(Error::InvalidValue(
            "role",
            "invites cannot grant owner role".to_owned(),
        ));
    }
    let mut normalized_grants = Vec::with_capacity(invite.grants.len());
    for grant in invite.grants {
        let scope_id = validate_scope_target(connection, grant.scope_kind, &grant.scope_id)?;
        normalized_grants.push(InviteGrantSpec {
            scope_kind: grant.scope_kind,
            scope_id,
            role: grant.role,
        });
    }
    let id = Uuid::now_v7().to_string();
    let grants_json = serde_json::to_string(&normalized_grants)?;
    let note = invite
        .note
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    connection.execute(
        "INSERT INTO invites (code_hash, id, role, grants_json, note, created_by, created_at, expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            invite.code_hash,
            id,
            invite.role.as_str(),
            grants_json,
            note,
            invite.created_by,
            invite.created_at,
            invite.expires_at,
        ],
    )?;
    Ok(InviteSummary {
        id,
        role: invite.role,
        grants: normalized_grants,
        note,
        created_by: invite.created_by.clone(),
        created_at: invite.created_at,
        expires_at: invite.expires_at,
    })
}

pub fn list_invites(connection: &Connection, now: Timestamp) -> Result<Vec<InviteSummary>> {
    let mut statement = connection.prepare(
        "SELECT id, role, grants_json, note, created_by, created_at, expires_at
         FROM invites
         WHERE expires_at > ?1
         ORDER BY created_at DESC",
    )?;
    let rows = statement.query_map(params![now], |row| {
        let grants_json: String = row.get(2)?;
        let grants: Vec<InviteGrantSpec> = serde_json::from_str(&grants_json)
            .map_err(|error| sql_conversion_error(2, Error::from(error)))?;
        Ok(InviteSummary {
            id: row.get(0)?,
            role: Role::from_str(&row.get::<_, String>(1)?)
                .map_err(|error| sql_conversion_error(1, error))?,
            grants,
            note: row.get(3)?,
            created_by: row.get(4)?,
            created_at: row.get(5)?,
            expires_at: row.get(6)?,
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

/// Consumes a valid invite, creates the account with the invite's base role,
/// and applies any templated scope grants in one transaction so a failed
/// registration cannot burn a one-time code.
pub fn register_with_invite(
    connection: &mut Connection,
    code_hash: &str,
    now: Timestamp,
    username: &str,
    password_hash: &str,
) -> Result<Option<UserId>> {
    let transaction = connection.transaction()?;
    let invite: Option<(Role, String, UserId)> = transaction
        .query_row(
            "SELECT role, grants_json, created_by
             FROM invites
             WHERE code_hash = ?1 AND expires_at > ?2",
            params![code_hash, now],
            |row| {
                let role = Role::from_str(&row.get::<_, String>(0)?)
                    .map_err(|error| sql_conversion_error(0, error))?;
                Ok((role, row.get(1)?, row.get(2)?))
            },
        )
        .optional()?;
    let Some((role, grants_json, created_by)) = invite else {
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
    let grants: Vec<InviteGrantSpec> = serde_json::from_str(&grants_json)?;
    for grant in grants {
        // Ignore stale subject_group references if the group was deleted after
        // the invite was issued, while still applying all valid grants.
        if grant.scope_kind == ScopeKind::SubjectGroup {
            let Ok(group_id) = grant.scope_id.parse::<SubjectGroupId>() else {
                continue;
            };
            if get_subject_group(&transaction, &group_id)?.is_none() {
                continue;
            }
        }
        upsert_user_grant(
            &transaction,
            &user_id,
            grant.scope_kind,
            &grant.scope_id,
            grant.role,
            Some(&created_by),
            now,
        )?;
    }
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
    pub subject_group_id: Option<&'a SubjectGroupId>,
    pub created_at: Timestamp,
}

pub fn insert_agent_token(
    connection: &Connection,
    token: &NewAgentToken<'_>,
) -> Result<AgentTokenRecord> {
    if let Some(group_id) = token.subject_group_id
        && get_subject_group(connection, group_id)?.is_none()
    {
        return Err(Error::InvalidValue(
            "subject_group_id",
            format!("subject group {group_id} does not exist"),
        ));
    }
    let permissions_json = encode_permissions(&token.permissions)?;
    connection.execute(
        "INSERT INTO agent_tokens (
             id, user_id, name, token_hash, permissions_json, subject_group_id, created_at, last_used_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL)",
        params![
            token.id,
            token.user_id,
            token.name,
            token.token_hash,
            permissions_json,
            token.subject_group_id,
            token.created_at,
        ],
    )?;
    Ok(AgentTokenRecord {
        id: token.id.to_owned(),
        user_id: token.user_id.clone(),
        name: token.name.to_owned(),
        permissions: token.permissions.clone(),
        subject_group_id: token.subject_group_id.cloned(),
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
        subject_group_id: row.get(4)?,
        created_at: row.get(5)?,
        last_used_at: row.get(6)?,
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
/// the `agent_tokens` table, attributing them to the owner account.
pub fn migrate_legacy_agent_tokens_setting(connection: &Connection) -> Result<()> {
    const SETTING_KEY: &str = "agent_token_hashes";
    let Some(raw) = get_setting(connection, SETTING_KEY)? else {
        return Ok(());
    };
    let owner_id: Option<String> = connection
        .query_row(
            "SELECT user_id FROM credentials WHERE role = 'owner' ORDER BY created_at LIMIT 1",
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
                 id, user_id, name, token_hash, permissions_json, subject_group_id, created_at, last_used_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, NULL)",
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
        "SELECT id, user_id, name, permissions_json, subject_group_id, created_at, last_used_at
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
        "SELECT id, user_id, name, permissions_json, subject_group_id, created_at, last_used_at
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
            "SELECT id, user_id, name, permissions_json, subject_group_id, created_at, last_used_at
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
            "SELECT t.id, t.user_id, t.name, t.permissions_json, t.subject_group_id, t.created_at, t.last_used_at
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
    /// `None` keeps the current group; `Some(None)` clears it.
    pub subject_group_id: Option<Option<&'a SubjectGroupId>>,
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
    let subject_group_id = match update.subject_group_id {
        None => existing.subject_group_id,
        Some(group) => group.cloned(),
    };
    if let Some(group_id) = &subject_group_id
        && get_subject_group(&transaction, group_id)?.is_none()
    {
        return Err(Error::InvalidValue(
            "subject_group_id",
            format!("subject group {group_id} does not exist"),
        ));
    }
    transaction.execute(
        "UPDATE agent_tokens
         SET name = ?2, permissions_json = ?3, subject_group_id = ?4
         WHERE id = ?1",
        params![
            id,
            name,
            encode_permissions(&permissions)?,
            subject_group_id,
        ],
    )?;
    let updated = get_agent_token_by_id(&transaction, id)?;
    transaction.commit()?;
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Database;
    use crate::subject_groups_store::create_subject_group;

    #[test]
    fn invite_is_single_use_and_sessions_expire() {
        let mut database = Database::open_in_memory().unwrap();
        let connection = database.connection_mut();
        let now = Timestamp::now();
        let owner = create_user(connection, "owner", now).unwrap();
        insert_credential(connection, &owner, "owner", "hash", Role::Owner, now).unwrap();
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
            Role::Member,
            now,
        )
        .unwrap();
        let bob = create_user(database.connection(), "bob", now).unwrap();
        insert_credential(
            database.connection(),
            &bob,
            "bob",
            "hash",
            Role::Member,
            now,
        )
        .unwrap();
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
    fn invite_template_applies_role_and_scope_grants_on_registration() {
        let mut database = Database::open_in_memory().unwrap();
        let now = Timestamp::now();
        let owner = create_user(database.connection(), "owner", now).unwrap();
        insert_credential(
            database.connection(),
            &owner,
            "owner",
            "hash",
            Role::Owner,
            now,
        )
        .unwrap();
        let group = create_subject_group(
            database.connection(),
            None,
            "Anatomy",
            &["anatomy".to_owned()],
            0,
            now,
        )
        .unwrap();

        let invite = insert_invite_with_template(
            database.connection(),
            &NewInvite {
                code_hash: "invite-hash-1",
                role: Role::None,
                grants: &[InviteGrantSpec {
                    scope_kind: ScopeKind::SubjectGroup,
                    scope_id: group.id.as_str(),
                    role: ScopeRole::Contributor,
                }],
                note: Some("Anatomy study group"),
                created_by: &owner,
                created_at: now,
                expires_at: now.plus_days(1.0),
            },
        )
        .unwrap();
        assert_eq!(invite.role, Role::None);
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
        assert_eq!(account.role, Role::None);
        assert_eq!(account.grants.len(), 1);
        assert_eq!(account.grants[0].scope_kind, ScopeKind::SubjectGroup);
        assert_eq!(account.grants[0].scope_id, group.id.as_str());
        assert_eq!(account.grants[0].role, ScopeRole::Contributor);
    }

    #[test]
    fn cannot_demote_or_disable_last_owner_and_disable_invalidates_sessions_and_tokens() {
        let database = Database::open_in_memory().unwrap();
        let now = Timestamp::now();
        let owner = create_user(database.connection(), "owner", now).unwrap();
        insert_credential(
            database.connection(),
            &owner,
            "owner",
            "hash",
            Role::Owner,
            now,
        )
        .unwrap();
        assert!(update_account_role(database.connection(), &owner, Role::Member).is_err());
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
                token_hash: "tok-hash-1",
                permissions: AgentPermission::default_set(),
                subject_group_id: None,
                created_at: now,
            },
        )
        .unwrap();

        assert!(
            resolve_agent_token_by_hash(database.connection(), "tok-hash-1")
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
            resolve_agent_token_by_hash(database.connection(), "tok-hash-1")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn permission_sets_require_read_and_publish_implies_propose() {
        let without_read: BTreeSet<_> = [AgentPermission::Propose].into();
        assert!(validate_permissions(&without_read).is_err());
        let publish_only: BTreeSet<_> = [AgentPermission::Read, AgentPermission::Publish].into();
        assert!(validate_permissions(&publish_only).is_err());
        let valid: BTreeSet<_> = [
            AgentPermission::Read,
            AgentPermission::Propose,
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
            Role::Owner,
            now,
        )
        .unwrap();
        let group = create_subject_group(
            database.connection(),
            None,
            "Science",
            &["physics".to_owned()],
            0,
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
                subject_group_id: Some(&group.id),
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
                subject_group_id: None,
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(renamed.name, "renamed");
        assert_eq!(renamed.permissions, AgentPermission::default_set());
        assert_eq!(renamed.subject_group_id.as_ref(), Some(&group.id));

        let cleared = update_agent_token(
            database.connection_mut(),
            "tok-update",
            AgentTokenUpdate {
                name: None,
                permissions: None,
                subject_group_id: Some(None),
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(cleared.name, "renamed");
        assert!(cleared.subject_group_id.is_none());
    }
}
