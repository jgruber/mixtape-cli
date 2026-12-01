# Mixxx schema notes (what we actually touch)

Verified against `mixxxdj/mixxx/res/schema.xml` on `main` (schema rev 40).
Treat this as a snapshot; re-check before bumping the Mixxx version we
claim to support.

## Tables we READ

### `track_locations`
```
id                INTEGER PK AUTOINCREMENT
location          varchar(512) UNIQUE   -- absolute path
filename          varchar(512)
directory         varchar(512)
filesize          INTEGER
fs_deleted        INTEGER               -- 1 = file missing on disk
needs_verification INTEGER
```
Lookup key for our playlist writer: `location` (full absolute path,
Mixxx-style separators — forward slashes even on Windows? verify on
first Windows build).

### `library`
Many columns; the ones we use:
```
id          INTEGER PK AUTOINCREMENT
artist      TEXT
title       TEXT
album       TEXT
genre       TEXT
bpm         REAL
key         TEXT         -- Mixxx key notation, e.g. "Am"
location    INTEGER FK -> track_locations.id
```
The `location` column is declared `INTEGER REFERENCES track_locations(location)`
in schema.xml but is actually an INTEGER FK to `track_locations.id` after
rev 3. Do not be fooled by the declaration.

## Tables we WRITE

### `Playlists` (capital P)
```
id              INTEGER PK
name            varchar(48)       -- NOT unique; we treat (name, hidden=0) as our key
position        INTEGER           -- display order; we append (MAX(position)+1)
hidden          INTEGER NOT NULL DEFAULT 0  -- 0 = normal, 2 = history. We always write 0.
date_created    datetime
date_modified   datetime
locked          INTEGER DEFAULT 0
```

### `PlaylistTracks`
```
id                INTEGER PK
playlist_id       INTEGER FK -> Playlists.id
track_id          INTEGER FK -> library.id
position          INTEGER                -- 1-based, we write contiguous
pl_datetime_added                        -- declared without a type; store ISO-8601 string
```

## Operations we perform

### `rescan` trigger (two paths)

1. **MIDI path** (preferred, works while Mixxx is running):
   - Open the virtual MIDI port our installer created (`Mixtape In`).
   - Send `CC ch=1 cc=0x7E value=0x7F`.
   - Our Mixxx controller script catches it and calls
     `engine.setValue("[Library]", "rescan_library", 1)`.
2. **Relaunch path** (fallback, Mixxx closed):
   - Read `<mixxx_settings_dir>/mixxx.cfg`, set `[Library]RescanOnStartup=1`.
   - Launch `mixxx(.exe)`. Tell the user we're doing this.

### `playlist upsert`

```sql
BEGIN;

-- 1. Find or create the playlist row
INSERT INTO Playlists(name, position, hidden, date_created, date_modified)
SELECT ?, COALESCE(MAX(position),0)+1, 0, ?, ?
FROM Playlists
WHERE NOT EXISTS (SELECT 1 FROM Playlists WHERE name = ? AND hidden = 0);

-- 2. Resolve the playlist_id
SELECT id FROM Playlists WHERE name = ? AND hidden = 0 LIMIT 1;

-- 3. Wipe its existing tracks (we own this playlist)
DELETE FROM PlaylistTracks WHERE playlist_id = ?;

-- 4. For each path in order, resolve to library.id, insert
--    (loop in Rust — rusqlite prepared statement)
INSERT INTO PlaylistTracks(playlist_id, track_id, position, pl_datetime_added)
VALUES (?, ?, ?, ?);

-- 5. Bump date_modified
UPDATE Playlists SET date_modified = ? WHERE id = ?;

COMMIT;
```

We "own" a playlist that has our name. If the user renames it in Mixxx,
we create a new one on next sync — that's acceptable. Document in the UI.

## Settings-dir discovery

- **Windows**: `%LOCALAPPDATA%\Mixxx` (contains `mixxxdb.sqlite`, `mixxx.cfg`,
  `controllers\`)
- **Linux**: `$XDG_DATA_HOME/mixxx` (defaults to `~/.local/share/mixxx`) in
  Mixxx 2.4+; older Mixxx uses `~/.mixxx`. Probe both.
- **macOS** (not v0): `~/Library/Containers/org.mixxx.mixxx/Data/Library/Application Support/Mixxx`

Always offer the user a manual override — some run portable installs.
