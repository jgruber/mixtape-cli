//! Runtime-loadable TOTP secret table for the anonymous flow.
//!
//! Priority order at load time:
//!   1. path in `$MIXTAPE_SECRETS_FILE`
//!   2. `<config_dir>/spotify-secrets.toml`
//!   3. compiled-in [`anonymous::DEFAULT_SECRETS`]
//!
//! Refreshable without rebuilding via `mixtape refresh-secrets`, which
//! calls [`scrape`] and then [`save`].

use std::path::{Path, PathBuf};

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::anonymous::DEFAULT_SECRETS;

/// Entry in the on-disk `spotify-secrets.toml`.
///
/// The `secret` field is stored as the raw JS-source bytes (what you
/// see between the quotes in the web player bundle), base64-encoded so
/// TOML stays clean and arbitrary bytes round-trip.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub version: u32,
    /// Raw obfuscated bytes, base64-encoded (standard alphabet, padded).
    pub secret_b64: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SecretsFile {
    /// Human breadcrumb — ISO-8601 timestamp of the last successful refresh.
    pub refreshed_at: Option<String>,
    pub entries: Vec<Entry>,
}

/// Loaded and ready-to-use secret table. The lifetime-free form of
/// `DEFAULT_SECRETS` so both compiled-in and disk-sourced paths share
/// the same type.
#[derive(Debug, Clone)]
pub struct SecretTable {
    pub source: Source,
    pub entries: Vec<(u32, Vec<u8>)>,
}

#[derive(Debug, Clone, Copy)]
pub enum Source {
    Env,
    File,
    BuiltIn,
}

impl SecretTable {
    /// Load the best available secret table.
    pub fn load() -> Self {
        if let Ok(path) = std::env::var("MIXTAPE_SECRETS_FILE") {
            if let Ok(t) = Self::from_file(Path::new(&path)) {
                return Self {
                    source: Source::Env,
                    ..t
                };
            }
        }
        if let Some(path) = default_path() {
            if path.exists() {
                if let Ok(t) = Self::from_file(&path) {
                    return Self {
                        source: Source::File,
                        ..t
                    };
                }
            }
        }
        Self::built_in()
    }

    pub fn built_in() -> Self {
        Self {
            source: Source::BuiltIn,
            entries: DEFAULT_SECRETS
                .iter()
                .map(|(v, b)| (*v, b.to_vec()))
                .collect(),
        }
    }

    pub fn from_file(path: &Path) -> anyhow::Result<Self> {
        use base64::Engine;
        let text = std::fs::read_to_string(path)?;
        let file: SecretsFile = toml::from_str(&text)?;
        let mut entries = Vec::with_capacity(file.entries.len());
        for e in file.entries {
            let bytes = base64::engine::general_purpose::STANDARD.decode(&e.secret_b64)?;
            entries.push((e.version, bytes));
        }
        // Newest first regardless of file order.
        entries.sort_by(|a, b| b.0.cmp(&a.0));
        Ok(Self {
            source: Source::File,
            entries,
        })
    }
}

/// Where we write refreshed secrets by default.
pub fn default_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("mixtape").join("spotify-secrets.toml"))
}

