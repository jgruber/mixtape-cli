//! Anonymous Spotify auth via the web player's TOTP token endpoint.
//!
//! Reverse-engineered from the web player's JavaScript bundle. Spotify
//! rotates the TOTP secret periodically (new `totpVer` values appear).
//! When our baked-in table falls behind, token requests return
//! `{"error":"invalid_grant","error_description":"totpVerExpired"}` and
//! we surface [`SpotifyAuthError::AnonymousBlocked`] so the caller can
//! prompt the user to configure credentials.
//!
//! Updating the secret table: drop a new `(version, obfuscated_bytes)`
//! tuple into [`DEFAULT_SECRETS`]. The deobfuscation is in
//! [`derive_totp_key`] and does not change across versions — only the
//! raw bytes do.

use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hmac::{Hmac, Mac};
use sha1::Sha1;

use super::auth::{BearerToken, SpotifyAuth, SpotifyAuthError};

/// Known-good TOTP secret versions.
///
/// IMPORTANT: these ARE time-limited. When all of these are rejected by
/// Spotify, Mixtape falls back to Client Credentials. Keep the newest
/// first. Refresh by fetching `https://open.spotify.com/` as a browser,
/// grabbing the `web-player.<hash>.js` bundle, and reading the
/// `let ej=[{secret:'...',version:N}, …]` array near the `totpVer`
/// reference. The raw bytes below are the UTF-8 bytes of each `secret:`
/// string literal as it appears in the bundle (single backslash is one
/// byte, not two).
///
/// Last refreshed: 2026-12-01 from web-player.af763c16.js.
pub const DEFAULT_SECRETS: &[(u32, &[u8])] = &[
    // v61 — ,7/*F("rLJ2oxaKL^f+E1xvP@N
    (61, b",7/*F(\"rLJ2oxaKL^f+E1xvP@N"),
    // v60 — OmE{ZA.J^":0FG\Uz?[@WW
    (60, b"OmE{ZA.J^\":0FG\\Uz?[@WW"),
    // v59 — {iOFn;4}<1PFYKPV?5{%u14]M>/V0hDH
    (59, b"{iOFn;4}<1PFYKPV?5{%u14]M>/V0hDH"),
];

pub struct AnonymousAuth {
    secrets: super::secrets::SecretTable,
    http: reqwest::Client,
    cached: Mutex<Option<BearerToken>>,
}

impl AnonymousAuth {
    /// Construct with whatever secret table is best right now (env →
    /// file → built-in).
    pub fn new(http: reqwest::Client) -> Self {
        Self::with_table(http, super::secrets::SecretTable::load())
    }

    pub fn with_table(http: reqwest::Client, secrets: super::secrets::SecretTable) -> Self {
        Self {
            secrets,
            http,
            cached: Mutex::new(None),
        }
    }

    pub fn secret_source(&self) -> super::secrets::Source {
        self.secrets.source
    }

    async fn fetch_token(&self) -> Result<BearerToken, SpotifyAuthError> {
        // We walk the secret table newest-first. First success wins.
        // If every entry is `totpVerExpired`, surface AnonymousBlocked.
        let mut last_err: Option<SpotifyAuthError> = None;
        for (ver, raw) in &self.secrets.entries {
            match self.try_version(*ver, raw).await {
                Ok(t) => return Ok(t),
                Err(SpotifyAuthError::AnonymousBlocked) => continue,
                Err(e) => last_err = Some(e),
            }
        }
        Err(last_err.unwrap_or(SpotifyAuthError::AnonymousBlocked))
    }

