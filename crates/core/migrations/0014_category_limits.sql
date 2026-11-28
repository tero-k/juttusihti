-- A group's own category limit (NULL: the detail level), and the history that makes merges undoable.
ALTER TABLE category_groups ADD COLUMN category_limit INTEGER CHECK (category_limit BETWEEN 1 AND 50);
CREATE TABLE category_history (
    id         INTEGER PRIMARY KEY,
    kind       TEXT NOT NULL CHECK (kind IN ('simplify', 'merge_group', 'merge')),
    summary    TEXT NOT NULL,
    snapshot   TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    undone_at  INTEGER
);
CREATE INDEX category_history_created ON category_history(created_at DESC, id DESC);
