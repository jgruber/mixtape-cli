# vendor/

At build time, the release pipeline drops the right binaries here for the
target OS:

```
vendor/
  windows/
    yt-dlp.exe
    ffmpeg.exe
  linux/
    yt-dlp
    ffmpeg
```

Both are single-file binaries from upstream (yt-dlp.org release page,
BtbN/FFmpeg-Builds nightly on Windows, static builds on Linux).

**Not committed.** `.gitignore` excludes them. Grab them with the fetch
script before `cargo tauri build`:

- Windows: `powershell -ExecutionPolicy Bypass -File scripts/fetch-vendors.ps1`
- Linux:   `scripts/fetch-vendors.sh`

CI runs the right script for its matrix target.
