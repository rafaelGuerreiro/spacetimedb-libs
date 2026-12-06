use spacetimedb::Identity;
use stdb_error::DbResult;
use stdb_validate::validate;

const MAX_KEY_LEN: usize = 64;

pub(crate) fn validate_key<'a>(name: &str, key: &'a str) -> DbResult<&'a str> {
    validate()
        .string()
        .name(name)
        .range(1..=MAX_KEY_LEN)
        .no_control()
        .validate(key)
}

pub(crate) fn encode(owner: Identity, key: &str) -> String {
    format!("{}:{key}", owner.to_hex())
}

#[cfg(test)]
pub(crate) fn decode(encoded: &str) -> Option<(&str, &str)> {
    const OWNER_HEX_LEN: usize = 64;
    let (owner_hex, rest) = encoded.split_at_checked(OWNER_HEX_LEN)?;
    Some((owner_hex, rest.strip_prefix(':')?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(byte: u8) -> Identity {
        Identity::from_byte_array([byte; 32])
    }

    #[test]
    fn encoding_round_trips() {
        let owner = identity(7);
        let encoded = encode(owner, "gold:coin");
        let (owner_hex, key) = decode(&encoded).expect("a valid encoding decodes");
        assert_eq!(owner_hex, owner.to_hex().to_string());
        assert_eq!(key, "gold:coin");
    }

    #[test]
    fn encoding_is_injective_across_owners_and_keys() {
        let a = identity(1);
        let b = identity(2);
        let encoded = [
            encode(a, "x"),
            encode(b, "x"),
            encode(a, "x:"),
            encode(a, ":x"),
            encode(a, "1"),
            encode(a, "11"),
        ];
        for (i, left) in encoded.iter().enumerate() {
            for right in &encoded[i + 1..] {
                assert_ne!(left, right);
            }
        }
    }

    #[test]
    fn keys_must_be_short_and_printable() {
        assert!(validate_key("kind", "gold").is_ok());
        assert!(validate_key("kind", "").is_err());
        assert!(validate_key("kind", &"k".repeat(65)).is_err());
        assert!(validate_key("kind", "gold\n").is_err());
    }
}
