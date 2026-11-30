-- The provider this library's series are looked up through; NULL is its type's default. No CHECK:
-- adding a provider to one would rebuild the table, which library_elements' foreign key forbids.
ALTER TABLE library ADD COLUMN metadata_provider TEXT;
