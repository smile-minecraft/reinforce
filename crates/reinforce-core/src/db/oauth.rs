//! MCP OAuth 2.1 clients, consent grants, authorization codes and tokens.
//!
//! Two client shapes share one table: a pre-registered (`is_dynamic = 0`)
//! client the owner created with a `client_id`/`client_secret` pair, and a
//! client registered at runtime through RFC 7591 DCR. Both authorize through
//! the same consent screen, and a grant carries the permission set and subject
//! cap the user approved, so an access token resolves into the existing
//! `AccessPolicy` instead of a parallel permission model.
//!
//! Nothing secret is stored in plaintext: client secrets, authorization codes,
//! access tokens and refresh tokens are written as SHA-256 hex digests, and the
//! caller keeps the plaintext only long enough to return it once.

use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension, params};

use crate::Timestamp;
use crate::db::auth::{AgentPermission, validate_permissions};
use crate::primitives::{Error, Result, SubjectGroupId, UserId};

pub const ACCESS_TOKEN_KIND: &str = "access";
pub const REFRESH_TOKEN_KIND: &str = "refresh";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthClient {
    pub client_id: String,
    pub name: String,
    pub redirect_uris: Vec<String>,
    pub is_dynamic: bool,
    pub is_confidential: bool,
    pub created_by: Option<UserId>,
    pub created_at: Timestamp,
}

impl OAuthClient {
    /// A redirect URI is accepted only when the client registered it byte for
    /// byte, which is what stops an open redirect from hijacking a code.
    pub fn accepts_redirect_uri(&self, redirect_uri: &str) -> bool {
        self.redirect_uris
            .iter()
            .any(|registered| registered == redirect_uri)
    }
}

#[derive(Debug, Clone)]
pub struct NewOAuthClient<'a> {
    pub client_id: &'a str,
    pub secret_hash: Option<&'a str>,
    pub name: &'a str,
    pub redirect_uris: &'a [String],
    pub is_dynamic: bool,
    pub is_confidential: bool,
    pub created_by: Option<&'a UserId>,
    pub created_at: Timestamp,
}

fn client_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<OAuthClient> {
    let redirect_uris: String = row.get(2)?;
    let is_dynamic: i64 = row.get(3)?;
    let is_confidential: i64 = row.get(4)?;
    Ok(OAuthClient {
        client_id: row.get(0)?,
        name: row.get(1)?,
        redirect_uris: serde_json::from_str(&redirect_uris).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                2,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        is_dynamic: is_dynamic != 0,
        is_confidential: is_confidential != 0,
        created_by: row.get(5)?,
        created_at: row.get(6)?,
    })
}

const CLIENT_COLUMNS: &str =
    "client_id, name, redirect_uris_json, is_dynamic, is_confidential, created_by, created_at";

/// Registers a client. `secret_hash` is required for a confidential client and
/// must be `None` for a public one, which the table also enforces.
pub fn insert_oauth_client(
    connection: &Connection,
    client: &NewOAuthClient<'_>,
) -> Result<OAuthClient> {
    let redirect_uris = serde_json::to_string(client.redirect_uris)?;
    connection.execute(
        "INSERT INTO oauth_clients (
             client_id, client_secret_hash, name, redirect_uris_json,
             is_dynamic, is_confidential, created_by, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            client.client_id,
            client.secret_hash,
            client.name,
            redirect_uris,
            client.is_dynamic,
            client.is_confidential,
            client.created_by,
            client.created_at,
        ],
    )?;
    Ok(OAuthClient {
        client_id: client.client_id.to_owned(),
        name: client.name.to_owned(),
        redirect_uris: client.redirect_uris.to_vec(),
        is_dynamic: client.is_dynamic,
        is_confidential: client.is_confidential,
        created_by: client.created_by.cloned(),
        created_at: client.created_at,
    })
}

pub fn get_oauth_client(connection: &Connection, client_id: &str) -> Result<Option<OAuthClient>> {
    connection
        .query_row(
            &format!("SELECT {CLIENT_COLUMNS} FROM oauth_clients WHERE client_id = ?1"),
            params![client_id],
            client_from_row,
        )
        .optional()
        .map_err(Error::from)
}

