//! Thin Spotify Web API client. Builds on a [`SpotifyAuth`] impl.

use std::sync::Arc;

use super::auth::{SpotifyAuth, SpotifyAuthError};

pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
     (KHTML, like Gecko) Chrome/126.0 Safari/537.36 Mixtape/0.0.1";

pub struct SpotifyClient {
    pub(crate) http: reqwest::Client,
    pub(crate) auth: Arc<dyn SpotifyAuth>,
}

impl SpotifyClient {
    pub fn new(http: reqwest::Client, auth: Arc<dyn SpotifyAuth>) -> Self {
        Self { http, auth }
    }

    /// Issue a GET against `api.spotify.com/v1/<path>` with `?market=US`
    /// appended, returning the parsed JSON.
    pub async fn get_json(&self, path: &str) -> anyhow::Result<serde_json::Value> {
        let token = self.auth.token().await?;
        let sep = if path.contains('?') { '&' } else { '?' };
        let url = format!("https://api.spotify.com/v1/{path}{sep}market=US");
        let resp = self
            .http
            .get(url)
            .bearer_auth(&token.access_token)
            .header("User-Agent", USER_AGENT)
            .send()
            .await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            anyhow::bail!("spotify api {path} returned {status}: {body}");
        }
        Ok(resp.json().await?)
    }

    /// Follow a fully-qualified pagination URL returned by Spotify.
    pub async fn get_json_url(&self, url: &str) -> anyhow::Result<serde_json::Value> {
        let token = self.auth.token().await?;
        let resp = self
            .http
            .get(url)
            .bearer_auth(&token.access_token)
            .header("User-Agent", USER_AGENT)
            .send()
            .await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            anyhow::bail!("spotify pagination {url} returned {status}: {body}");
        }
        Ok(resp.json().await?)
    }
}

/// Try anonymous first; if it raises [`AnonymousBlocked`], fall back to
/// credentials when available.
pub struct HybridAuth {
    anon: super::anonymous::AnonymousAuth,
    creds: Option<super::credentials::ClientCredentialsAuth>,
}

impl HybridAuth {
    pub fn new(
        anon: super::anonymous::AnonymousAuth,
        creds: Option<super::credentials::ClientCredentialsAuth>,
    ) -> Self {
        Self { anon, creds }
    }
}

#[async_trait::async_trait]
impl SpotifyAuth for HybridAuth {
    async fn token(&self) -> Result<super::auth::BearerToken, SpotifyAuthError> {
        match self.anon.token().await {
            Ok(t) => Ok(t),
            Err(SpotifyAuthError::AnonymousBlocked) => match &self.creds {
                Some(c) => c.token().await,
                None => Err(SpotifyAuthError::MissingCredentials),
            },
            Err(e) => {
                // On any other anonymous error (network, parse), still
                // try credentials if available — belt and suspenders.
                if let Some(c) = &self.creds {
                    tracing::warn!(error = %e, "anonymous auth failed, trying credentials");
                    return c.token().await;
                }
                Err(e)
            }
        }
    }
    fn kind(&self) -> &'static str {
        "hybrid"
    }
}
