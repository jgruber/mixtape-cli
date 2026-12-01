//! OAuth2 Client Credentials flow against accounts.spotify.com.
//!
//! The user creates a free app at developer.spotify.com, copies the
//! Client ID and Client Secret into our config, and this works forever
//! (subject to Spotify's dev terms). No user data is read, only the
//! public catalog.

use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use base64::Engine;

use super::auth::{BearerToken, SpotifyAuth, SpotifyAuthError};

pub struct ClientCredentialsAuth {
    client_id: String,
    client_secret: String,
    http: reqwest::Client,
    cached: Mutex<Option<BearerToken>>,
}

impl ClientCredentialsAuth {
    pub fn new(
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        http: reqwest::Client,
    ) -> Self {
        Self {
            client_id: client_id.into(),
            client_secret: client_secret.into(),
            http,
            cached: Mutex::new(None),
        }
    }

    async fn fetch_token(&self) -> Result<BearerToken, SpotifyAuthError> {
        let basic = base64::engine::general_purpose::STANDARD
            .encode(format!("{}:{}", self.client_id, self.client_secret));
        let resp = self
            .http
            .post("https://accounts.spotify.com/api/token")
            .header("Authorization", format!("Basic {basic}"))
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body("grant_type=client_credentials")
            .send()
            .await?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(SpotifyAuthError::Other(format!(
                "credentials token endpoint returned {status}: {body}"
            )));
        }
        let v: serde_json::Value = serde_json::from_str(&body)
            .map_err(|e| SpotifyAuthError::Parse(e.to_string()))?;
        let access = v
            .get("access_token")
            .and_then(|x| x.as_str())
            .ok_or_else(|| SpotifyAuthError::Parse("no access_token".into()))?
            .to_owned();
        let expires_in = v
            .get("expires_in")
            .and_then(|x| x.as_u64())
            .unwrap_or(3600);
        Ok(BearerToken {
            access_token: access,
            expires_at: SystemTime::now() + Duration::from_secs(expires_in),
        })
    }
}

#[async_trait::async_trait]
impl SpotifyAuth for ClientCredentialsAuth {
    async fn token(&self) -> Result<BearerToken, SpotifyAuthError> {
        if let Some(tok) = self.cached.lock().unwrap().as_ref() {
            if tok.is_valid() {
                return Ok(tok.clone());
            }
        }
        let fresh = self.fetch_token().await?;
        *self.cached.lock().unwrap() = Some(fresh.clone());
        Ok(fresh)
    }
    fn kind(&self) -> &'static str { "credentials" }
}