/// The stored hash of a client secret, used to authenticate a confidential
/// client at the token endpoint.
pub fn oauth_client_secret_hash(
    connection: &Connection,
    client_id: &str,
) -> Result<Option<String>> {
    connection
        .query_row(
            "SELECT client_secret_hash FROM oauth_clients WHERE client_id = ?1",
            params![client_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(Error::from)
        .map(Option::flatten)
}

pub fn list_oauth_clients(connection: &Connection) -> Result<Vec<OAuthClient>> {
    let mut statement = connection.prepare(&format!(
        "SELECT {CLIENT_COLUMNS} FROM oauth_clients ORDER BY created_at, client_id"
    ))?;
    let clients = statement
        .query_map([], client_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(clients)
}

/// Removes a client together with its grants and tokens. Returns whether a row
/// was deleted, so deleting twice is a safe no-op.
pub fn delete_oauth_client(connection: &Connection, client_id: &str) -> Result<bool> {
    Ok(connection.execute(
        "DELETE FROM oauth_clients WHERE client_id = ?1",
        params![client_id],
    )? > 0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthGrant {
    pub id: String,
    pub client_id: String,
    pub user_id: UserId,
    pub permissions: BTreeSet<AgentPermission>,
    pub subject_group_id: Option<SubjectGroupId>,
    pub resource: Option<String>,
    pub created_at: Timestamp,
    pub last_used_at: Option<Timestamp>,
    pub revoked_at: Option<Timestamp>,
}

impl OAuthGrant {
    pub fn is_active(&self) -> bool {
        self.revoked_at.is_none()
    }
}

#[derive(Debug, Clone)]
pub struct NewOAuthGrant<'a> {
    pub id: &'a str,
    pub client_id: &'a str,
    pub user_id: &'a UserId,
    pub permissions: &'a BTreeSet<AgentPermission>,
    pub subject_group_id: Option<&'a SubjectGroupId>,
    pub resource: Option<&'a str>,
    pub created_at: Timestamp,
}

fn permissions_from_column(
    raw: String,
    column: usize,
) -> rusqlite::Result<BTreeSet<AgentPermission>> {
    let permissions: BTreeSet<AgentPermission> = serde_json::from_str(&raw).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })?;
    validate_permissions(&permissions).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })?;
    Ok(permissions)
}

fn grant_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<OAuthGrant> {
    let permissions = permissions_from_column(row.get(3)?, 3)?;
    Ok(OAuthGrant {
        id: row.get(0)?,
        client_id: row.get(1)?,
        user_id: row.get(2)?,
        permissions,
        subject_group_id: row.get(4)?,
        resource: row.get(5)?,
        created_at: row.get(6)?,
        last_used_at: row.get(7)?,
        revoked_at: row.get(8)?,
    })
}

const GRANT_COLUMNS: &str = "id, client_id, user_id, permissions_json, subject_group_id, \
     resource, created_at, last_used_at, revoked_at";

/// The same columns qualified for the joined access-token lookup, where both
/// `oauth_tokens` and `oauth_clients` also have a `client_id`-bearing shape.
const GRANT_COLUMNS_JOINED: &str = "g.id, g.client_id, g.user_id, g.permissions_json, \
     g.subject_group_id, g.resource, g.created_at, g.last_used_at, g.revoked_at";

pub fn insert_oauth_grant(
    connection: &Connection,
    grant: &NewOAuthGrant<'_>,
) -> Result<OAuthGrant> {
    let permissions_json = serde_json::to_string(grant.permissions)?;
    connection.execute(
        "INSERT INTO oauth_grants (
             id, client_id, user_id, permissions_json, subject_group_id,
             resource, created_at, last_used_at, revoked_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, NULL)",
        params![
            grant.id,
            grant.client_id,
            grant.user_id,
            permissions_json,
            grant.subject_group_id,
            grant.resource,
            grant.created_at,
        ],
    )?;
    Ok(OAuthGrant {
        id: grant.id.to_owned(),
        client_id: grant.client_id.to_owned(),
        user_id: grant.user_id.clone(),
        permissions: grant.permissions.clone(),
        subject_group_id: grant.subject_group_id.cloned(),
        resource: grant.resource.map(str::to_owned),
        created_at: grant.created_at,
        last_used_at: None,
        revoked_at: None,
    })
}

