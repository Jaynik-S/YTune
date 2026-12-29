# PearLite

A Windows desktop client for YouTube Music. Rust draws the interface with Win32 and GDI. Windows MediaPlayer handles decoding, streaming and audio output. There is no browser runtime, ad filtering, video player, tray service or offline music store.

## Run

Launch `target\release\pearlite.exe` on a matching Windows system. The build in this workspace targets **Windows ARM64**. The executable can be moved on its own. Closing the window exits the app.

- Open **Settings → Install yt-dlp** if the resolver is missing. **Update yt-dlp** installs the official build for your CPU after checking the release SHA-256. PearLite checks its own local data directory, the executable directory, then PATH. It leaves package-manager installations alone.
- Keep [Deno](https://deno.com/) on PATH for [yt-dlp’s YouTube support](https://github.com/yt-dlp/yt-dlp/wiki/EJS). Restart PearLite after changing PATH. No FFmpeg installation is required for playback.
- Search and browse without signing in. YouTube may require sign-in even for public streams. A playlist that contains only videos can appear empty.

## Update PearLite

Download the first **Windows ARM64** or **x64** executable from your trusted public GitHub repository's Releases page. Keep it in a writable folder. Use **Settings → Updates → Check for updates**, then choose **Update & restart** when you're ready to stop playback. PearLite checks only on request. The yt-dlp button stays independent.

PearLite streams the matching executable to a temporary folder next to the player, checks its size, GitHub SHA-256 digest and Windows architecture, then starts a temporary copy of the current player. That helper waits for exit, replaces the executable and keeps a backup until the new window opens. If startup fails or takes over 30 seconds, it attempts to restore and reopen the previous version. If Windows blocks recovery, close PearLite and recover the original from `previous.bin` in the reported folder. An interrupted download or power loss can leave a `.pearlite-update-*` folder behind.

### Publishing builds

The [release workflow](.github/workflows/release.yml) runs on pushes to `main` that change the application, Cargo files, examples or workflow. You can also dispatch it on `main`. Both Windows targets must pass tests and build before publication. The workflow publishes `build-N` with both executables and `SHA256SUMS` after checking GitHub's asset digests. If a draft upload fails, dispatch a fresh run. Keep the workflow's build counter increasing and reserve the latest stable release for this format.

Actions embeds `PEARLITE_REPOSITORY=owner/repository` and `PEARLITE_BUILD=N` at compile time. Local builds without a repository cannot query GitHub. Set the same variables before building to opt in to a trusted public repository. Omitting the build number treats a local build as build zero. The client never sends credentials. The digest verifies the download against GitHub metadata, so protect access to the repository and publishing workflow. Releases are unsigned.

## Sign in

1. Sign in to [YouTube Music](https://music.youtube.com/) in a single private tab. In that same tab, open [youtube.com/robots.txt](https://www.youtube.com/robots.txt).
2. Export only YouTube cookies as a UTF-8 Netscape file with a trusted extension. Close all private windows without signing out. This [isolates the session from browser cookie rotation](https://github.com/yt-dlp/yt-dlp/wiki/Extractors#exporting-youtube-cookies).
3. Choose **Settings → Import cookies.txt**. Alternatively, use **Paste Cookie header** with just the Cookie request header from a `music.youtube.com/youtubei/v1/` request in DevTools.

PearLite checks Library access once after either import. **Check session** retries on demand. Normal YouTube Music requests also update the status when they contain account information. There is no periodic check or automatic cookie renewal. **Unverified** means access could not be confirmed. If the session expires, use the banner to import fresh cookies. **Sign out** deletes the local session.

Settings shows UTC dates for import, last confirmation and the sign-in cookie's declared expiry when available. Older imports remain usable with unknown dates. Google can invalidate a session before the displayed date.

Cookies grant account access. Keep the source export and clipboard private. PearLite filters Netscape files to YouTube domains and encrypts the saved session with current-user Windows DPAPI. Cookies go to the resolver through standard input. They are absent from the command line, settings and app logs. Only use a trusted resolver binary.

## Listening

Now Playing shows the resolved audio codec and approximate bitrate reported by yt-dlp. The selected format can vary by track and availability. This readout does not verify a Premium subscription.

- **Ctrl+K** focuses search. **Enter** submits it. Use **Alt+Left/Right** or the side mouse buttons to navigate.
- **Space** toggles playback. **Left/Right** seeks five seconds. Drag the seek bar or click a timed lyric. Scroll the lyrics to look ahead. They resume following playback after a short delay.
- Scroll over the volume control or press **Ctrl+Up/Down**. Settings supports 1–10% per step. Click the speaker to mute.
- Click the track in the bottom bar for Now Playing. The upper-right arrow hides or shows Up next and Lyrics. Use **+** beside the track to add it to a playlist, or **…** on a song for queue, radio and playlist actions. Removal is available on playlist rows with an entry ID and requires edit access.
- **Settings → Default homepage** opens Home or Library (Playlists) at startup. Library shows a sign-in prompt until you import cookies.

## Custom themes

Open **Settings → Appearance → Import theme** and choose [Pear Glass](examples/pear-glass.json) or [Mist](examples/mist.json). PearLite immediately applies the palette and stores a local copy. Reimport the same name to update it. Select Graphite to restore the default or use the trash icon to remove a custom theme.

To make a theme, copy either example and change its `name`. Use six-digit `#RRGGBB` colors. The only required colors are `background`, `surface`, `text` and `accent`. Additional colors are optional.

| Theme fields | Used for |
| --- | --- |
| `muted`, `accent_text` | Secondary labels and highlighted text. Use a lighter label color when the accent is dark. |
| `rail`, `field`, `popup` | Sidebar, search box and song menu |
| `selected`, `hover`, `line` | Current selection, pointer feedback and dividers |

Under **Window backdrop**, choose **Solid** for the lowest GPU usage (default), **Mica** for a wallpaper tint, or **Acrylic** for blurred windows behind PearLite. Choose Pear Glass with Acrylic for the closest match to the original stylesheet. Effects use more GPU power, especially with motion behind the player. Windows controls the blur strength and can substitute a solid background. Effects require Windows 11 22H2 or later and Windows transparency effects enabled.

The backdrop choice is saved separately. Importing or switching a theme leaves it unchanged. With either effect, optional `background_opacity` and `surface_opacity` values control the main tint and the sidebar, title bar and playbar tint respectively. Use integer percentages from 0 to 100 (defaults 30 and 44). Text, menus and artwork stay opaque.

## Local data and maintenance

PearLite uses `%LOCALAPPDATA%\PearLiteNative`. Settings, window placement and imported themes live in `settings.json`. The encrypted session is `session.dpapi`. Compressed artwork is limited to 64 MiB on disk and decoded covers to 8 MiB in the app. The native file dialog runs in a temporary copy of the same process so Explorer extensions unload when it closes.

| Module | Responsibility |
| --- | --- |
| [ui](src/ui/window.rs) | DPI-aware message loop, custom title bar, native edit field and drawing |
| [app](src/app.rs) and [model](src/model.rs) | History, queue order, account state and asynchronous results |
| [api](src/api/mod.rs) and [parse](src/api/parse.rs) | InnerTube routes and client version, independent renderer parsing and pagination |
| [auth](src/auth.rs) | YouTube cookie import, authorization and DPAPI storage |
| [resolver](src/resolver.rs) | Cancellable yt-dlp jobs, signed URL expiry, download verification |
| [release](src/release.rs) and [update](src/update.rs) | Manual GitHub checks, verified downloads, native restart and rollback |
| [playback](src/playback.rs) and [audio](src/audio.rs) | Next-track prefetch, radio, Windows playback and media controls |
| [art](src/art.rs) and [lyrics](src/lyrics.rs) | Async artwork cache, LRCLIB timing and plain lyrics |

Stream URLs stay in memory for up to ten minutes and expire early. PearLite prefers high-bitrate direct audio when available and retries with AAC on a native playback failure. Prefetch covers the next URL. Network buffering can still leave a gap. The session caches lyrics for the last 40 songs. Opening Lyrics sends song metadata to [LRCLIB](https://lrclib.net/), with YouTube Music as fallback. Plain lyrics have no seek targets.

## Build and test

Use stable Rust on Windows with MSVC or a matching LLVM-MinGW linker. In this checkout, dot-source `. .\scripts\Use-LocalRust.ps1` to activate the ignored local toolchain in the current PowerShell session. No machine-wide configuration is changed.

```powershell
cargo check --locked
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked --release
```

The default tests use synthetic fixtures. For offline update checks, use an unconfigured local build and close PearLite first. The window test clicks the Settings button. The script runs the release executable in a temporary profile and exercises replacement, failed launch and file tampering.

```powershell
cargo test --locked --lib window_update_check -- --ignored
.\scripts\Test-Update.ps1
```

The following opt-in checks request public metadata, test the yt-dlp updater in a temporary folder, or exercise native audio and an automatically closing test window. The last script needs FFmpeg for a generated 12-second test signal. Leave the test window on Lyrics.

```powershell
cargo test --locked --lib live_browse -- --ignored --nocapture
cargo test --locked --lib update_install -- --ignored
.\scripts\Test-Native.ps1
```

For real-account verification, check Library, an editable playlist, Premium playback, next-track transitions, physical media buttons, overlay artwork and a known timed song. Measure the client and the short-lived resolver and JavaScript processes separately. InnerTube is unofficial and server responses may change.
