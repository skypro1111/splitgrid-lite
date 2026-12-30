//! Release manifest schema and Ed25519 + SHA-256 verification.
//!
//! Each release publishes `latest.json` on GitHub Releases with per-platform
//! archive URLs, SHA-256 digests, and Ed25519 signatures over the canonical
//! string:
//!
//! ```text
//! splitgrid-lite-update-v1
//! <version>
//! <platform>
//! <sha256_lowercase_hex>
//! ```
//!
//! Because every platform entry is signed independently, macOS and Windows
//! releases can be built and merged into `latest.json` without invalidating
//! each other's signatures, while cryptographically binding version, platform,
//! and exact archive bytes.

use std::collections::BTreeMap;
use std::io;

use anyhow::{Context as _, Result, bail};
use base64::Engine as _;
use ring::signature::{ED25519, UnparsedPublicKey};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::model::store::UpdateChannel;

/// Raw 32-byte Ed25519 public key (base64) for verifying official SplitGrid Lite releases.
pub const RELEASE_PUBLIC_KEY_B64: &str = "hpxTHockqMWkJ47nekW7SHBjSBnJRUaiFJakUzeVRB8=";

/// Public GitHub Releases manifest URL for Stable (redirects to latest non-prerelease; no API rate limit).
pub const DEFAULT_MANIFEST_URL: &str = "https://github.com/skypro1111/splitgrid-lite/releases/latest/download/latest.json";

/// Public GitHub Releases manifest URL for Nightly (rolling `nightly` prerelease tag; no API rate limit).
pub const NIGHTLY_MANIFEST_URL: &str = "https://github.com/skypro1111/splitgrid-lite/releases/download/nightly/nightly.json";

/// Human-facing GitHub Releases page fallback.
pub const RELEASES_PAGE_URL: &str = "https://github.com/skypro1111/splitgrid-lite/releases";

/// Hard upper bound on downloaded update archive size (256 MiB).
pub const MAX_UPDATE_BYTES: u64 = 256 * 1024 * 1024;

/// Which release channel this binary was compiled for.
pub fn build_channel() -> UpdateChannel {
    #[cfg(feature = "nightly")]
    { UpdateChannel::Nightly }
    #[cfg(not(feature = "nightly"))]
    { UpdateChannel::Stable }
}

/// Manifest URL for the selected update channel.
pub fn manifest_url_for(channel: UpdateChannel) -> &'static str {
    match channel {
        UpdateChannel::Stable => DEFAULT_MANIFEST_URL,
        UpdateChannel::Nightly => NIGHTLY_MANIFEST_URL,
    }
}

/// Currently running SplitGrid Lite version (may include `-nightly.N` when built for Nightly).
pub fn current_version() -> &'static str {
    if let Some(v) = option_env!("SPLITGRID_BUILD_VERSION")
        && !v.is_empty()
    {
        return v;
    }
    #[cfg(feature = "nightly")]
    { concat!(env!("CARGO_PKG_VERSION"), "-nightly") }
    #[cfg(not(feature = "nightly"))]
    { env!("CARGO_PKG_VERSION") }
}

/// Whether `ver` belongs to `channel`: Stable has no prerelease; Nightly uses `-nightly` / `-nightly.<n>`.
pub fn version_matches_channel(ver: &Version, channel: UpdateChannel) -> bool {
    match channel {
        UpdateChannel::Stable => ver.pre.is_empty(),
        UpdateChannel::Nightly => {
            let pre = ver.pre.as_str();
            pre == "nightly" || pre.starts_with("nightly.")
        }
    }
}

/// Platform key in `latest.json`'s `platforms` map.
pub fn current_platform() -> &'static str {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    { "macos-aarch64" }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    { "macos-x86_64" }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    { "windows-x86_64" }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    { "windows-aarch64" }
    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "aarch64"),
    )))]
    { "unknown" }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateManifest {
    pub version: String,
    #[serde(default)]
    pub pub_date: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub release_url: String,
    #[serde(default)]
    pub platforms: BTreeMap<String, PlatformAsset>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlatformAsset {
    pub url: String,
    pub sha256: String,
    pub signature: String,
    #[serde(default)]
    pub size: Option<u64>,
}

/// A manifest entry that passed semver comparison, URL policy, and Ed25519 signature checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedRelease {
    pub version: String,
    pub notes: String,
    pub release_url: String,
    pub platform: String,
    pub asset: PlatformAsset,
}

/// Canonical message signed by `scripts/sign-manifest.mjs`.
pub fn signing_message(version: &str, platform: &str, sha256_hex: &str) -> String {
    format!("splitgrid-lite-update-v1\n{version}\n{platform}\n{}", sha256_hex.to_ascii_lowercase())
}

