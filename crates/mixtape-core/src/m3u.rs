//! Write an extended m3u8 playlist file.
//!
//! Format:
//! ```text
//! #EXTM3U
//! #PLAYLIST:Friday Night
//! #EXTINF:234,Artist - Title
//! 01 - Artist - Title.m4a
//! ```
//!
//! Paths are written relative to the m3u8 file itself. That keeps the
//! playlist portable — move the folder, the m3u still works.

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::DownloadedTrack;

pub struct Playlist<'a> {
    pub name: &'a str,
    pub tracks: &'a [DownloadedTrack],
}

/// Write `<out_dir>/<name>.m3u8` next to a folder of audio files.
///
/// Returns the path to the m3u8 that was written.
pub fn write(out_dir: &Path, playlist: Playlist<'_>) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(out_dir)?;
    let filename = format!("{}.m3u8", crate::ytdl::sanitize(playlist.name));
    let path = out_dir.join(filename);
    let mut f = std::fs::File::create(&path)?;
    writeln!(f, "#EXTM3U")?;
    writeln!(f, "#PLAYLIST:{}", playlist.name)?;
    for t in playlist.tracks {
        let seconds = t.source.duration_ms / 1000;
        writeln!(
            f,
            "#EXTINF:{},{} - {}",
            seconds, t.source.artist, t.source.title
        )?;
        let rel = relative_from(&path, &t.path);
        writeln!(f, "{}", rel)?;
    }
    Ok(path)
}

fn relative_from(m3u_path: &Path, track_path: &Path) -> String {
    let base = m3u_path.parent().unwrap_or(Path::new(""));
    pathdiff(base, track_path)
        .map(|p| normalize_sep(&p))
        .unwrap_or_else(|| track_path.to_string_lossy().into_owned())
}

/// Minimal pathdiff. Doesn't handle Windows drive letters differing —
/// but we only write m3us pointing at files inside the same tree as
/// the m3u itself, so that's fine for our case.
fn pathdiff(from: &Path, to: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let from_components: Vec<_> = from.components().collect();
    let to_components: Vec<_> = to.components().collect();
    let mut i = 0;
    while i < from_components.len()
        && i < to_components.len()
        && from_components[i] == to_components[i]
    {
        i += 1;
    }
    let mut result = PathBuf::new();
    for _ in i..from_components.len() {
        result.push("..");
    }
    for c in &to_components[i..] {
        match c {
            Component::Normal(p) => result.push(p),
            _ => result.push(c.as_os_str()),
        }
    }
    Some(result)
}

fn normalize_sep(p: &Path) -> String {
    // m3u convention is forward slashes; players on all three OSes
    // accept them.
    p.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn relative_siblings() {
        let m3u = PathBuf::from("/music/sets/friday.m3u8");
        let trk = PathBuf::from("/music/sets/friday/01 - A - B.m4a");
        assert_eq!(relative_from(&m3u, &trk), "friday/01 - A - B.m4a");
    }
}
