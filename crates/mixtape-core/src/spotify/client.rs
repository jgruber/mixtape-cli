//! Thin Spotify Web API client. Builds on a [`SpotifyAuth`] impl.

use std::sync::Arc;
use std::time::Duration;

use super::auth::{SpotifyAuth, SpotifyAuthError};

pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
     (KHTML, like Gecko) Chrome/126.0 Safari/537.36 Mixtape/0.0.1";

/// Max attempts across 429 retries. Spotify's anonymous tier is tight,
/// so three widely-spaced tries covers transient throttling without
/// hanging the user indefinitely.
const MAX_ATTEMPTS: u32 = 4;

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
        let sep = if path.contains('?') { '&' } else { '?' };
        let url = format!("https://api.spotify.com/v1/{path}{sep}market=US");
        self.get_with_retry(&url, path).await
    }

    /// Follow a fully-qualified pagination URL returned by Spotify.
    pub async fn get_json_url(&self, url: &str) -> anyhow::Result<serde_json::Value> {
        self.get_with_retry(url, url).await
    }

    async fn get_with_retry(
        &self,
        url: &str,
        label: &str,
    ) -> anyhow::Result<serde_json::Value> {
        for attempt in 1..=MAX_ATTEMPTS {
            let token = self.auth.token().await?;
            let resp = self
                .http
                .get(url)
                .bearer_auth(&token.access_token)
                .header("User-Agent", USER_AGENT)
                .send()
                .await?;
            let status = resp.status();
            if status.is_success() {
                return Ok(resp.json().await?);
            }
            // 429 gets a bounded retry honoring Retry-After. 5xx also
            // retries — those are usually transient Spotify hiccups.
            let retryable =
                status.as_u16() == 429 || (500..=599).contains(&status.as_u16());
            if !retryable || attempt == MAX_ATTEMPTS {
                let body = resp.text().await.unwrap_or_default();
                anyhow::bail!("spotify api {label} returned {status}: {body}");
            }
            let wait = retry_after(&resp).unwrap_or_else(|| backoff(attempt));
            tracing::warn!(
                %status, %label, attempt, wait_secs = wait.as_secs(),
                "spotify rate-limited, backing off"
            );
            // Consume the body so the connection can be reused.
            let _ = resp.bytes().await;
            tokio::time::sleep(wait).await;
        }
        // Unreachable: the loop either returns, bails, or sleeps.
        unreachable!("retry loop exited without returning")
    }
}

/// Spotify's 429 responses include `Retry-After` in seconds.
fn retry_after(resp: &reqwest::Response) -> Option<Duration> {
    let raw = resp.headers().get(reqwest::header::RETRY_AFTER)?;
    let secs: u64 = raw.to_str().ok()?.trim().parse().ok()?;
    // Cap at 30s so a buggy header can't freeze the UI.
    Some(Duration::from_secs(secs.min(30)))
}

/// Exponential-ish backoff when we have no Retry-After to lean on.
fn backoff(attempt: u32) -> Duration {
    // 1s, 2s, 4s — matches what Spotify's own SDKs do.
    Duration::from_millis(500u64.saturating_mul(1 << attempt))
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