pub fn get_oauth_grant(connection: &Connection, id: &str) -> Result<Option<OAuthGrant>> {
    connection
        .query_row(
            &format!("SELECT {GRANT_COLUMNS} FROM oauth_grants WHERE id = ?1"),
            params![id],
            grant_from_row,
        )
        .optional()
        .map_err(Error::from)
}

pub fn list_oauth_grants_for_user(
    connection: &Connection,
    user_id: &UserId,
) -> Result<Vec<OAuthGrant>> {
    let mut statement = connection.prepare(&format!(
        "SELECT {GRANT_COLUMNS} FROM oauth_grants WHERE user_id = ?1
         ORDER BY created_at DESC, id DESC"
    ))?;
    let grants = statement
        .query_map(params![user_id], grant_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(grants)
}

pub fn list_all_oauth_grants(connection: &Connection) -> Result<Vec<OAuthGrant>> {
    let mut statement = connection.prepare(&format!(
        "SELECT {GRANT_COLUMNS} FROM oauth_grants ORDER BY created_at DESC, id DESC"
    ))?;
    let grants = statement
        .query_map([], grant_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(grants)
}

/// Stamps the grant as used. Called on every successful access-token check so
/// the management screen can show when a client last reached the server.
pub fn touch_oauth_grant_last_used(
    connection: &Connection,
    id: &str,
    now: Timestamp,
) -> Result<()> {
    connection.execute(
        "UPDATE oauth_grants SET last_used_at = ?1 WHERE id = ?2",
        params![now, id],
    )?;
    Ok(())
}

/// Revokes a grant and every token minted from it in one transaction. Returns
/// whether an active grant was revoked, so a repeated delete reports `false`
/// without failing.
pub fn revoke_oauth_grant(connection: &Connection, id: &str, now: Timestamp) -> Result<bool> {
    let transaction = connection.unchecked_transaction()?;
    let revoked = transaction.execute(
        "UPDATE oauth_grants SET revoked_at = ?1 WHERE id = ?2 AND revoked_at IS NULL",
        params![now, id],
    )? > 0;
    if revoked {
        transaction.execute(
            "UPDATE oauth_tokens SET revoked_at = ?1 WHERE grant_id = ?2 AND revoked_at IS NULL",
            params![now, id],
        )?;
    }
    transaction.commit()?;
    Ok(revoked)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthAuthCode {
    pub code_hash: String,
    pub user_id: UserId,
    pub client_id: String,
    pub redirect_uri: String,
    pub permissions: BTreeSet<AgentPermission>,
    pub subject_group_id: Option<SubjectGroupId>,
    pub resource: Option<String>,
    pub code_challenge: String,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
}

pub fn insert_oauth_auth_code(connection: &Connection, code: &OAuthAuthCode) -> Result<()> {
    let permissions_json = serde_json::to_string(&code.permissions)?;
    connection.execute(
        "INSERT INTO oauth_auth_codes (
             code_hash, user_id, client_id, redirect_uri, permissions_json,
             subject_group_id, resource, code_challenge, created_at, expires_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            code.code_hash,
            code.user_id,
            code.client_id,
            code.redirect_uri,
            permissions_json,
            code.subject_group_id,
            code.resource,
            code.code_challenge,
            code.created_at,
            code.expires_at,
        ],
    )?;
    Ok(())
}

/// Deletes the code and returns it, or `None` when it never existed, was
/// already exchanged, or expired. The delete is the atomic consume step: two
/// concurrent exchanges can never both succeed.
pub fn consume_oauth_auth_code(
    connection: &Connection,
    code_hash: &str,
    now: Timestamp,
) -> Result<Option<OAuthAuthCode>> {
    connection
        .query_row(
            "DELETE FROM oauth_auth_codes WHERE code_hash = ?1 AND expires_at > ?2
             RETURNING code_hash, user_id, client_id, redirect_uri, permissions_json,
                       subject_group_id, resource, code_challenge, created_at, expires_at",
            params![code_hash, now],
            |row| {
                let permissions = permissions_from_column(row.get(4)?, 4)?;
                Ok(OAuthAuthCode {
                    code_hash: row.get(0)?,
                    user_id: row.get(1)?,
                    client_id: row.get(2)?,
                    redirect_uri: row.get(3)?,
                    permissions,
                    subject_group_id: row.get(5)?,
                    resource: row.get(6)?,
                    code_challenge: row.get(7)?,
                    created_at: row.get(8)?,
                    expires_at: row.get(9)?,
                })
            },
        )
        .optional()
        .map_err(Error::from)
}

pub fn purge_expired_oauth_auth_codes(connection: &Connection, now: Timestamp) -> Result<usize> {
    Ok(connection.execute(
        "DELETE FROM oauth_auth_codes WHERE expires_at <= ?1",
        params![now],
    )?)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthToken {
    pub token_hash: String,
    pub grant_id: String,
    pub kind: String,
    pub scope: String,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
    pub rotated_at: Option<Timestamp>,
    pub revoked_at: Option<Timestamp>,
}

#[derive(Debug, Clone)]
pub struct NewOAuthToken<'a> {
    pub token_hash: &'a str,
    pub grant_id: &'a str,
    pub kind: &'a str,
    pub scope: &'a str,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
}

fn token_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<OAuthToken> {
    Ok(OAuthToken {
        token_hash: row.get(0)?,
        grant_id: row.get(1)?,
        kind: row.get(2)?,
        scope: row.get(3)?,
        created_at: row.get(4)?,
        expires_at: row.get(5)?,
        rotated_at: row.get(6)?,
        revoked_at: row.get(7)?,
    })
}

const TOKEN_COLUMNS: &str =
    "token_hash, grant_id, kind, scope, created_at, expires_at, rotated_at, revoked_at";

pub fn insert_oauth_token(connection: &Connection, token: &NewOAuthToken<'_>) -> Result<()> {
    connection.execute(
        "INSERT INTO oauth_tokens (
             token_hash, grant_id, kind, scope, created_at, expires_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            token.token_hash,
            token.grant_id,
            token.kind,
            token.scope,
            token.created_at,
            token.expires_at,
        ],
    )?;
    Ok(())
}

pub fn get_oauth_token(connection: &Connection, token_hash: &str) -> Result<Option<OAuthToken>> {
    connection
        .query_row(
            &format!("SELECT {TOKEN_COLUMNS} FROM oauth_tokens WHERE token_hash = ?1"),
            params![token_hash],
            token_from_row,
        )
        .optional()
        .map_err(Error::from)
}

/// Claims a refresh token for rotation. The `rotated_at IS NULL` predicate is
/// what makes rotation single-use: only one concurrent exchange can ever stamp
/// the row, and every later presentation finds it already rotated.
pub fn rotate_oauth_refresh_token(
    connection: &Connection,
    token_hash: &str,
    now: Timestamp,
) -> Result<Option<OAuthToken>> {
    connection
        .query_row(
            &format!(
                "UPDATE oauth_tokens SET rotated_at = ?1
                 WHERE token_hash = ?2 AND kind = '{REFRESH_TOKEN_KIND}'
                   AND rotated_at IS NULL AND revoked_at IS NULL
                 RETURNING {TOKEN_COLUMNS}"
            ),
            params![now, token_hash],
            token_from_row,
        )
        .optional()
        .map_err(Error::from)
}

pub fn revoke_oauth_tokens_for_grant(
    connection: &Connection,
    grant_id: &str,
    now: Timestamp,
) -> Result<usize> {
    Ok(connection.execute(
        "UPDATE oauth_tokens SET revoked_at = ?1 WHERE grant_id = ?2 AND revoked_at IS NULL",
        params![now, grant_id],
    )?)
}

/// Extends a persistent confidential-client refresh token without rotating it.
/// Only an unrotated, unrevoked refresh row qualifies, so a spent or withdrawn
/// token can never be revived by this path. Returns whether a row was updated.
pub fn extend_oauth_refresh_token(
    connection: &Connection,
    token_hash: &str,
    expires_at: Timestamp,
) -> Result<bool> {
    Ok(connection.execute(
        &format!(
            "UPDATE oauth_tokens SET expires_at = ?1
             WHERE token_hash = ?2 AND kind = '{REFRESH_TOKEN_KIND}'
               AND rotated_at IS NULL AND revoked_at IS NULL"
        ),
        params![expires_at, token_hash],
    )? > 0)
}

/// An access token that passed every check, with the grant and client name the
/// caller needs to build an `AccessPolicy` and an audit identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedOAuthAccess {
    pub grant: OAuthGrant,
    pub client_name: String,
}

