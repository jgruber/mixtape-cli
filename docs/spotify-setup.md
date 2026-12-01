# Setting up Spotify credentials (optional)

Mixtape tries anonymous access to Spotify first, which needs no setup.
Spotify periodically blocks that path — when they do, you'll see a
"Spotify's blocking us anonymously" error. Configure your own developer
credentials once and you're done forever.

## Steps

1. Sign in at [developer.spotify.com/dashboard](https://developer.spotify.com/dashboard) with your regular Spotify account. Free, no premium needed.
2. Click **Create app**.
3. Name it anything (e.g. "Mixtape — personal"). Description can be blank.
4. **Redirect URIs**: enter `http://localhost:8888/callback`. You won't actually use it — Mixtape doesn't do user login — but Spotify requires something.
5. **APIs**: check **Web API** only.
6. Agree to Spotify's dev terms. Click **Save**.
7. On the app page, click **Settings** → copy **Client ID** and **Client Secret**.
8. Paste them into Mixtape's Settings, or run:

   ```bash
   mixtape login --client-id YOUR_ID --client-secret YOUR_SECRET
   ```

That's it. Mixtape will prefer anonymous when it works and fall back to
your credentials when Spotify rotates something.

## What the app can do

Nothing except read the public catalog (tracks, artists, albums, public
playlists). No access to your account, your library, or your private
playlists. If you want private playlist support later, you'll need to
go through user OAuth — Mixtape doesn't do that today.

## Revoking

If you stop using Mixtape, delete the app from the Spotify developer
dashboard. Mixtape's config file lives at:

- Linux:   `~/.config/mixtape/config.toml`
- macOS:   `~/Library/Application Support/mixtape/config.toml`
- Windows: `%APPDATA%\mixtape\config.toml`

`rm` the file (or clear the fields) to forget your credentials locally.