    async fn try_version(&self, ver: u32, raw: &[u8]) -> Result<BearerToken, SpotifyAuthError> {
        let key = derive_totp_key(raw);
        let server_time_s = self.server_time_s().await?;
        let code = totp_at(&key, server_time_s);

        let url = format!(
            "https://open.spotify.com/api/token?reason=init&productType=web-player&totp={code}&totpVer={ver}&ts={server_time_s}"
        );
        let resp = self
            .http
            .get(url)
            .header("User-Agent", crate::spotify::client::USER_AGENT)
            .send()
            .await?;
        let status = resp.status();
        let body = resp.text().await?;

        if !status.is_success() {
            // 400 + totpVerExpired means our secret is stale
            if body.contains("totpVerExpired") {
                return Err(SpotifyAuthError::AnonymousBlocked);
            }
            return Err(SpotifyAuthError::Other(format!(
                "token endpoint returned {status}: {body}"
            )));
        }
        let v: serde_json::Value =
            serde_json::from_str(&body).map_err(|e| SpotifyAuthError::Parse(e.to_string()))?;
        let access = v
            .get("accessToken")
            .and_then(|x| x.as_str())
            .ok_or_else(|| SpotifyAuthError::Parse("no accessToken".into()))?
            .to_owned();
        let exp_ms = v
            .get("accessTokenExpirationTimestampMs")
            .and_then(|x| x.as_u64())
            .ok_or_else(|| SpotifyAuthError::Parse("no expiry".into()))?;
        Ok(BearerToken {
            access_token: access,
            expires_at: UNIX_EPOCH + Duration::from_millis(exp_ms),
        })
    }

    async fn server_time_s(&self) -> Result<u64, SpotifyAuthError> {
        // Spotify exposes server time at this endpoint. If it's
        // unavailable, fall back to local time — TOTP tolerates small
        // drift.
        let url = "https://open.spotify.com/server-time";
        if let Ok(resp) = self
            .http
            .get(url)
            .header("User-Agent", crate::spotify::client::USER_AGENT)
            .send()
            .await
        {
            if let Ok(body) = resp.text().await {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&body) {
                    if let Some(t) = v.get("serverTime").and_then(|x| x.as_u64()) {
                        return Ok(t);
                    }
                }
            }
        }
        Ok(SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0))
    }
}

#[async_trait::async_trait]
impl SpotifyAuth for AnonymousAuth {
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
    fn kind(&self) -> &'static str {
        "anonymous"
    }
}

/// Deobfuscate a raw TOTP secret from the Spotify web player bundle.
///
/// Mirrors the JS exactly:
/// ```text
///   r      = raw.map((b, i) => b ^ (i % 33) + 9)   // array of ints
///   joined = r.map(n => n.toString()).join("")     // decimal concat
///   key    = utf8_bytes(joined)                    // RFC 6238 key
/// ```
///
/// Returns the raw TOTP key bytes ready for `totp_at`.
pub fn derive_totp_key(raw: &[u8]) -> Vec<u8> {
    let joined: String = raw
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let x = (*b as u32) ^ ((i as u32 % 33) + 9);
            x.to_string()
        })
        .collect();
    joined.into_bytes()
}

/// RFC 6238 TOTP, SHA-1, 6 digits, 30-second step.
pub fn totp_at(key: &[u8], unix_time_s: u64) -> String {
    let counter = unix_time_s / 30;
    let msg = counter.to_be_bytes();
    let mut mac = Hmac::<Sha1>::new_from_slice(key).expect("hmac accepts any key length");
    mac.update(&msg);
    let hmac = mac.finalize().into_bytes();
    let off = (hmac[hmac.len() - 1] & 0x0f) as usize;
    let bin = ((hmac[off] & 0x7f) as u32) << 24
        | (hmac[off + 1] as u32) << 16
        | (hmac[off + 2] as u32) << 8
        | (hmac[off + 3] as u32);
    let code = bin % 1_000_000;
    format!("{code:06}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totp_known_vector() {
        // RFC 6238 appendix B test vector: ASCII "12345678901234567890"
        // at T=59 (counter 1) gives 94287082 for SHA-1; we only take 6
        // digits so expect "287082".
        let key = b"12345678901234567890";
        assert_eq!(totp_at(key, 59), "287082");
    }
}