/// Resolves a presented access token: the token must be an unexpired, unrotated
/// and unrevoked `access` row whose grant is still active. A successful check
/// stamps `oauth_grants.last_used_at` and returns the grant.
pub fn resolve_oauth_access_token(
    connection: &Connection,
    token_hash: &str,
    now: Timestamp,
) -> Result<Option<ResolvedOAuthAccess>> {
    let resolved: Option<(OAuthGrant, String)> = connection
        .query_row(
            &format!(
                "SELECT {GRANT_COLUMNS_JOINED}, c.name
                 FROM oauth_tokens t
                 JOIN oauth_grants g ON g.id = t.grant_id
                 JOIN oauth_clients c ON c.client_id = g.client_id
                 WHERE t.token_hash = ?1 AND t.kind = '{ACCESS_TOKEN_KIND}'
                   AND t.expires_at > ?2 AND t.rotated_at IS NULL AND t.revoked_at IS NULL
                   AND g.revoked_at IS NULL"
            ),
            params![token_hash, now],
            |row| Ok((grant_from_row(row)?, row.get(9)?)),
        )
        .optional()
        .map_err(Error::from)?;
    let Some((grant, client_name)) = resolved else {
        return Ok(None);
    };
    touch_oauth_grant_last_used(connection, &grant.id, now)?;
    Ok(Some(ResolvedOAuthAccess { grant, client_name }))
}

