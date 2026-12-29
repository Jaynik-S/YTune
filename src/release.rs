//! Anonymous GitHub Releases update checks and verified binary downloads.
use crate::net;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
};

const MAX_METADATA_BYTES: u64 = 256 * 1024;
const MAX_ASSET_BYTES: u64 = 16 * 1024 * 1024;
const CHUNK_BYTES: usize = 32 * 1024;

#[derive(Debug)]
pub struct Release {
    pub build: u64,
    pub sha256: String,
    size: u64,
    url: String,
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    size: u64,
    digest: Option<String>,
    #[serde(default)]
    state: Option<String>,
}

pub fn installed_build() -> u64 {
    option_env!("PEARLITE_BUILD")
        .and_then(parse_build_number)
        .unwrap_or(0)
}

pub fn repository() -> Option<&'static str> {
    option_env!("PEARLITE_REPOSITORY").filter(|s| valid_repository(s))
}

pub fn check() -> Result<Option<Release>> {
    let repo = repository().context(
        "Updates are unavailable in this local build (PEARLITE_REPOSITORY is not configured).",
    )?;
    let asset = target_asset()?;
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let http = net::agent(15, 0);
    let body = http
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
        .context("Could not check GitHub releases")?
        .into_body()
        .with_config()
        .limit(MAX_METADATA_BYTES)
        .read_to_vec()
        .context("Release metadata is too large or unreadable")?;
    parse_release(&body, repo, asset, installed_build())
}

pub fn download(release: &Release, path: &Path) -> Result<()> {
    ensure!(
        release.size > 0 && release.size <= MAX_ASSET_BYTES,
        "Release size is out of bounds"
    );
    ensure!(
        is_sha256_hex(&release.sha256),
        "Release SHA-256 digest is invalid"
    );
    ensure!(
        release.url.starts_with("https://github.com/"),
        "Unexpected release download URL"
    );

    save_new_file(path, |file| {
        let http = net::agent(120, 4);
        let response = http
            .get(&release.url)
            .header("Accept-Encoding", "identity")
            .call()
            .context("Could not download release")?;

        let is_identity = response
            .headers()
            .get("content-encoding")
            .and_then(|v| v.to_str().ok())
            .is_none_or(|v| v.eq_ignore_ascii_case("identity"));
        if is_identity && let Some(len) = response.body().content_length() {
            ensure!(len <= MAX_ASSET_BYTES, "Release download exceeds 16 MiB");
            ensure!(
                len == release.size,
                "Release download size mismatch (expected {}, got {len})",
                release.size
            );
        }

        let reader = response
            .into_body()
            .into_with_config()
            .limit(release.size)
            .reader();
        write_verified(reader, release.size, &release.sha256, file)
    })
}

fn target_asset() -> Result<&'static str> {
    if cfg!(target_arch = "aarch64") {
        Ok("pearlite-windows-arm64.exe")
    } else if cfg!(target_arch = "x86_64") {
        Ok("pearlite-windows-x64.exe")
    } else {
        bail!("Updates are only available for Windows ARM64 and x64.")
    }
}

fn valid_repository(s: &str) -> bool {
    let Some((owner, repo)) = s.split_once('/') else {
        return false;
    };
    if repo.contains('/') {
        return false;
    }
    let valid_owner = (1..=39).contains(&owner.len())
        && !owner.starts_with('-')
        && !owner.ends_with('-')
        && owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    let valid_repo = (1..=100).contains(&repo.len())
        && repo != "."
        && repo != ".."
        && repo
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    valid_owner && valid_repo
}

fn parse_build_number(s: &str) -> Option<u64> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

