-- Demo visitors (docs/decisions.md, Demo visitors): accounts the server makes for people who
-- enter without one, and deletes once they have been idle for a while.
ALTER TABLE users ADD COLUMN visitor INTEGER NOT NULL DEFAULT 0;

-- Finds the visitor idle longest, and the ones to delete. Never active counts from when the
-- account was made, as in the inactive accounts filter.
CREATE INDEX users_visitors ON users (COALESCE(last_active_at, created_at)) WHERE visitor = 1;
