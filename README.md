<p align="center">
  <img src="docs/assets/icon.svg" alt="YTune Orbit icon" width="76" height="76" />
</p>

<h1 align="center">YTune</h1>

<p align="center">
  <strong>An ultra-lightweight native YouTube Music desktop app for Windows.</strong><br />
  No Electron. No WebView. No background service. Just Rust, Win32, and Windows MediaPlayer in a single ~1.7 MiB executable.
</p>

<p align="center">
  <a href="https://github.com/Jaynik-S/YTune/releases/latest">
    <img src="https://img.shields.io/github/v/release/Jaynik-S/YTune?label=release&color=FF163C" alt="Latest release" />
  </a>
  <img src="https://img.shields.io/badge/platform-Windows%20ARM64%20%7C%20x64-1f1719" alt="Windows ARM64 and x64" />
  <img src="https://img.shields.io/badge/built%20with-Rust%20%2B%20Win32-1f1719" alt="Built with Rust and Win32" />
  <a href="LICENSE">
    <img src="https://img.shields.io/badge/license-MIT-1f1719" alt="MIT License" />
  </a>
</p>

<p align="center">
  <a href="#quick-start">Quick Start</a> ·
  <a href="#why-ytune">Why YTune</a> ·
  <a href="#features">Features</a> ·
  <a href="#how-it-works">How It Works</a> ·
  <a href="#build-from-source">Build</a>
</p>

https://github.com/user-attachments/assets/0530ad77-40bb-405a-9e21-f2a04d21cd00

<p align="center">
  <sub>~1.7 MiB standalone <code>.exe</code> · ~22 ms warm launch · instant <code>Ctrl+K</code> search · Now Playing &amp; synced LRCLIB lyrics · ~2.3 MiB idle private RAM &amp; 0.0% idle CPU · Solid/Mica/Acrylic backdrops.</sub>
</p>

---

## Why YTune

Browser tabs and WebView wrappers turn a music player into a second browser eating hundreds of megabytes of RAM. **YTune** strips YouTube Music on Windows down to bare native primitives so your player stays instant, quiet, and invisible in Task Manager.

| Footprint metric | Measured result | Why it stays this low |
| --- | --- | --- |
| **Executable size** | **1.71 MiB** (ARM64) · **1.78 MiB** (x64) | Single standalone `.exe` compiled with `opt-level = "s"`, Thin LTO, and stripped symbols. |
| **Idle private memory** | **~2.3 MiB** (~12.9 MiB working set) | Native Win32/GDI rendering and bounded caches (8 MiB decoded covers, 64 MiB disk cache). |
| **Startup to input-idle** | **~22–29 ms** warm (~142 ms cold) | No JS bundle, no browser bootstrap, and no startup update checks. |
| **Idle CPU** | **0.0 ms** sampled | Event-driven Win32 message loop; no polling timers or background tray daemon. |

<sub>Measured on Windows 11 ARM64 across three isolated launches of the release binary on an idle Library view; binary sizes taken from published <a href="https://github.com/Jaynik-S/YTune/releases/latest">GitHub Releases</a>.</sub>

> **Intentional scope:** YTune is strictly an audio player. There is no embedded browser runtime, ad filtering, video playback, system-tray daemon, or offline music store. Closing the window exits the app completely.

---

## Quick Start

### Prerequisites