fn parse_tag(tag: &str) -> Result<u64> {
    let digits = tag
        .strip_prefix("build-")
        .context("Latest release tag must match build-N")?;
    ensure!(
        !digits.starts_with('0'),
        "Latest release tag must not have leading zeros"
    );
    parse_build_number(digits)
        .filter(|&n| n > 0)
        .context("Latest release tag must match build-N with a positive integer")
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn parse_sha256_digest(digest: &str) -> Result<String> {
    let hex = digest
        .strip_prefix("sha256:")
        .context("Release asset is missing a SHA-256 digest")?;
    ensure!(
        is_sha256_hex(hex),
        "Release asset has an invalid SHA-256 digest"
    );
    Ok(hex.to_ascii_lowercase())
}

fn pinned_download_url(repo: &str, build: u64, asset: &str) -> String {
    format!("https://github.com/{repo}/releases/download/build-{build}/{asset}")
}

fn parse_release(
    body: &[u8],
    repo: &str,
    asset_name: &str,
    installed: u64,
) -> Result<Option<Release>> {
    ensure!(
        body.len() as u64 <= MAX_METADATA_BYTES,
        "Release metadata exceeds size limit"
    );
    let meta: ApiRelease =
        serde_json::from_slice(body).context("Invalid GitHub release metadata")?;
    ensure!(
        !meta.draft && !meta.prerelease,
        "Latest release is not a stable release"
    );
    let build = parse_tag(&meta.tag_name)?;
    if build <= installed {
        return Ok(None);
    }

    let mut matches = meta.assets.iter().filter(|a| a.name == asset_name);
    let asset = matches
        .next()
        .with_context(|| format!("Release build-{build} is missing {asset_name}"))?;
    ensure!(
        matches.next().is_none(),
        "Release build-{build} contains duplicate {asset_name} assets"
    );
    ensure!(
        asset.state.as_deref().is_none_or(|s| s == "uploaded"),
        "Release asset {asset_name} is not fully uploaded"
    );
    ensure!(
        asset.size > 0 && asset.size <= MAX_ASSET_BYTES,
        "Release asset {asset_name} size is out of bounds"
    );
    let digest = asset
        .digest
        .as_deref()
        .context("Release asset is missing a SHA-256 digest")?;
    let sha256 = parse_sha256_digest(digest)?;

    Ok(Some(Release {
        build,
        sha256,
        size: asset.size,
        url: pinned_download_url(repo, build, asset_name),
    }))
}

fn save_new_file(path: &Path, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .context("Could not create release download file")?;
    let result = write(&mut file);
    drop(file);
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}

fn write_verified<R: Read>(
    mut reader: R,
    expected_size: u64,
    expected_sha256: &str,
    file: &mut File,
) -> Result<()> {
    ensure!(
        expected_size > 0 && expected_size <= MAX_ASSET_BYTES,
        "Release size is out of bounds"
    );
    ensure!(
        is_sha256_hex(expected_sha256),
        "Release SHA-256 digest is invalid"
    );

    let mut hasher = Sha256::new();
    let mut buf = [0u8; CHUNK_BYTES];
    let mut total = 0u64;
    loop {
        let n = reader
            .read(&mut buf)
            .context("Could not read release data")?;
        if n == 0 {
            break;
        }
        total = total
            .checked_add(n as u64)
            .context("Release size overflow")?;
        ensure!(total <= MAX_ASSET_BYTES, "Release download exceeds 16 MiB");
        ensure!(
            total <= expected_size,
            "Release download exceeds expected size ({expected_size} bytes)"
        );
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])
            .context("Could not write release data")?;
    }
    ensure!(
        total == expected_size,
        "Release download size mismatch (expected {expected_size}, got {total})"
    );
    let actual = format!("{:x}", hasher.finalize());
    ensure!(
        actual.eq_ignore_ascii_case(expected_sha256),
        "Release download checksum mismatch"
    );
    file.flush().context("Could not flush release file")?;
    file.sync_all().context("Could not sync release file")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    fn sha256_hex(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    fn temp_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("pear-release-{}-{name}", fastrand::u64(..)))
    }

    #[test]
    fn validates_repository_format() {
        for valid in ["octocat/hello-world", "my-org/pear.lite_2", "a/b"] {
            assert!(valid_repository(valid), "expected valid: {valid}");
        }
        for invalid in [
            "",
            "owner",
            "owner/",
            "/repo",
            "a/b/c",
            "-owner/repo",
            "owner-/repo",
            "owner/.",
            "owner/..",
            "owner/repo?x=1",
            "owner/repo#frag",
            "owner/repo ",
            " owner/repo",
            "owner/repo\\x",
        ] {
            assert!(!valid_repository(invalid), "expected invalid: {invalid}");
        }
    }

    #[test]
    fn parses_monotonic_build_tags() {
        assert_eq!(parse_tag("build-1").unwrap(), 1);
        assert_eq!(parse_tag("build-9").unwrap(), 9);
        assert_eq!(parse_tag("build-10").unwrap(), 10);
        assert!(parse_tag("build-10").unwrap() > parse_tag("build-9").unwrap());

        for bad in [
            "",
            "v1.0.0",
            "build-",
            "build-0",
            "build-01",
            "build-+1",
            "build-1a",
            "build-1-rc1",
        ] {
            assert!(parse_tag(bad).is_err(), "expected error for {bad}");
        }

        assert_eq!(parse_build_number("0"), Some(0));
        assert_eq!(parse_build_number("42"), Some(42));
        assert_eq!(parse_build_number("+42"), None);
        assert_eq!(parse_build_number(""), None);
    }

    #[test]
    fn parses_release_and_pins_download_url() {
        let digest = sha256_hex(b"binary");
        let upper_digest = digest.to_ascii_uppercase();
        let json = serde_json::json!({
            "tag_name": "build-10",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": "pearlite-windows-x64.exe",
                    "size": 6,
                    "state": "uploaded",
                    "digest": format!("sha256:{upper_digest}"),
                    "browser_download_url": "https://evil.example/payload.exe"
                },
                {
                    "name": "pearlite-windows-arm64.exe",
                    "size": 6,
                    "state": "uploaded",
                    "digest": format!("sha256:{digest}")
                }
            ]
        });
        let body = serde_json::to_vec(&json).unwrap();

        let rel = parse_release(&body, "org/pearlite", "pearlite-windows-x64.exe", 9)
            .unwrap()
            .unwrap();
        assert_eq!(rel.build, 10);
        assert_eq!(rel.sha256, digest);
        assert_eq!(rel.size, 6);
        assert_eq!(
            rel.url,
            "https://github.com/org/pearlite/releases/download/build-10/pearlite-windows-x64.exe"
        );

        assert!(
            parse_release(&body, "org/pearlite", "pearlite-windows-x64.exe", 10)
                .unwrap()
                .is_none()
        );
        assert!(
            parse_release(&body, "org/pearlite", "pearlite-windows-x64.exe", 12)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn rejects_invalid_release_metadata() {
        let digest = format!("sha256:{}", sha256_hex(b"ok"));
        let cases = [
            serde_json::json!({
                "tag_name": "build-5",
                "draft": true,
                "assets": []
            }),
            serde_json::json!({
                "tag_name": "build-5",
                "prerelease": true,
                "assets": []
            }),
            serde_json::json!({
                "tag_name": "v5",
                "assets": []
            }),
            serde_json::json!({
                "tag_name": "build-5",
                "assets": [{ "name": "pearlite-windows-arm64.exe", "size": 2, "digest": digest }]
            }),
            serde_json::json!({
                "tag_name": "build-5",
                "assets": [{ "name": "pearlite-windows-x64.exe", "size": 2, "state": "starter", "digest": digest }]
            }),
            serde_json::json!({
                "tag_name": "build-5",
                "assets": [{ "name": "pearlite-windows-x64.exe", "size": 2 }]
            }),
            serde_json::json!({
                "tag_name": "build-5",
                "assets": [{ "name": "pearlite-windows-x64.exe", "size": 2, "digest": "sha512:abc" }]
            }),
            serde_json::json!({
                "tag_name": "build-5",
                "assets": [{ "name": "pearlite-windows-x64.exe", "size": 2, "digest": "sha256:nothex" }]
            }),
            serde_json::json!({
                "tag_name": "build-5",
                "assets": [{ "name": "pearlite-windows-x64.exe", "size": 0, "digest": digest }]
            }),
            serde_json::json!({
                "tag_name": "build-5",
                "assets": [{ "name": "pearlite-windows-x64.exe", "size": MAX_ASSET_BYTES + 1, "digest": digest }]
            }),
            serde_json::json!({
                "tag_name": "build-5",
                "assets": [
                    { "name": "pearlite-windows-x64.exe", "size": 2, "digest": digest },
                    { "name": "pearlite-windows-x64.exe", "size": 2, "digest": digest }
                ]
            }),
        ];
        for case in cases {
            let body = serde_json::to_vec(&case).unwrap();
            assert!(
                parse_release(&body, "org/pearlite", "pearlite-windows-x64.exe", 1).is_err(),
                "expected error for {case}"
            );
        }
    }

    #[test]
    fn streams_valid_download_and_cleans_up_on_errors() {
        let payload = b"pearlite-binary-fixture";
        let digest = sha256_hex(payload);

        let ok_path = temp_path("ok.exe");
        save_new_file(&ok_path, |file| {
            write_verified(&payload[..], payload.len() as u64, &digest, file)
        })
        .unwrap();
        assert_eq!(fs::read(&ok_path).unwrap(), payload);
        fs::remove_file(&ok_path).unwrap();

        // Existing path must fail without removing or modifying it.
        let existing = temp_path("existing.exe");
        fs::write(&existing, b"keep-me").unwrap();
        assert!(
            save_new_file(&existing, |file| {
                write_verified(&payload[..], payload.len() as u64, &digest, file)
            })
            .is_err()
        );
        assert_eq!(fs::read(&existing).unwrap(), b"keep-me");
        fs::remove_file(&existing).unwrap();

        // Wrong checksum deletes own partial file.
        let bad_hash = temp_path("bad-hash.exe");
        let wrong_digest = "0".repeat(64);
        assert!(
            save_new_file(&bad_hash, |file| {
                write_verified(&payload[..], payload.len() as u64, &wrong_digest, file)
            })
            .is_err()
        );
        assert!(!bad_hash.exists());

        // Truncated stream deletes own partial file.
        let short_path = temp_path("short.exe");
        assert!(
            save_new_file(&short_path, |file| {
                write_verified(
                    &payload[..payload.len() - 1],
                    payload.len() as u64,
                    &digest,
                    file,
                )
            })
            .is_err()
        );
        assert!(!short_path.exists());

        // Oversized stream deletes own partial file.
        let long_path = temp_path("long.exe");
        let mut longer = payload.to_vec();
        longer.push(b'!');
        assert!(
            save_new_file(&long_path, |file| {
                write_verified(&longer[..], payload.len() as u64, &digest, file)
            })
            .is_err()
        );
        assert!(!long_path.exists());

        // Read error mid-stream deletes own partial file.
        struct FailAfter<'a>(&'a [u8], bool);
        impl Read for FailAfter<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if !self.1 {
                    self.1 = true;
                    let n = self.0.len().min(buf.len());
                    buf[..n].copy_from_slice(&self.0[..n]);
                    Ok(n)
                } else {
                    Err(io::Error::new(io::ErrorKind::ConnectionReset, "boom"))
                }
            }
        }
        let err_path = temp_path("io-err.exe");
        assert!(
            save_new_file(&err_path, |file| {
                write_verified(
                    FailAfter(&payload[..5], false),
                    payload.len() as u64,
                    &digest,
                    file,
                )
            })
            .is_err()
        );
        assert!(!err_path.exists());
    }

    #[test]
    fn enforces_max_asset_cap_and_rejects_oversized_metadata() {
        let huge = vec![b' '; MAX_METADATA_BYTES as usize + 1];
        assert!(parse_release(&huge, "org/pearlite", "pearlite-windows-x64.exe", 0).is_err());

        let path = temp_path("too-big.exe");
        let digest = "a".repeat(64);
        assert!(
            save_new_file(&path, |file| {
                write_verified(io::empty(), MAX_ASSET_BYTES + 1, &digest, file)
            })
            .is_err()
        );
        assert!(!path.exists());
    }
}
