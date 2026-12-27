-- Titles waiting for a metadata plugin whose lookup failed (docs/decisions.md, A failed
-- metadata lookup is tried again): one row for each title and plugin.
CREATE TABLE plugin_lookup_retries (
    item_id      INTEGER NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    plugin_id    TEXT    NOT NULL REFERENCES plugins (id) ON DELETE CASCADE,
    failures     INTEGER NOT NULL,                 -- lookups in a row that failed
    next_try_at  INTEGER NOT NULL,                 -- ms since the epoch
    PRIMARY KEY (item_id, plugin_id)
);

-- A plugin's rows are found by it when it is removed, turned on or given other settings.
CREATE INDEX plugin_lookup_retries_plugin ON plugin_lookup_retries (plugin_id);