/// Save a scraped secret table to `path` (or the default location if
/// `None`). Returns the path written.
pub fn save(table: &SecretTable, path: Option<&Path>) -> anyhow::Result<PathBuf> {
    use base64::Engine;
    let path = match path {
        Some(p) => p.to_path_buf(),
        None => default_path().ok_or_else(|| anyhow::anyhow!("no config dir on this platform"))?,
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = SecretsFile {
        refreshed_at: Some(chrono::Local::now().to_rfc3339()),
        entries: table
            .entries
            .iter()
            .map(|(v, b)| Entry {
                version: *v,
                secret_b64: base64::engine::general_purpose::STANDARD.encode(b),
            })
            .collect(),
    };
    std::fs::write(&path, toml::to_string_pretty(&file)?)?;
    Ok(path)
}

/// Scrape the live Spotify web player bundle and return the current
/// `(version, raw_secret_bytes)` list.
pub async fn scrape(http: &reqwest::Client) -> anyhow::Result<SecretTable> {
    let index = http
        .get("https://open.spotify.com/")
        .header("User-Agent", super::client::USER_AGENT)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;

    let bundle_url = find_web_player_js(&index)
        .ok_or_else(|| anyhow::anyhow!("couldn't find web-player.*.js in homepage"))?;
    tracing::info!(%bundle_url, "scraping bundle");

    let bundle = http
        .get(&bundle_url)
        .header("User-Agent", super::client::USER_AGENT)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;

    let entries = extract_secrets(&bundle)?;
    if entries.is_empty() {
        anyhow::bail!(
            "scraped bundle but found no TOTP entries — Spotify may have changed the layout"
        );
    }
    let mut table = SecretTable {
        source: Source::BuiltIn,
        entries,
    };
    table.entries.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(table)
}

fn find_web_player_js(html: &str) -> Option<String> {
    // Match: https://open.spotifycdn.com/cdn/build/web-player/web-player.<hash>.js
    let re =
        Regex::new(r"https://open\.spotifycdn\.com/cdn/build/web-player/web-player\.[a-f0-9]+\.js")
            .ok()?;
    re.find(html).map(|m| m.as_str().to_owned())
}

/// Find all `{secret:'...',version:N}` and `{secret:"...",version:N}`
/// pairs. Two regexes because Rust's `regex` crate has no backreferences
/// (RE2-based). Handles JS single-char escapes (`\\`, `\'`, `\"`, `\n`,
/// `\t`, `\r`, `\0`). Anything exotic (hex, unicode) would require a
/// real parser; Spotify's current secrets use only simple escapes.
pub fn extract_secrets(js: &str) -> anyhow::Result<Vec<(u32, Vec<u8>)>> {
    let re_single = Regex::new(r#"\{secret:'((?:\\.|[^'\\])*)',version:(\d+)\}"#)?;
    let re_double = Regex::new(r#"\{secret:"((?:\\.|[^"\\])*)",version:(\d+)\}"#)?;
    let mut out = Vec::new();
    let mut seen_versions = std::collections::HashSet::new();
    for re in [&re_single, &re_double] {
        for cap in re.captures_iter(js) {
            let s = cap.get(1).unwrap().as_str();
            let v: u32 = cap.get(2).unwrap().as_str().parse()?;
            if seen_versions.insert(v) {
                out.push((v, unescape_js(s)));
            }
        }
    }
    Ok(out)
}

fn unescape_js(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            let decoded = match next {
                b'\\' => b'\\',
                b'\'' => b'\'',
                b'"' => b'"',
                b'n' => b'\n',
                b't' => b'\t',
                b'r' => b'\r',
                b'0' => 0,
                b'b' => 0x08,
                b'f' => 0x0c,
                b'/' => b'/',
                other => other, // preserve unrecognized — safer than dropping
            };
            out.push(decoded);
            i += 2;
        } else {
            out.push(b);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_canonical_shape() {
        let js = r#"let ej=[{secret:',7/*F("rLJ2oxaKL^f+E1xvP@N',version:61},{secret:'OmE{ZA.J^":0FG\\Uz?[@WW',version:60},{secret:"{iOFn;4}<1PFYKPV?5{%u14]M>/V0hDH",version:59}].map"#;
        let out = extract_secrets(js).unwrap();
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].0, 61);
        assert_eq!(out[0].1, b",7/*F(\"rLJ2oxaKL^f+E1xvP@N");
        assert_eq!(out[1].0, 60);
        assert_eq!(out[1].1, b"OmE{ZA.J^\":0FG\\Uz?[@WW");
        assert_eq!(out[2].0, 59);
        assert_eq!(out[2].1, b"{iOFn;4}<1PFYKPV?5{%u14]M>/V0hDH");
    }
}
