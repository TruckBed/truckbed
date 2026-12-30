-- The key a client made up for the request that made a playlist, so the same request sent again
-- finds the playlist instead of making another (docs/decisions.md#playlists). NULL for one made
-- without a key. The key goes with its playlist.
ALTER TABLE playlists ADD COLUMN request_key TEXT;
CREATE UNIQUE INDEX playlists_request_key ON playlists (user_id, request_key)
    WHERE request_key IS NOT NULL;
