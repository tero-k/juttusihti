ALTER TABLE article_locations ADD COLUMN lookup_name TEXT;
ALTER TABLE article_locations ADD COLUMN town TEXT;
ALTER TABLE article_locations ADD COLUMN language TEXT;
ALTER TABLE article_locations ADD COLUMN lookup_note TEXT;

CREATE TABLE saved_places (
    query             TEXT NOT NULL,
    country           TEXT NOT NULL DEFAULT '',
    latitude          REAL,
    longitude         REAL,
    source            TEXT NOT NULL,
    ambiguous         INTEGER NOT NULL DEFAULT 0,
    note              TEXT,
    looked_up_at      INTEGER NOT NULL,
    last_mentioned_at INTEGER NOT NULL,
    PRIMARY KEY (query, country),
    CHECK ((latitude IS NULL) = (longitude IS NULL))
);
