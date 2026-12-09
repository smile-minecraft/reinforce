//! Global server settings stored in the existing key/value table.

use rusqlite::Connection;

use crate::db::auth::{delete_setting, get_setting, set_setting};
use crate::primitives::{Error, Result};

pub const REVIEW_REQUIRED_SETTING: &str = "review_required";

pub const SITE_NAME_SETTING: &str = "site_name";

/// Maximum custom site name length, counted in Unicode characters.
pub const MAX_SITE_NAME_CHARS: usize = 60;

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

/// Returns the custom site name, or `None` when unset, blank or unreadable.
pub fn site_name(connection: &Connection) -> Option<String> {
    match get_setting(connection, SITE_NAME_SETTING) {
        Ok(Some(value)) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            }
        }
        Ok(None) | Err(_) => None,
    }
}

/// Stores the trimmed custom site name; `None` or a blank value clears it.
/// Names longer than [`MAX_SITE_NAME_CHARS`] characters are rejected
/// without touching the stored value.
pub fn set_site_name(connection: &Connection, name: Option<&str>) -> Result<()> {
    let Some(name) = name else {
        return delete_setting(connection, SITE_NAME_SETTING);
    };
    let trimmed = name.trim();
    if trimmed.chars().count() > MAX_SITE_NAME_CHARS {
        return Err(Error::InvalidValue(
            SITE_NAME_SETTING,
            format!("site name must be at most {MAX_SITE_NAME_CHARS} characters"),
        ));
    }
    if trimmed.is_empty() {
        delete_setting(connection, SITE_NAME_SETTING)
    } else {
        set_setting(connection, SITE_NAME_SETTING, trimmed)
    }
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

    #[test]
    fn site_name_defaults_to_none_and_trims_on_write() {
        let database = Database::open_in_memory().expect("database");
        assert_eq!(site_name(database.connection()), None);
        set_site_name(
            database.connection(),
            Some("  CMU \u{5b78}\u{7fd2}\u{7ad9}  "),
        )
        .expect("set");
        assert_eq!(
            site_name(database.connection()).as_deref(),
            Some("CMU \u{5b78}\u{7fd2}\u{7ad9}")
        );
    }

    #[test]
    fn site_name_blank_and_none_clear_the_value() {
        let database = Database::open_in_memory().expect("database");
        set_site_name(database.connection(), Some("\u{7ad9}\u{540d}")).expect("set");
        set_site_name(database.connection(), Some("   ")).expect("clear blank");
        assert_eq!(site_name(database.connection()), None);
        set_site_name(database.connection(), Some("\u{7ad9}\u{540d}")).expect("set again");
        set_site_name(database.connection(), None).expect("clear none");
        assert_eq!(site_name(database.connection()), None);
    }

    #[test]
    fn site_name_blank_stored_value_reads_as_none() {
        let database = Database::open_in_memory().expect("database");
        set_setting(database.connection(), SITE_NAME_SETTING, "  ").expect("write");
        assert_eq!(site_name(database.connection()), None);
    }

    #[test]
    fn site_name_over_limit_is_rejected_without_writing() {
        let database = Database::open_in_memory().expect("database");
        set_site_name(database.connection(), Some("\u{539f}\u{7ad9}\u{540d}")).expect("set");
        let too_long = "\u{540d}".repeat(MAX_SITE_NAME_CHARS + 1);
        let error = set_site_name(database.connection(), Some(&too_long)).expect_err("too long");
        assert!(
            matches!(error, Error::InvalidValue("site_name", _)),
            "{error:?}"
        );
        assert_eq!(
            site_name(database.connection()).as_deref(),
            Some("\u{539f}\u{7ad9}\u{540d}")
        );
        // Exactly at the limit (counted in Unicode chars, not bytes) passes.
        let at_limit = "\u{540d}".repeat(MAX_SITE_NAME_CHARS);
        set_site_name(database.connection(), Some(&at_limit)).expect("at limit");
        assert_eq!(site_name(database.connection()), Some(at_limit));
    }
}
