use crate::data_models::{
    models::{
        Directory, LibraryMetadata, RecoveryCodes, Sessions, UserMetadata, UserSettings, TOTP,
    },
    provider_model::CachedAnswer,
};

/// The table a model's rows live in, named once for every operation trait.
pub trait Table {
    const TABLE: &'static str;
}

/// A table whose rows one column identifies.
pub trait Keyed: Table {
    const KEY: &'static str;
}

impl Table for Directory {
    const TABLE: &'static str = "directories";
}

impl Table for CachedAnswer {
    const TABLE: &'static str = "metadata_cache";
}

impl Keyed for Directory {
    const KEY: &'static str = "id";
}

impl Table for LibraryMetadata {
    const TABLE: &'static str = "library";
}

impl Keyed for LibraryMetadata {
    const KEY: &'static str = "id";
}

impl Table for UserMetadata {
    const TABLE: &'static str = "users";
}

impl Keyed for UserMetadata {
    const KEY: &'static str = "id";
}

impl Table for TOTP {
    const TABLE: &'static str = "totp";
}

impl Keyed for TOTP {
    const KEY: &'static str = "user_id";
}

impl Table for UserSettings {
    const TABLE: &'static str = "user_settings";
}

impl Keyed for UserSettings {
    const KEY: &'static str = "user_id";
}

impl Table for RecoveryCodes {
    const TABLE: &'static str = "recovery_codes";
}

impl Keyed for RecoveryCodes {
    const KEY: &'static str = "recovery_id";
}

impl Table for Sessions {
    const TABLE: &'static str = "sessions";
}

impl Keyed for Sessions {
    const KEY: &'static str = "session_id";
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{assert_tables_and_keys, keyed};

    #[test]
    fn every_core_models_table_exists_and_its_key_is_the_tables_primary_key() {
        assert_tables_and_keys(&[
            keyed::<Directory>(),
            keyed::<LibraryMetadata>(),
            keyed::<UserMetadata>(),
            keyed::<TOTP>(),
            keyed::<UserSettings>(),
            keyed::<RecoveryCodes>(),
            keyed::<Sessions>(),
            (CachedAnswer::TABLE, None),
        ]);
    }
}
