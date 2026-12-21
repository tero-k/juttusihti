-- The country a lookup placed the name in, unlike `country`, which the AI gave.
ALTER TABLE article_locations ADD COLUMN found_country TEXT;
ALTER TABLE saved_places ADD COLUMN found_country TEXT;

-- Earlier lookups took names that only began the same ("Ruka" → "Rukavac") and guessed
-- the country by population: forget them, so the places are looked up again.
DELETE FROM saved_places;
UPDATE article_locations SET latitude = NULL, longitude = NULL, coordinate_source = NULL, ambiguous = 0, lookup_note = NULL
WHERE coordinate_source = 'not-found' OR (coordinate_source LIKE 'wikidata:%' AND status = 'suggested');
