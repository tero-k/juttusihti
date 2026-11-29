-- A group's own category limit has no upper cap any more: only 1 or more. SQLite cannot change a
-- CHECK in place, so the column is replaced (rows and their ids stay; nothing is deleted).
ALTER TABLE category_groups ADD COLUMN group_limit INTEGER CHECK (group_limit >= 1);
UPDATE category_groups SET group_limit = category_limit;
ALTER TABLE category_groups DROP COLUMN category_limit;
ALTER TABLE category_groups RENAME COLUMN group_limit TO category_limit;