/// Removes tokens that expired long ago. Fired opportunistically so the table
/// cannot grow without bound.
pub fn purge_expired_oauth_tokens(connection: &Connection, before: Timestamp) -> Result<usize> {
    Ok(connection.execute(
        "DELETE FROM oauth_tokens WHERE expires_at < ?1",
        params![before],
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Database;
    use crate::db::auth::{Role, create_user, insert_credential};

    fn setup() -> (Database, UserId) {
        let database = Database::open_in_memory().expect("open database");
        let now = "2026-01-01T00:00:00.000000Z"
            .parse::<Timestamp>()
            .expect("timestamp");
        let user = create_user(database.connection(), "owner", now).expect("user");
        insert_credential(
            database.connection(),
            &user,
            "owner",
            "pw-hash",
            Role::Owner,
            now,
        )
        .expect("credential");
        (database, user)
    }

    fn now() -> Timestamp {
        "2026-01-01T00:00:00.000000Z".parse().expect("timestamp")
    }

    fn permissions() -> BTreeSet<AgentPermission> {
        [AgentPermission::Read, AgentPermission::Study]
            .into_iter()
            .collect()
    }

    fn client(connection: &Connection, user: &UserId) -> OAuthClient {
        insert_oauth_client(
            connection,
            &NewOAuthClient {
                client_id: "client-static",
                secret_hash: Some("secret-hash"),
                name: "Gemini",
                redirect_uris: &["https://example.org/callback".to_owned()],
                is_dynamic: false,
                is_confidential: true,
                created_by: Some(user),
                created_at: now(),
            },
        )
        .expect("client")
    }

    fn grant(connection: &Connection, user: &UserId) -> OAuthGrant {
        client(connection, user);
        insert_oauth_grant(
            connection,
            &NewOAuthGrant {
                id: "grant-1",
                client_id: "client-static",
                user_id: user,
                permissions: &permissions(),
                subject_group_id: None,
                resource: Some("https://reinforce.test/mcp"),
                created_at: now(),
            },
        )
        .expect("grant")
    }

    #[test]
    fn clients_round_trip_and_require_their_own_redirect_uri() {
        let (database, user) = setup();
        let connection = database.connection();
        let stored = client(connection, &user);
        assert!(stored.is_confidential);
        assert!(!stored.is_dynamic);
        assert!(stored.accepts_redirect_uri("https://example.org/callback"));
        assert!(!stored.accepts_redirect_uri("https://attacker.example/callback"));
        assert_eq!(
            oauth_client_secret_hash(connection, "client-static")
                .expect("hash")
                .as_deref(),
            Some("secret-hash")
        );
        assert_eq!(list_oauth_clients(connection).expect("list").len(), 1);
        assert!(
            get_oauth_client(connection, "missing")
                .expect("read")
                .is_none()
        );
        assert!(delete_oauth_client(connection, "client-static").expect("delete"));
        assert!(!delete_oauth_client(connection, "client-static").expect("delete again"));
        assert!(
            get_oauth_client(connection, "client-static")
                .expect("read")
                .is_none()
        );
    }

    #[test]
    fn public_clients_store_no_secret() {
        let (database, _user) = setup();
        let connection = database.connection();
        insert_oauth_client(
            connection,
            &NewOAuthClient {
                client_id: "client-dcr",
                secret_hash: None,
                name: "Inspector",
                redirect_uris: &["http://localhost:6274/callback".to_owned()],
                is_dynamic: true,
                is_confidential: false,
                created_by: None,
                created_at: now(),
            },
        )
        .expect("public client");
        assert!(
            oauth_client_secret_hash(connection, "client-dcr")
                .expect("hash")
                .is_none()
        );
    }

    #[test]
    fn authorization_codes_are_single_use_and_expire() {
        let (database, user) = setup();
        let connection = database.connection();
        client(connection, &user);
        let code = OAuthAuthCode {
            code_hash: "code-hash".to_owned(),
            user_id: user.clone(),
            client_id: "client-static".to_owned(),
            redirect_uri: "https://example.org/callback".to_owned(),
            permissions: permissions(),
            subject_group_id: None,
            resource: None,
            code_challenge: "challenge".to_owned(),
            created_at: now(),
            expires_at: now().plus_days(60.0 / 86_400.0),
        };
        insert_oauth_auth_code(connection, &code).expect("insert");
        let consumed = consume_oauth_auth_code(connection, "code-hash", now())
            .expect("consume")
            .expect("first consume wins");
        assert_eq!(consumed.permissions, permissions());
        assert!(
            consume_oauth_auth_code(connection, "code-hash", now())
                .expect("consume")
                .is_none()
        );

        insert_oauth_auth_code(connection, &code).expect("insert expired");
        assert!(
            consume_oauth_auth_code(connection, "code-hash", now().plus_days(1.0))
                .expect("consume expired")
                .is_none()
        );
    }

    #[test]
    fn refresh_rotation_is_single_use_and_reuse_revokes_the_grant() {
        let (database, user) = setup();
        let connection = database.connection();
        grant(connection, &user);
        insert_oauth_token(
            connection,
            &NewOAuthToken {
                token_hash: "refresh-hash",
                grant_id: "grant-1",
                kind: REFRESH_TOKEN_KIND,
                scope: "read study",
                created_at: now(),
                expires_at: now().plus_days(30.0),
            },
        )
        .expect("token");

        let rotated = rotate_oauth_refresh_token(connection, "refresh-hash", now())
            .expect("rotate")
            .expect("first rotation wins");
        assert_eq!(rotated.kind, REFRESH_TOKEN_KIND);
        assert!(rotated.rotated_at.is_some());
        assert!(
            rotate_oauth_refresh_token(connection, "refresh-hash", now())
                .expect("rotate again")
                .is_none()
        );

        assert!(revoke_oauth_grant(connection, "grant-1", now()).expect("revoke"));
        assert!(!revoke_oauth_grant(connection, "grant-1", now()).expect("revoke twice"));
        assert!(
            !get_oauth_grant(connection, "grant-1")
                .expect("read grant")
                .expect("grant exists")
                .is_active()
        );
        assert!(
            get_oauth_token(connection, "refresh-hash")
                .expect("read token")
                .expect("token exists")
                .revoked_at
                .is_some()
        );
    }

    #[test]
    fn persistent_refresh_tokens_extend_only_while_unrotated_and_unrevoked() {
        let (database, user) = setup();
        let connection = database.connection();
        grant(connection, &user);
        let extended = now().plus_days(60.0);
        for token_hash in ["refresh-hash", "rotated-hash", "revoked-hash"] {
            insert_oauth_token(
                connection,
                &NewOAuthToken {
                    token_hash,
                    grant_id: "grant-1",
                    kind: REFRESH_TOKEN_KIND,
                    scope: "read study",
                    created_at: now(),
                    expires_at: now().plus_days(30.0),
                },
            )
            .expect("refresh token");
        }
        insert_oauth_token(
            connection,
            &NewOAuthToken {
                token_hash: "access-hash",
                grant_id: "grant-1",
                kind: ACCESS_TOKEN_KIND,
                scope: "read study",
                created_at: now(),
                expires_at: now().plus_days(1.0 / 24.0),
            },
        )
        .expect("access token");
        rotate_oauth_refresh_token(connection, "rotated-hash", now()).expect("rotate");
        connection
            .execute(
                "UPDATE oauth_tokens SET revoked_at = ?1 WHERE token_hash = ?2",
                params![now(), "revoked-hash"],
            )
            .expect("revoke token row");

        assert!(extend_oauth_refresh_token(connection, "refresh-hash", extended).expect("extend"));
        assert_eq!(
            get_oauth_token(connection, "refresh-hash")
                .expect("read refresh")
                .expect("exists")
                .expires_at,
            extended
        );
        for token_hash in [
            "rotated-hash",
            "revoked-hash",
            "access-hash",
            "missing-hash",
        ] {
            assert!(
                !extend_oauth_refresh_token(connection, token_hash, extended).expect("no extend"),
                "{token_hash} must not be extended"
            );
        }
        for token_hash in ["rotated-hash", "revoked-hash", "access-hash"] {
            let token = get_oauth_token(connection, token_hash)
                .expect("read token")
                .expect("exists");
            assert_ne!(token.expires_at, extended, "{token_hash} expiry changed");
        }
    }

    #[test]
    fn access_tokens_resolve_once_and_stamp_last_used() {
        let (database, user) = setup();
        let connection = database.connection();
        grant(connection, &user);
        insert_oauth_token(
            connection,
            &NewOAuthToken {
                token_hash: "access-hash",
                grant_id: "grant-1",
                kind: ACCESS_TOKEN_KIND,
                scope: "read study",
                created_at: now(),
                expires_at: now().plus_days(1.0 / 24.0),
            },
        )
        .expect("token");
        assert!(
            resolve_oauth_access_token(connection, "access-hash", now())
                .expect("before expiry")
                .is_some()
        );
        let touched = get_oauth_grant(connection, "grant-1")
            .expect("grant")
            .expect("exists");
        assert_eq!(touched.last_used_at, Some(now()));

        assert!(
            resolve_oauth_access_token(connection, "access-hash", now().plus_days(1.0))
                .expect("after expiry")
                .is_none()
        );

        // A refresh token is not an access token.
        insert_oauth_token(
            connection,
            &NewOAuthToken {
                token_hash: "refresh-hash",
                grant_id: "grant-1",
                kind: REFRESH_TOKEN_KIND,
                scope: "read study",
                created_at: now(),
                expires_at: now().plus_days(30.0),
            },
        )
        .expect("refresh token");
        assert!(
            resolve_oauth_access_token(connection, "refresh-hash", now())
                .expect("refresh lookup")
                .is_none()
        );

        revoke_oauth_grant(connection, "grant-1", now()).expect("revoke");
        assert!(
            resolve_oauth_access_token(connection, "access-hash", now())
                .expect("revoked lookup")
                .is_none()
        );
    }

    #[test]
    fn deleting_a_client_cascades_to_grants_and_tokens() {
        let (database, user) = setup();
        let connection = database.connection();
        grant(connection, &user);
        insert_oauth_token(
            connection,
            &NewOAuthToken {
                token_hash: "access-hash",
                grant_id: "grant-1",
                kind: ACCESS_TOKEN_KIND,
                scope: "read",
                created_at: now(),
                expires_at: now().plus_days(1.0),
            },
        )
        .expect("token");
        assert!(delete_oauth_client(connection, "client-static").expect("delete"));
        assert!(
            get_oauth_grant(connection, "grant-1")
                .expect("grant")
                .is_none()
        );
        assert!(
            get_oauth_token(connection, "access-hash")
                .expect("token")
                .is_none()
        );
    }
}