- **Windows 10 or 11** (`ARM64` or `x64`)
- **[Deno](https://deno.com/)** on `PATH` (required by [yt-dlp's YouTube support](https://github.com/yt-dlp/yt-dlp/wiki/EJS); restart YTune after updating `PATH`)
- **No FFmpeg required** for audio playback

### Run the prebuilt executable

1. Download **`ytune-windows-arm64.zip`** or **`ytune-windows-x64.zip`** for your PC from the [latest GitHub Release](https://github.com/Jaynik-S/YTune/releases/latest).
2. Extract the archive into a writable folder and launch **`ytune.exe`**. You can also download and run the matching standalone **`.exe`** directly.
3. Choose **Settings → Updates → Install yt-dlp** (or **Update yt-dlp** for an existing installation). YTune checks the official release's SHA-256 and uses Windows `tar.exe` to unpack it once into `%LOCALAPPDATA%\YTune\yt-dlp-bin`. This avoids extracting the standalone executable on each play. Existing standalone and PATH installations remain usable. Without Windows tar, the installer downloads the standalone executable.
4. Press **`Ctrl+K`**, type an artist or song (for example `Daft Punk`), press **`Enter`**, and click a track. YTune resolves the audio stream, starts playback through Windows `MediaPlayer`, and registers hardware media keys automatically.
YTune releases are unsigned. Windows SmartScreen may warn when you launch either download. You can verify the downloaded file against `SHA256SUMS` on the release page.

### Controls & shortcuts

| Shortcut / Action | Behavior |
| --- | --- |
| `Ctrl+K` / `Enter` | Focus search bar / submit query |
| `Space` | Play or pause |
| `Left` / `Right` | Seek backward or forward 5 seconds |
| `Ctrl+Up` / `Ctrl+Down` | Adjust volume (configurable 1–10% step; scroll over volume slider or click speaker to mute) |
| `Alt+Left` / `Alt+Right` | Navigate back or forward (also supports mouse side buttons) |
| Track bar / `+` / `…` | Open **Now Playing**, add to a playlist, or open queue, radio, and playlist actions |

---

## Features

### Fast native search, browsing & playback

- **Browse without signing in** — Jump straight into Home, Explore, Charts, Moods, Albums, Artists, and Search with zero login wall. Sign in optionally for Library and editable playlists.
- **Gap-conscious streaming** — Resolves high-bitrate direct audio via short-lived `yt-dlp` jobs, falls back to AAC on native playback errors, prepares the next two URLs one at a time, and shows the active codec and estimated bitrate in **Now Playing**.
- **Timed lyrics & hardware controls** — Integrates with Windows System Media Transport Controls (SMTC) and fetches synced lyrics from [LRCLIB](https://lrclib.net/) (with YouTube Music fallback). Click any timed line to seek.

<p align="center">
  <img src="docs/assets/search.png" alt="YTune Search view showing instant results for Daft Punk across songs, albums, and playlists" width="100%" />
</p>

### On-demand verified updates, DPAPI sign-in & native themes

- **Strictly manual in-app updates** — Click **Check for updates** in **Settings** whenever you want to pull a newer release from GitHub. YTune streams the binary, verifies size, GitHub SHA-256 digest, and Windows PE architecture, swaps the `.exe` via a temporary self-helper, and rolls back automatically if startup fails within 30 seconds. `yt-dlp` updates independently.
- **Current-user DPAPI cookie encryption** — Optional YouTube Music sign-in filters Netscape `cookies.txt` exports to YouTube domains, encrypts the session with Windows DPAPI, and feeds cookies to `yt-dlp` via `stdin` (never on the command line or in logs).
- **Custom themes & Windows 11 backdrops** — Switch between **Solid** (lowest GPU usage), **Mica**, and **Acrylic**, or import six-digit hex JSON palettes like [Orbit Glass](examples/orbit-glass.json) and [Mist](examples/mist.json).

<p align="center">
  <img src="docs/assets/settings.png" alt="YTune Settings showing manual GitHub updates, yt-dlp management, and Solid, Mica, and Acrylic backdrop controls" width="100%" />
</p>

---

## Configuration & Advanced Guides

<details>
<summary><strong>Sign in for Library &amp; Playlists (isolated cookie import)</strong></summary>

YouTube may require sign-in for certain streams and always requires it for Library and playlist edits.

1. Sign in to [YouTube Music](https://music.youtube.com/) in a single private browser tab, then open [youtube.com/robots.txt](https://www.youtube.com/robots.txt) in that same tab.
2. Export only YouTube cookies as a UTF-8 Netscape `cookies.txt` file, then close all private windows without signing out to [isolate the session from browser cookie rotation](https://github.com/yt-dlp/yt-dlp/wiki/Extractors#exporting-youtube-cookies).
3. In YTune, open **Settings → Import cookies.txt** (or **Paste Cookie header** with just the `Cookie` request header from a `music.youtube.com/youtubei/v1/` DevTools request).

YTune checks Library access once after import and displays UTC dates for import, last confirmation, and declared cookie expiry. There is no periodic background check; use **Check session** to re-verify on demand or **Sign out** to delete `%LOCALAPPDATA%\YTune\session.dpapi`. Keep your exported cookies private and only use a trusted `yt-dlp` binary.

</details>

<details>
<summary><strong>Custom themes &amp; Windows 11 Mica / Acrylic backdrops</strong></summary>

Open **Settings → Appearance → Import theme** and choose [Orbit Glass](examples/orbit-glass.json) or [Mist](examples/mist.json). Re-importing the same theme name updates it; select **Orbit** to restore the default palette.

To create your own theme, copy an example JSON file and change `name`. Use six-digit `#RRGGBB` colors:

| Field | Required | Used for |
| --- | --- | --- |
| `background`, `surface`, `text`, `accent` | Yes | Core window surface, cards, foreground text, and primary accent |
| `muted`, `accent_text` | No | Secondary labels and highlighted text (use a lighter tone when `accent` is dark) |
| `rail`, `field`, `popup` | No | Sidebar, search box, and context menus |
| `selected`, `hover`, `line` | No | Active selection, pointer hover feedback, and dividers |
| `background_opacity`, `surface_opacity` | No | Integer percentages `0–100` (defaults `30` and `44`) for Mica/Acrylic tint |

**Window backdrop** is stored independently from themes: **Solid** uses the least GPU power (default), **Mica** tints with your desktop wallpaper, and **Acrylic** blurs windows behind YTune (requires Windows 11 22H2+ with Windows transparency effects enabled). Pair **Orbit Glass** with **Acrylic** for a translucent dark crimson surface.

</details>

<details>
<summary><strong>In-app updates &amp; GitHub Actions release pipeline</strong></summary>

- **Client flow:** Clicking **Check for updates** queries the public GitHub Releases API once with no credentials. Clicking **Update & restart** downloads the matching `ytune-windows-{arm64,x64}.exe` into a temporary `.ytune-update-*` folder beside `ytune.exe`, verifies exact byte length, GitHub's `sha256:` asset digest, and the PE machine header, then launches a temporary copy of the running executable as an update helper. The helper waits for exit, links/backs up the original executable as `previous.bin`, atomically renames the new binary into place, waits up to 30 seconds for the new window's first paint, and removes staging files—or restores the backup if startup fails.
- **CI publishing:** The [release workflow](.github/workflows/release.yml) runs on pushes to `main` touching application code, Windows resources, Cargo files, examples, or the workflow itself. It also supports manual dispatch. Both Windows jobs test and build YTune, check the embedded icon and version, and package the same executable as a standalone download and a ZIP. The publish job uploads all four files and `SHA256SUMS` to a draft, verifies the asset digests on GitHub, then publishes `build-N`.
- **Compile-time wiring:** Actions sets `YTUNE_REPOSITORY=owner/repo` and `YTUNE_BUILD=N`. Local builds without `YTUNE_REPOSITORY` disable update checks cleanly; set those environment variables before `cargo build --release` to opt a local build in to a trusted public fork. Releases are unsigned.

</details>

---

## How It Works

When you press `Ctrl+K`, search for a track, and click Play:

1. **UI & state** (`src/ui/window.rs`, `src/app.rs`) — The Win32 message loop dispatches input to `App` and offloads all network and I/O work to background worker threads, waking the UI thread via a custom `WM_APP` message only when results arrive.
2. **Browse & search** (`src/api/`) — Uses `ureq` with Windows native TLS (`native-tls`) to call YouTube Music's InnerTube endpoints and parse shelf/track/album renderers directly.
3. **Stream resolution** (`src/resolver.rs`) — A cancellable `yt-dlp` job receives signed-in cookies over `stdin` and returns the validated HTTPS audio URL as soon as the output line is ready. It skips HLS/DASH manifests and retries normal extraction on missing formats. Up to 32 URLs stay in memory for at most 30 minutes, expiring 90 seconds before their signed deadline or after three minutes if the deadline is unknown.
4. **Native audio & lyrics** (`src/audio.rs`, `src/playback.rs`, `src/lyrics.rs`) — Hands the stream URL directly to Windows `MediaPlayer` (WinRT), publishes track metadata and artwork to SMTC, and caches lyrics for the last 40 songs from LRCLIB with YouTube Music fallback.

```mermaid
flowchart LR
    UI["Win32 + GDI UI"] --> App["App State & Queue"]
    App --> API["InnerTube API (ureq + native TLS)"]
    App --> Resolver["Short-lived yt-dlp Resolver"]
    Resolver --> Player["Windows MediaPlayer + SMTC"]
    App --> Lyrics["LRCLIB / Lyrics & Cover Cache"]
    App -. "On demand" .-> Updater["GitHub Releases + Native Self-Replace"]
```

### Architecture & local data

YTune stores all user state in `%LOCALAPPDATA%\YTune` (`settings.json` for preferences/themes/window placement, `session.dpapi` for encrypted cookies, and a 64 MiB disk-capped artwork cache). Native open-file dialogs run in a temporary copy of the process so third-party Explorer shell extensions unload completely when the dialog closes.

| Module | Responsibility |
| --- | --- |
| [`src/ui/window.rs`](src/ui/window.rs) · [`src/ui/render.rs`](src/ui/render.rs) · [`src/ui/draw.rs`](src/ui/draw.rs) | DPI-aware Win32 loop, custom title bar, Orbit `HICON`, GDI layout and painting |
| [`src/app.rs`](src/app.rs) · [`src/model.rs`](src/model.rs) · [`src/config.rs`](src/config.rs) | History, queue state, account lifecycle, JSON themes and backdrop settings |
| [`src/api/mod.rs`](src/api/mod.rs) · [`src/api/parse.rs`](src/api/parse.rs) | InnerTube requests, renderer parsing, and continuation pagination |
| [`src/auth.rs`](src/auth.rs) | Cookie parsing, domain filtering, authorization headers, and Windows DPAPI storage |
| [`src/resolver.rs`](src/resolver.rs) | Cancellable `yt-dlp` stream resolution, URL expiry, and verified `yt-dlp` installer |
| [`src/playback.rs`](src/playback.rs) · [`src/audio.rs`](src/audio.rs) | Queue orchestration, next-track prefetch, radio, WinRT `MediaPlayer`, and SMTC |
| [`src/art.rs`](src/art.rs) · [`src/lyrics.rs`](src/lyrics.rs) | Async bounded cover cache, LRCLIB synced lyrics, and plain lyrics fallback |
| [`src/release.rs`](src/release.rs) · [`src/update.rs`](src/update.rs) | Manual GitHub Releases checks, SHA-256 verification, atomic swap, and rollback |

---

## Build from Source

Requires **Rust 1.90+** (2024 edition) on Windows with MSVC and the Windows SDK (`rc.exe`) or a matching LLVM-MinGW toolchain with `windres`.

```powershell
git clone https://github.com/Jaynik-S/YTune.git
cd YTune
cargo build --locked --release
.\target\release\ytune.exe
```

<details>
<summary><strong>Development checks &amp; opt-in native tests</strong></summary>

In workspaces with a local `.tools` toolchain, dot-source `. .\scripts\Use-LocalRust.ps1` first to activate it for the current PowerShell session without modifying machine-wide settings.

```powershell
# Default offline checks (synthetic fixtures)
cargo check --locked
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings

# Offline updater verification (close YTune first; uses an unconfigured local build + temp profile)
cargo test --locked --lib window_update_check -- --ignored
.\scripts\Test-Update.ps1

# Opt-in live network, yt-dlp installer, and native audio / queue checks (Test-Native requires FFmpeg)
cargo test --locked --lib live_browse -- --ignored --nocapture
cargo test --locked --lib update_install -- --ignored
.\scripts\Test-Native.ps1
```

</details>

---

## License & Credits

Licensed under the [MIT License](LICENSE). (`Cargo.toml` keeps `publish = false` since YTune is distributed as a standalone Windows binary rather than a crates.io crate.)

YTune builds on native Windows APIs and open-source tools:

- **[yt-dlp](https://github.com/yt-dlp/yt-dlp)** and **[Deno](https://deno.com/)** for on-demand stream resolution
- **[LRCLIB](https://lrclib.net/)** for community-sourced time-synced lyrics
- **[ureq](https://github.com/algesten/ureq)** (with Windows `native-tls`), **[windows-rs](https://github.com/microsoft/windows-rs)**, **[image](https://github.com/image-rs/image)**, **[serde](https://serde.rs/)**, and **[RustCrypto sha2](https://github.com/RustCrypto/hashes)**

*YouTube Music's InnerTube API is unofficial and upstream responses may change at any time. YTune is an independent project and is not affiliated with Google or YouTube.*
