//! Deterministic entity ids.
//!
//! Entity ids are UUIDv7-shaped so every consumer can keep treating them as
//! such, but their bits are derived from the workspace instead of the clock and
//! a random source. Re-cloning, moving or rebuilding a workspace therefore
//! yields the same ids, and deleting `.kit/` loses nothing.

use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

/// Canonical key form used for ids, reference lookup and duplicate checks.
pub fn normalize_key(key: &str) -> String {
    key.nfc().collect()
}

/// Identity for "same key on a case-insensitive filesystem": NFC plus
/// case folding. Two files whose identities match are a duplicate-key error.
pub fn key_identity(key: &str) -> String {
    normalize_key(key).to_lowercase()
}

/// Byte layout hashed to fill the random bits, in order:
///
/// 1. the namespace UUID's 16 raw bytes (`Uuid::as_bytes`, big-endian),
/// 2. one `0x00` separator,
/// 3. the reference kind token (`resource`, `anchor`, `card`, `note`,
///    `exam_set`, `group`, `question`, `edge`) as UTF-8,
/// 4. one `0x00` separator,
/// 5. the entity key as UTF-8 in NFC.
///
/// NFC makes the id independent of the normalization the filesystem hands
/// back (macOS stores NFD), so the same key yields the same id on every
/// machine.
///
/// The SHA-256 digest supplies 74 random bits: `digest[0] & 0x0f` and
/// `digest[1]` become the 12-bit `rand_a`, then `digest[2] & 0x3f` with
/// `digest[3..10]` become the 62-bit `rand_b`. The remaining digest bits are
/// dropped. The 48-bit timestamp prefix is the workspace `created_at` in Unix
/// milliseconds, and the version (`0111`) and variant (`10`) bits are set
/// explicitly.
pub fn stable_id(namespace: &Uuid, created_at_millis: i64, kind: &str, key: &str) -> Uuid {
    let key = normalize_key(key);
    let mut hasher = Sha256::new();
    hasher.update(namespace.as_bytes());
    hasher.update([0u8]);
    hasher.update(kind.as_bytes());
    hasher.update([0u8]);
    hasher.update(key.as_bytes());
    let digest = hasher.finalize();

    let millis = created_at_millis.max(0) as u64;
    let mut bytes = [0u8; 16];
    bytes[..6].copy_from_slice(&millis.to_be_bytes()[2..]);
    bytes[6] = 0x70 | (digest[0] & 0x0f);
    bytes[7] = digest[1];
    bytes[8] = 0x80 | (digest[2] & 0x3f);
    bytes[9..16].copy_from_slice(&digest[3..10]);
    Uuid::from_bytes(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMESPACE: &str = "01a21714-c98c-7bfe-8cf8-a60b84573f56";
    const CREATED_AT_MILLIS: i64 = 1_767_225_600_000;

    fn id(kind: &str, key: &str) -> String {
        let namespace = Uuid::parse_str(NAMESPACE).expect("namespace");
        stable_id(&namespace, CREATED_AT_MILLIS, kind, key).to_string()
    }

    // Locked vectors: any change to the hash input order, the bit layout or the
    // kind token turns every id in an existing workspace into a new entity, so
    // these expectations must never be updated casually.
    #[test]
    fn fixed_vectors_lock_the_bit_layout() {
        assert_eq!(
            id("card", "cell-basics"),
            "019b76da-a800-7236-9870-03d5e6dcb9e2"
        );
        assert_eq!(id("card", "細胞膜"), "019b76da-a800-749e-b4da-31fd84e2e26f");
        assert_eq!(id("question", "q1"), "019b76da-a800-72d4-9174-6550cd59ddbb");
        assert_eq!(
            id("edge", "q1-tests-card"),
            "019b76da-a800-7732-bf52-7713c5558b48"
        );
    }

    #[test]
    fn ids_are_uuid_v7_with_the_workspace_timestamp() {
        let namespace = Uuid::parse_str(NAMESPACE).expect("namespace");
        let value = stable_id(&namespace, CREATED_AT_MILLIS, "card", "cell-basics");
        assert_eq!(value.get_version_num(), 7);
        assert_eq!(value.get_variant(), uuid::Variant::RFC4122);
        let timestamp = value.as_bytes();
        let millis = u64::from_be_bytes([
            0,
            0,
            timestamp[0],
            timestamp[1],
            timestamp[2],
            timestamp[3],
            timestamp[4],
            timestamp[5],
        ]);
        assert_eq!(millis, CREATED_AT_MILLIS as u64);
        let parsed = reinforce_core::KnowledgeCardId::from_uuid(value).expect("core id");
        assert_eq!(parsed.as_str(), value.to_string());
    }

    #[test]
    fn namespace_kind_and_key_all_change_the_id() {
        let namespace = Uuid::parse_str(NAMESPACE).expect("namespace");
        let base = stable_id(&namespace, CREATED_AT_MILLIS, "card", "cell-basics");
        let other_namespace = Uuid::parse_str("01a21714-c98c-7bfe-8cf8-a60b84573f57").expect("ns");
        assert_ne!(
            base,
            stable_id(&other_namespace, CREATED_AT_MILLIS, "card", "cell-basics")
        );
        assert_ne!(
            base,
            stable_id(&namespace, CREATED_AT_MILLIS, "note", "cell-basics")
        );
        assert_ne!(
            base,
            stable_id(&namespace, CREATED_AT_MILLIS, "card", "cell-basic")
        );
        assert_ne!(
            base,
            stable_id(&namespace, CREATED_AT_MILLIS + 1, "card", "cell-basics")
        );
    }

    #[test]
    fn nfd_and_nfc_keys_share_the_same_id() {
        let namespace = Uuid::parse_str(NAMESPACE).expect("namespace");
        let nfc = "café";
        let nfd = "cafe\u{301}";
        assert_ne!(nfc, nfd, "the inputs stay distinct strings");
        assert_eq!(
            stable_id(&namespace, CREATED_AT_MILLIS, "card", nfc),
            stable_id(&namespace, CREATED_AT_MILLIS, "card", nfd)
        );
        assert_eq!(normalize_key(nfd), nfc);
        assert_eq!(key_identity("Café"), key_identity("CAFE\u{301}"));
        assert_eq!(key_identity("Straße"), key_identity("straße"));
    }
}
