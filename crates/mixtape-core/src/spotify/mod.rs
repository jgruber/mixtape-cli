//! Spotify client with pluggable auth.
//!
//! Two real auth implementations, plus a hybrid:
//!
//! - [`AnonymousAuth`] — reverse-engineered TOTP flow against the web
//!   player's token endpoint. Zero user setup. Fragile: Spotify rotates
//!   TOTP secrets every few months. When that happens, the user gets a
//!   clear error pointing them at the credentials flow.
//! - [`ClientCredentialsAuth`] — documented OAuth2 Client Credentials
//!   against `accounts.spotify.com`. Requires the user to have created
//!   a free Spotify developer app once. Rock solid.
//! - [`HybridAuth`] — tries Anonymous first, falls back to Credentials
//!   if the user has configured them. If not, surfaces a typed error so
//!   the UI can walk them through setup.
//!
//! Everything speaks the same [`SpotifyAuth`] trait. Call sites don't
//! know which is in use.

pub mod anonymous;
pub mod auth;
pub mod client;
pub mod credentials;
pub mod embed;
pub mod playlist;
pub mod secrets;

pub use anonymous::AnonymousAuth;
pub use auth::{BearerToken, SpotifyAuth, SpotifyAuthError};
pub use client::{HybridAuth, SpotifyClient};
pub use credentials::ClientCredentialsAuth;
pub use embed::{fetch_playlist as fetch_playlist_via_embed, EmbedError};
pub use playlist::fetch_playlist;
pub use secrets::SecretTable;

/// Resolve a Spotify playlist via the best-available strategy:
///
///   1. Embed page (no auth, public playlists, up to 50 tracks).
///   2. Fall through to the Web API if an auth-carrying client is
///      provided and the embed path is not viable (private playlist,
///      truncated, or shape changed).
///
/// This is the preferred entry point for callers that don't care how
/// the data is sourced.
pub async fn resolve_playlist(
    http: &reqwest::Client,
    api: Option<&SpotifyClient>,
    url_or_id: &str,
) -> anyhow::Result<(crate::SpotifyPlaylist, &'static str)> {
    match embed::fetch_playlist(http, url_or_id).await {
        Ok(pl) => Ok((pl, "embed")),
        Err(e) => {
            tracing::info!(error = %e, "embed path unavailable, trying API");
            let Some(client) = api else {
                anyhow::bail!(
                    "embed path failed ({e}) and no API credentials configured. \
                     Either make the playlist public, or run `mixtape login`."
                );
            };
            let pl = playlist::fetch_playlist(client, url_or_id).await?;
            Ok((pl, "api"))
        }
    }
}
