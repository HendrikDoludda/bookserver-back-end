-- The scan now takes a book's description from an EPUB's package document or a CBZ's or image
-- folder's ComicInfo.xml, but reads a stored book's file only when its fingerprint changes: those
-- still without a description lose theirs, so the next full scan reads each once.
UPDATE books SET fingerprint = NULL
WHERE description IS NULL AND format IN ('epub', 'cbz', 'image_comic');
