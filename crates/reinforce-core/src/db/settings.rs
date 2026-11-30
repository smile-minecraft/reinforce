//! Global server settings stored in the existing key/value table.

use rusqlite::Connection;

use crate::db::auth::{get_setting, set_setting};
use crate::primitives::Result;

pub const REVIEW_REQUIRED_SETTING: &str = "review_required";

/// Returns whether human review is required, failing closed to `true` for a
/// missing, malformed or unreadable value.
pub fn review_required(connection: &Connection) -> bool {
    match get_setting(connection, REVIEW_REQUIRED_SETTING) {
        Ok(Some(value)) => match value.as_str() {
            "true" => true,
            "false" => false,
            _ => true,
        },
        Ok(None) | Err(_) => true,
    }
}

pub fn set_review_required(connection: &Connection, required: bool) -> Result<()> {
    set_setting(
        connection,
        REVIEW_REQUIRED_SETTING,
        if required { "true" } else { "false" },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Database;

    #[test]
    fn review_defaults_closed_and_persists_explicit_values() {
        let database = Database::open_in_memory().expect("database");
        assert!(review_required(database.connection()));
        set_review_required(database.connection(), false).expect("disable");
        assert!(!review_required(database.connection()));
        set_review_required(database.connection(), true).expect("enable");
        assert!(review_required(database.connection()));
    }

    #[test]
    fn malformed_or_unreadable_values_fail_closed() {
        let database = Database::open_in_memory().expect("database");
        set_setting(database.connection(), REVIEW_REQUIRED_SETTING, "maybe").expect("write");
        assert!(review_required(database.connection()));
        database
            .connection()
            .execute("DROP TABLE app_settings", [])
            .expect("break settings");
        assert!(review_required(database.connection()));
    }
}