/// Parse a semver string, tolerating an optional leading `v`.
pub fn parse_version(raw: &str) -> Result<Version> {
    let trimmed = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    Version::parse(trimmed).with_context(|| format!("invalid version {raw:?}"))
}

/// Validate that a SHA-256 digest is 64 ASCII hex characters.
pub fn is_valid_sha256_hex(hex: &str) -> bool {
    hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Verify an Ed25519 signature (base64) against a raw 32-byte public key (base64).
pub fn verify_ed25519(pubkey_b64: &str, message: &[u8], signature_b64: &str) -> Result<()> {
    let pubkey = base64::engine::general_purpose::STANDARD.decode(pubkey_b64.trim()).context("invalid base64 public key")?;
    if pubkey.len() != 32 {
        bail!("expected 32-byte Ed25519 public key, got {} bytes", pubkey.len());
    }
    let sig = base64::engine::general_purpose::STANDARD.decode(signature_b64.trim()).context("invalid base64 signature")?;
    if sig.len() != 64 {
        bail!("expected 64-byte Ed25519 signature, got {} bytes", sig.len());
    }
    UnparsedPublicKey::new(&ED25519, &pubkey).verify(message, &sig).map_err(|_| anyhow::anyhow!("update signature verification failed"))
}

/// Validate `manifest` for `platform` against `current_ver` and `pubkey_b64` on the Stable channel.
#[cfg(test)]
pub fn verify_manifest_asset(manifest: &UpdateManifest, platform: &str, current_ver: &str, pubkey_b64: &str) -> Result<Option<VerifiedRelease>> {
    verify_manifest_asset_for_channel(manifest, platform, current_ver, UpdateChannel::Stable, UpdateChannel::Stable, pubkey_b64)
}

/// Validate `manifest` for `platform` targeting `target_channel` from a binary built on `build_channel`.
///
/// - Same channel (`target_channel == build_channel`): strictly requires `remote > local`.
/// - Cross-channel switch (`target_channel != build_channel`): allows installing the target channel's
///   signed release even when SemVer ordering differs (e.g. `0.3.4` -> `0.3.4-nightly.1` or
///   `0.3.5-nightly.1` -> `0.3.4`).
/// - Because the signed Ed25519 payload binds `<version>`, checking [`version_matches_channel`]
///   prevents a Stable release from being replayed as Nightly or vice versa.
pub fn verify_manifest_asset_for_channel(
    manifest: &UpdateManifest,
    platform: &str,
    current_ver: &str,
    running_channel: UpdateChannel,
    target_channel: UpdateChannel,
    pubkey_b64: &str,
) -> Result<Option<VerifiedRelease>> {
    let remote = parse_version(&manifest.version)?;
    let local = parse_version(current_ver)?;
    if !version_matches_channel(&remote, target_channel) {
        bail!("manifest version {remote} does not match {} channel", target_channel.label());
    }
    if running_channel == target_channel && remote <= local {
        return Ok(None);
    }
    let Some(asset) = manifest.platforms.get(platform) else {
        return Ok(None);
    };
    if !is_allowed_download_url(&asset.url) {
        bail!("refusing non-HTTPS update URL: {}", asset.url);
    }
    if !is_valid_sha256_hex(&asset.sha256) {
        bail!("invalid SHA-256 digest in update manifest");
    }
    if let Some(size) = asset.size
        && size > MAX_UPDATE_BYTES
    {
        bail!("update archive exceeds maximum allowed size ({size} bytes)");
    }
    let normalized_version = remote.to_string();
    let msg = signing_message(&normalized_version, platform, &asset.sha256);
    verify_ed25519(pubkey_b64, msg.as_bytes(), &asset.signature)?;

    let release_url = if is_allowed_download_url(&manifest.release_url) {
        manifest.release_url.clone()
    } else {
        format!("{RELEASES_PAGE_URL}/tag/v{normalized_version}")
    };

    Ok(Some(VerifiedRelease {
        version: normalized_version,
        notes: manifest.notes.trim().to_owned(),
        release_url,
        platform: platform.to_owned(),
        asset: PlatformAsset {
            url: asset.url.clone(),
            sha256: asset.sha256.to_ascii_lowercase(),
            signature: asset.signature.clone(),
            size: asset.size,
        },
    }))
}

fn is_allowed_download_url(url: &str) -> bool {
    url.starts_with("https://")
}

pub fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Format a byte count into a compact human-readable label (e.g. `12.4 MB`).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    if bytes as f64 >= MB {
        format!("{:.1} MB", bytes as f64 / MB)
    } else if bytes as f64 >= KB {
        format!("{:.0} KB", bytes as f64 / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Copy from `reader` into `writer` while updating `hasher`, enforcing `max_bytes`,
/// and invoking `on_progress(downloaded)`.
pub fn copy_and_hash<R: io::Read, W: io::Write>(mut reader: R, mut writer: W, max_bytes: u64, mut on_progress: impl FnMut(u64)) -> Result<String> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf).context("reading update stream")?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > max_bytes {
            bail!("update download exceeded limit ({max_bytes} bytes)");
        }
        hasher.update(&buf[..n]);
        writer.write_all(&buf[..n]).context("writing update archive")?;
        on_progress(total);
    }
    writer.flush().context("flushing update archive")?;
    Ok(hex_lower(&hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair as _};

    fn test_keypair() -> (Ed25519KeyPair, String) {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let pub_b64 = base64::engine::general_purpose::STANDARD.encode(pair.public_key().as_ref());
        (pair, pub_b64)
    }

    fn signed_manifest(pair: &Ed25519KeyPair, version: &str, platform: &str, sha256: &str, url: &str) -> UpdateManifest {
        let msg = signing_message(version, platform, sha256);
        let sig = base64::engine::general_purpose::STANDARD.encode(pair.sign(msg.as_bytes()).as_ref());
        let mut platforms = BTreeMap::new();
        platforms.insert(
            platform.to_owned(),
            PlatformAsset { url: url.to_owned(), sha256: sha256.to_owned(), signature: sig, size: Some(1024) },
        );
        UpdateManifest {
            version: version.to_owned(),
            pub_date: "2026-12-29T00:00:00Z".into(),
            notes: "Bug fixes".into(),
            release_url: format!("https://github.com/skypro1111/splitgrid-lite/releases/tag/v{version}"),
            platforms,
        }
    }

    #[test]
    fn embedded_public_key_is_valid_32_bytes() {
        let decoded = base64::engine::general_purpose::STANDARD.decode(RELEASE_PUBLIC_KEY_B64).unwrap();
        assert_eq!(decoded.len(), 32);
    }

    #[test]
    fn verifies_node_crypto_ed25519_vector() {
        // Test vector generated with scripts/sign-manifest.mjs's Node.js `node:crypto` Ed25519 flow
        // using a throwaway test keypair (proving byte-for-byte Node <-> ring interop).
        let pub_b64 = "8oVOPD7cy4D63XnXD1DD2Y+91fl1JLp/yae9LummOjg=";
        let sha = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let sig = "mfTl0fknEgvK9FdihS+hpP/4in+1fpGemn5LW42TbjSjydeTLAp1UkSMT0lpMmBTPAw9O5bfNtG87iVCLLVPDQ==";
        let mut platforms = BTreeMap::new();
        platforms.insert(
            "windows-x86_64".into(),
            PlatformAsset {
                url: "https://github.com/skypro1111/splitgrid-lite/releases/download/v0.3.0/SplitGrid-Lite-0.3.0-windows-x64.zip".into(),
                sha256: sha.into(),
                signature: sig.into(),
                size: Some(42),
            },
        );
        let manifest = UpdateManifest {
            version: "0.3.0".into(),
            pub_date: "2026-12-29T00:00:00Z".into(),
            notes: String::new(),
            release_url: String::new(),
            platforms,
        };
        let verified = verify_manifest_asset(&manifest, "windows-x86_64", "0.2.0", pub_b64).unwrap().unwrap();
        assert_eq!(verified.version, "0.3.0");
        assert_eq!(verified.release_url, "https://github.com/skypro1111/splitgrid-lite/releases/tag/v0.3.0");
    }

    #[test]
    fn verifies_newer_signed_release() {
        let (pair, pub_b64) = test_keypair();
        let sha = "a".repeat(64);
        let m = signed_manifest(&pair, "0.3.0", "macos-aarch64", &sha, "https://example.com/app.zip");
        let verified = verify_manifest_asset(&m, "macos-aarch64", "0.2.0", &pub_b64).unwrap().unwrap();
        assert_eq!(verified.version, "0.3.0");
        assert_eq!(verified.asset.sha256, sha);
    }

    #[test]
    fn ignores_same_or_older_version() {
        let (pair, pub_b64) = test_keypair();
        let sha = "b".repeat(64);
        let same = signed_manifest(&pair, "0.2.0", "macos-aarch64", &sha, "https://example.com/app.zip");
        assert!(verify_manifest_asset(&same, "macos-aarch64", "0.2.0", &pub_b64).unwrap().is_none());

        let older = signed_manifest(&pair, "0.1.9", "macos-aarch64", &sha, "https://example.com/app.zip");
        assert!(verify_manifest_asset(&older, "macos-aarch64", "0.2.0", &pub_b64).unwrap().is_none());
    }

    #[test]
    fn rejects_tampered_signature_version_platform_or_hash() {
        let (pair, pub_b64) = test_keypair();
        let sha = "c".repeat(64);
        let mut m = signed_manifest(&pair, "0.3.0", "macos-aarch64", &sha, "https://example.com/app.zip");

        // Tamper SHA-256
        m.platforms.get_mut("macos-aarch64").unwrap().sha256 = "d".repeat(64);
        assert!(verify_manifest_asset(&m, "macos-aarch64", "0.2.0", &pub_b64).is_err());

        // Tamper version
        let mut m2 = signed_manifest(&pair, "0.3.0", "macos-aarch64", &sha, "https://example.com/app.zip");
        m2.version = "0.3.1".into();
        assert!(verify_manifest_asset(&m2, "macos-aarch64", "0.2.0", &pub_b64).is_err());

        // Swap entry to another platform
        let mut m3 = signed_manifest(&pair, "0.3.0", "macos-aarch64", &sha, "https://example.com/app.zip");
        let entry = m3.platforms.remove("macos-aarch64").unwrap();
        m3.platforms.insert("windows-x86_64".into(), entry);
        assert!(verify_manifest_asset(&m3, "windows-x86_64", "0.2.0", &pub_b64).is_err());

        // Wrong public key
        let (_, other_pub) = test_keypair();
        let m4 = signed_manifest(&pair, "0.3.0", "macos-aarch64", &sha, "https://example.com/app.zip");
        assert!(verify_manifest_asset(&m4, "macos-aarch64", "0.2.0", &other_pub).is_err());
    }

    #[test]
    fn rejects_non_https_url() {
        let (pair, pub_b64) = test_keypair();
        let sha = "e".repeat(64);
        let m = signed_manifest(&pair, "0.3.0", "windows-x86_64", &sha, "http://example.com/app.zip");
        assert!(verify_manifest_asset(&m, "windows-x86_64", "0.2.0", &pub_b64).is_err());
    }

    #[test]
    fn copy_and_hash_enforces_size_limit_and_matches_sha256() {
        let payload = b"splitgrid-lite-archive-bytes";
        let mut sink = Vec::new();
        let mut last = 0;
        let digest = copy_and_hash(&payload[..], &mut sink, 1024, |n| last = n).unwrap();
        assert_eq!(sink, payload);
        assert_eq!(last, payload.len() as u64);

        let expected = hex_lower(&Sha256::digest(payload));
        assert_eq!(digest, expected);

        let mut sink2 = Vec::new();
        assert!(copy_and_hash(&payload[..], &mut sink2, 4, |_| {}).is_err());
    }

    #[test]
    fn channel_switching_allows_stable_to_nightly_and_back_while_rejecting_mismatched_channel() {
        let (pair, pub_b64) = test_keypair();
        let sha = "f".repeat(64);
        let nightly = signed_manifest(&pair, "0.3.4-nightly.1", "macos-aarch64", &sha, "https://example.com/nightly.zip");
        let stable = signed_manifest(&pair, "0.3.4", "macos-aarch64", &sha, "https://example.com/stable.zip");

        // Stable 0.3.4 -> Nightly 0.3.4-nightly.1 (allowed even though SemVer prerelease < release).
        let to_nightly = verify_manifest_asset_for_channel(&nightly, "macos-aarch64", "0.3.4", UpdateChannel::Stable, UpdateChannel::Nightly, &pub_b64)
            .unwrap()
            .unwrap();
        assert_eq!(to_nightly.version, "0.3.4-nightly.1");

        // Nightly 0.3.5-nightly.1 -> Stable 0.3.4 (explicit downgrade back to Stable allowed).
        let to_stable = verify_manifest_asset_for_channel(&stable, "macos-aarch64", "0.3.5-nightly.1", UpdateChannel::Nightly, UpdateChannel::Stable, &pub_b64)
            .unwrap()
            .unwrap();
        assert_eq!(to_stable.version, "0.3.4");

        // Same channel Nightly: newer nightly offered, same or older ignored.
        let nightly2 = signed_manifest(&pair, "0.3.4-nightly.2", "macos-aarch64", &sha, "https://example.com/nightly2.zip");
        assert!(
            verify_manifest_asset_for_channel(&nightly2, "macos-aarch64", "0.3.4-nightly.1", UpdateChannel::Nightly, UpdateChannel::Nightly, &pub_b64)
                .unwrap()
                .is_some()
        );
        assert!(
            verify_manifest_asset_for_channel(&nightly, "macos-aarch64", "0.3.4-nightly.1", UpdateChannel::Nightly, UpdateChannel::Nightly, &pub_b64)
                .unwrap()
                .is_none()
        );

        // Channel mismatch rejected even with a valid signature.
        assert!(verify_manifest_asset_for_channel(&nightly, "macos-aarch64", "0.3.3", UpdateChannel::Stable, UpdateChannel::Stable, &pub_b64).is_err());
        assert!(verify_manifest_asset_for_channel(&stable, "macos-aarch64", "0.3.4-nightly.1", UpdateChannel::Nightly, UpdateChannel::Nightly, &pub_b64).is_err());
    }
}
