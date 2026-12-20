-- The key each provider that answers only with one takes: the admin's own, made with their account
-- there. Sealed by ProviderKeyCipher, so a copy of the database alone doesn't give it away.
CREATE TABLE metadata_provider_keys (
    provider TEXT PRIMARY KEY NOT NULL,
    sealed_key TEXT NOT NULL,
    set_at INTEGER NOT NULL
);
