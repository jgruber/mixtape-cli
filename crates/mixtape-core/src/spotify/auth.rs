//! The auth trait all Spotify client code talks to.

use std::time::{Duration, SystemTime};

#[derive(Debug, Clone)]
pub struct BearerToken {
    pub access_token: String,
    pub expires_at: SystemTime,
}

impl BearerToken {
    pub fn is_valid(&self) -> bool {
        // Keep 60s of headroom so we don't race the expiry.
        SystemTime::now() + Duration::from_secs(60) < self.expires_at
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SpotifyAuthError {
    #[error("Spotify anonymous auth is blocked (rotated secret or rate limit). Configure Client Credentials in Settings.")]
    AnonymousBlocked,
    #[error("Spotify credentials are missing. Set client_id/client_secret in config or env.")]
    MissingCredentials,
    #[error("Spotify auth HTTP error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("Spotify auth response could not be parsed: {0}")]
    Parse(String),
    #[error("Spotify auth other: {0}")]
    Other(String),
}

#[async_trait::async_trait]
pub trait SpotifyAuth: Send + Sync {
    /// Return a valid bearer token, refreshing as needed.
    async fn token(&self) -> Result<BearerToken, SpotifyAuthError>;

    /// Short label for logs / UI ("anonymous", "credentials", …).
    fn kind(&self) -> &'static str;
}
