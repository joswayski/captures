//! Installed Preview acquisition using the existing Tauri-compatible manifest.
//! Unlike development manifests, latest.json is not itself signed. Only verified
//! artifact bytes, including their signed version/target filename, can install.
#[cfg(target_os = "linux")]
pub mod appimage;
pub mod delta;
pub mod recovery;

#[cfg(all(test, windows))]
mod windows_tests;

use super::*;
use std::{
    fs, io,
    process::{Command, Stdio},
};

const ENDPOINTS: [&str; 2] = [
    "https://captur.es/api/updates/preview",
    "https://github.com/joswayski/captures/releases/download/preview/latest.json",
];
const STAGING_ENDPOINTS: [&str; 1] = [match crate::preview_channel::staging_feed() {
    Some(feed) => feed,
    None => "",
}];

/// The installed build's feed: a staging build's own feed, else the public one.
/// Updates and startup repairs both read it.
fn endpoints() -> &'static [&'static str] {
    if crate::preview_channel::staging_feed().is_some() {
        &STAGING_ENDPOINTS
    } else {
        &ENDPOINTS
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InstallTarget {
    Mac { app: PathBuf },
    Windows { executable: PathBuf },
    AppImage { path: PathBuf },
    Manual,
}

impl InstallTarget {
    fn current() -> Result<Self, Error> {
        let executable = std::env::current_exe()?;
        #[cfg(target_os = "macos")]
        {
            let app = executable
                .parent()
                .and_then(Path::parent)
                .and_then(Path::parent)
                .filter(|app| app.extension().is_some_and(|ext| ext == "app"))
                .ok_or(Error::Configuration(
                    "updates require an installed app bundle",
                ))?;
            Ok(Self::Mac {
                app: app.to_owned(),
            })
        }
        #[cfg(windows)]
        {
            Ok(Self::Windows { executable })
        }
        #[cfg(target_os = "linux")]
        {
            let _ = executable;
            match std::env::var_os("APPIMAGE") {
                Some(path) if Path::new(&path).is_absolute() => {
                    Ok(Self::AppImage { path: path.into() })
                }
                _ => Ok(Self::Manual),
            }
        }
    }

    pub fn installable(&self) -> bool {
        !matches!(self, Self::Manual)
    }
}

pub struct Client {
    endpoints: Vec<Url>,
    key: PublicKey,
    mldsa_key: Option<MldsaPublicKey>,
    renderer: Renderer,
    target: Target,
    current: Version,
    installation: InstallTarget,
    /// Last `(endpoint_index, etag, manifest_bytes)` so periodic update polls
    /// send `If-None-Match` and receive empty `304 Not Modified` responses.
    etag_cache: std::sync::Mutex<Option<(usize, String, Vec<u8>)>>,
}

#[derive(Deserialize)]
struct Manifest {
    version: String,
    notes: Option<String>,
    platforms: BTreeMap<String, Asset>,
    #[serde(default)]
    changelog: Vec<ChangelogEntry>,
}

/// One release in `latest.json`'s `changelog`, newest first.
#[derive(Deserialize)]
struct ChangelogEntry {
    version: String,
    #[serde(default)]
    display_version: Option<String>,
    #[serde(default)]
    notes: Option<String>,
}

/// Shipping `stacked_changelog`: the releases after `current` through
/// `latest`, newest first. Entries that fail to parse are skipped.
fn stacked_changelog(
    entries: Vec<ChangelogEntry>,
    current: &Version,
    latest: &Version,
) -> Vec<crate::update_notice::ChangelogEntry> {
    let mut stacked: Vec<_> = entries
        .into_iter()
        .filter_map(|entry| {
            let version = Version::parse(entry.version.trim()).ok()?;
            (version > *current && version <= *latest).then(|| {
                (
                    version,
                    crate::update_notice::ChangelogEntry {
                        display_version: entry
                            .display_version
                            .filter(|value| !value.trim().is_empty())
                            .unwrap_or_else(|| super::display_version(&entry.version)),
                        version: entry.version,
                        notes: entry.notes.filter(|notes| !notes.trim().is_empty()),
                    },
                )
            })
        })
        .collect();
    stacked.sort_by(|a, b| b.0.cmp(&a.0));
    stacked.into_iter().map(|(_, entry)| entry).collect()
}

#[derive(Deserialize)]
struct Asset {
    url: String,
    signature: String,
    size: Option<u64>,
    /// Parsed leniently by [`delta::select`]; see [`delta`].
    #[serde(default)]
    patches: serde_json::Value,
}

pub struct Pending {
    pub info: ReleaseInfo,
    url: Url,
    signature: String,
    key: PublicKey,
    mldsa_key: Option<MldsaPublicKey>,
    installation: InstallTarget,
    patch: Option<delta::Offer>,
    full_size: u64,
    current: Version,
}

pub struct Download {
    directory: tempfile::TempDir,
    request: InstallRequest,
    pub sha256: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct InstallRequest {
    version: String,
    target: Target,
    signature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mldsa65_signature: Option<String>,
    installation: InstallTarget,
    executable: PathBuf,
    preferences_visible: bool,
    #[serde(default)]
    preview_artifact_ids: Vec<String>,
    #[serde(default)]
    capture_windows: Vec<super::RestartCaptureWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preferences_stacking: Option<super::WindowStacking>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    capture_stacking: BTreeMap<String, super::WindowStacking>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    window_frames: BTreeMap<String, super::WindowFrame>,
    #[serde(default)]
    recovery: Option<recovery::InstallationCheck>,
    /// The installed version a verified `patch` in the request folder starts
    /// from; without it, `artifact` holds the full download.
    #[serde(default)]
    patch: Option<String>,
    /// Installed as Captures quit: replace the package without reopening it.
    /// The previous package stays (listed in [`QUIT_INSTALL`]) until the new
    /// version's next launch starts healthy.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    on_quit: bool,
}

/// A quit install's record: the version it installed and the previous
/// package files to remove once that version has started healthy.
const QUIT_INSTALL: &str = "quit-install.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct QuitInstall {
    version: String,
    previous: Vec<PathBuf>,
}

pub fn artifact_name(target: Target, version: &str) -> String {
    let suffix = match target {
        Target::MacArm64 | Target::MacX64 => ".app.tar.gz",
        Target::WindowsX64 => "-setup.exe",
        Target::LinuxX64 => ".AppImage",
    };
    format!("Captures-{version}-{}{suffix}", target.as_str())
}

impl Client {
    pub fn installed(renderer: Renderer) -> Result<Self, Error> {
        let current = crate::preview_channel::version()
            .ok_or(Error::Configuration("not an installed release build"))?;
        if !crate::preview_channel::updates_enabled() {
            return Err(Error::Configuration("updates are off in test installs"));
        }
        let key = crate::preview_channel::public_key()
            .ok_or(Error::Configuration("updater public key is missing"))?;
        let mut client = Self::new(
            endpoints(),
            key,
            renderer,
            Target::current_host().ok_or(Error::Target)?,
            current,
            InstallTarget::current()?,
        )?;
        if let Some(mldsa_key) = crate::preview_channel::mldsa_public_key() {
            client = client.with_mldsa_public_key(mldsa_key)?;
        }
        Ok(client)
    }

    pub(super) fn new(
        endpoints: &[&str],
        key: &str,
        renderer: Renderer,
        target: Target,
        current: &str,
        installation: InstallTarget,
    ) -> Result<Self, Error> {
        let endpoints = endpoints
            .iter()
            .map(|endpoint| {
                let url = Url::parse(endpoint).map_err(|_| Error::Manifest)?;
                validate_url(&url, cfg!(test) && is_loopback(&url))?;
                Ok(url)
            })
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(Self {
            endpoints,
            key: PublicKey::decode(key).map_err(|_| Error::Signature)?,
            mldsa_key: None,
            renderer,
            target,
            current: Version::parse(current).map_err(|_| Error::Version)?,
            installation,
            etag_cache: std::sync::Mutex::new(None),
        })
    }

    fn with_mldsa_public_key(mut self, public_key: &str) -> Result<Self, Error> {
        self.mldsa_key = Some(decode_mldsa_public_key(public_key)?);
        Ok(self)
    }

    pub fn current_version(&self) -> String {
        self.current.to_string()
    }
    pub fn installable(&self) -> bool {
        self.installation.installable()
    }

    /// A client per check, kept only by the `Pending` update it finds: a
    /// blocking client keeps a runtime thread alive as long as it lives, and
    /// checks five minutes apart never reuse its pooled connections (90 s idle
    /// timeout) anyway.
    fn http() -> Result<reqwest::blocking::Client, Error> {
        http_client(Policy::custom(|attempt| {
            if attempt.previous().len() >= 5
                || validate_url(attempt.url(), cfg!(test) && is_loopback(attempt.url())).is_err()
            {
                attempt.error("unsafe update redirect")
            } else {
                attempt.follow()
            }
        }))
    }

    pub fn check(&self, cancel: &CancelToken) -> Result<Option<Pending>, Error> {
        let http = Self::http()?;
        let mut last_error = Error::Network(None);
        for (endpoint_idx, endpoint) in self.endpoints.iter().enumerate() {
            let cached_for_endpoint = self
                .etag_cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_ref()
                .filter(|(idx, _, _)| *idx == endpoint_idx)
                .map(|(_, etag, bytes)| (etag.clone(), bytes.clone()));
            let cached_etag = cached_for_endpoint.as_ref().map(|(etag, _)| etag.as_str());
            let (fetched, response_etag) = match fetch_metadata_conditional(
                &http,
                endpoint,
                MAX_MANIFEST_BYTES,
                cached_etag,
                cancel,
            ) {
                Ok(result) => result,
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(error) => {
                    last_error = error;
                    continue;
                }
            };
            let (bytes, fresh_bytes) = match fetched {
                Some(bytes) => (bytes, true),
                None => match cached_for_endpoint {
                    Some((_, cached_bytes)) => (cached_bytes, false),
                    None => {
                        last_error = Error::Network(None);
                        continue;
                    }
                },
            };
            let manifest: Manifest = match serde_json::from_slice(&bytes) {
                Ok(manifest) => manifest,
                Err(_) => {
                    last_error = Error::Manifest;
                    continue;
                }
            };
            let version = match Version::parse(&manifest.version) {
                Ok(version) => version,
                Err(_) => {
                    last_error = Error::Version;
                    continue;
                }
            };
            if fresh_bytes {
                let mut cache = self
                    .etag_cache
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(etag) = response_etag {
                    *cache = Some((endpoint_idx, etag, bytes));
                } else if cache
                    .as_ref()
                    .is_some_and(|(idx, _, _)| *idx == endpoint_idx)
                {
                    *cache = None;
                }
            }
            if version <= self.current {
                return Ok(None);
            }
            let platform = match self.target {
                Target::MacArm64 => "darwin-aarch64",
                Target::MacX64 => "darwin-x86_64",
                Target::WindowsX64 => "windows-x86_64",
                Target::LinuxX64 => "linux-x86_64",
            };
            let asset = manifest.platforms.get(platform).ok_or(Error::Target)?;
            let url = Url::parse(&asset.url).map_err(|_| Error::Manifest)?;
            validate_url(&url, cfg!(test) && is_loopback(&url))?;
            if asset.signature.len() as u64 > MAX_SIGNATURE_BYTES {
                return Err(Error::Signature);
            }
            let size = asset.size.unwrap_or(0);
            if size > MAX_ARTIFACT_BYTES {
                return Err(Error::Size);
            }
            let patch = delta::select(&asset.patches, &self.current, size, &self.installation);
            return Ok(Some(Pending {
                info: ReleaseInfo {
                    renderer: self.renderer,
                    target: self.target,
                    version: version.to_string(),
                    notes: manifest.notes,
                    // What this update downloads, the patch when one applies.
                    size: patch.as_ref().map_or(size, |patch| patch.size),
                    changelog: stacked_changelog(manifest.changelog, &self.current, &version),
                },
                url,
                signature: asset.signature.clone(),
                key: self.key.clone(),
                mldsa_key: self.mldsa_key.clone(),
                installation: self.installation.clone(),
                patch,
                full_size: size,
                current: self.current.clone(),
            }));
        }
        Err(last_error)
    }
}

impl Pending {
    pub fn download(
        &self,
        directory: &Path,
        cancel: &CancelToken,
        progress: impl FnMut(u64, u64),
    ) -> Result<Download, Error> {
        self.download_verifying(directory, cancel, progress, || {})
    }

    /// [`Pending::download`], reporting `verifying` once every byte has
    /// arrived and before the signature and hash checks run. A listed patch
    /// from this installation is tried first; any failure except cancellation
    /// downloads the full artifact instead, restarting progress at its size.
    pub fn download_verifying(
        &self,
        directory: &Path,
        cancel: &CancelToken,
        mut progress: impl FnMut(u64, u64),
        verifying: impl FnOnce(),
    ) -> Result<Download, Error> {
        let http = Client::http()?;
        let mut verifying = Some(verifying);
        if let Some(patch) = &self.patch {
            match self.patched(
                &http,
                patch,
                directory,
                cancel,
                &mut progress,
                &mut verifying,
            ) {
                Ok(download) => return Ok(download),
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                // Any other patch failure falls back to the full artifact.
                Err(_) => {}
            }
        }
        let (download, _file) = self.fetch_verified(
            &http,
            directory,
            "artifact",
            self.url.clone(),
            MAX_ARTIFACT_BYTES,
            self.full_size,
            false,
            &self.signature,
            &artifact_name(self.info.target, &self.info.version),
            None,
            cancel,
            &mut progress,
            &mut verifying,
        )?;
        Ok(download)
    }

    /// Download and verify the patch, and rebuild the release from the
    /// installed package to prove it applies before the app quits. The helper
    /// rebuilds again from the installed package (macOS, Windows) or packs this
    /// stage, rechecking every file (AppImage, whose mount ends with the app).
    fn patched(
        &self,
        http: &reqwest::blocking::Client,
        patch: &delta::Offer,
        directory: &Path,
        cancel: &CancelToken,
        progress: &mut impl FnMut(u64, u64),
        verifying: &mut Option<impl FnOnce()>,
    ) -> Result<Download, Error> {
        let base = delta::base(&self.installation)?;
        let from = self.current.to_string();
        let patch_name = delta::patch_name(self.info.target, &self.info.version, &from);
        let mut no_early_verifying: Option<fn()> = None;
        let (download, mut file) = self.fetch_verified(
            http,
            directory,
            "patch",
            patch.url()?,
            patch.size,
            patch.size,
            true,
            &patch.signature,
            &patch_name,
            Some(from),
            cancel,
            progress,
            &mut no_early_verifying,
        )?;
        let stage = download.directory.path().join("stage");
        delta::rebuild(
            &mut file,
            self.info.target,
            &self.current,
            &self.info.version,
            &base,
            stage.clone(),
            cancel,
        )?;
        if !matches!(self.installation, InstallTarget::AppImage { .. }) {
            fs::remove_dir_all(stage)?;
        }
        // Only now: a fallback's progress must still reach the UI, which stops
        // following progress once it shows Verifying.
        if let Some(verifying) = verifying.take() {
            verifying();
        }
        Ok(download)
    }

    fn verify_mldsa_sidecar_digest(
        &self,
        http: &reqwest::blocking::Client,
        artifact_url: &Url,
        digest: &str,
        filename: &str,
        cancel: &CancelToken,
    ) -> Result<Option<String>, Error> {
        let Some(mldsa_key) = &self.mldsa_key else {
            return Ok(None);
        };
        let sidecar = sidecar_url(artifact_url, ".mldsa65.sig")?;
        let raw = fetch_metadata(http, &sidecar, MAX_SIGNATURE_BYTES, cancel)?;
        let signature = String::from_utf8(raw).map_err(|_| Error::Signature)?;
        verify_mldsa_digest(mldsa_key, &signature, digest, filename)?;
        Ok(Some(signature.trim().to_owned()))
    }

    #[allow(clippy::too_many_arguments)]
    fn fetch_verified(
        &self,
        http: &reqwest::blocking::Client,
        directory: &Path,
        file_name: &str,
        url: Url,
        limit: u64,
        expected: u64,
        exact_size: bool,
        signature: &str,
        signed_filename: &str,
        patch: Option<String>,
        cancel: &CancelToken,
        progress: &mut impl FnMut(u64, u64),
        verifying: &mut Option<impl FnOnce()>,
    ) -> Result<(Download, fs::File), Error> {
        use std::io::{Seek, SeekFrom};

        check_cancel(cancel)?;
        let expected_comment = format!("file:{signed_filename}");
        let parsed_signature = decode_envelope(signature)
            .ok()
            .and_then(|decoded| {
                let text = std::str::from_utf8(&decoded).ok()?;
                let parsed = Signature::decode(text).ok()?;
                parsed
                    .trusted_comment()
                    .split('\t')
                    .any(|field| field == expected_comment)
                    .then_some(parsed)
            })
            .ok_or(Error::Signature)?;
        let mut verifier = self
            .key
            .verify_stream(&parsed_signature)
            .map_err(|_| Error::Signature)?;
        let mut response = successful(http.get(url.clone()).send()?)?;
        if response.content_length().is_some_and(|size| size > limit) {
            return Err(Error::Size);
        }
        let total = response.content_length().unwrap_or(expected);
        let tempdir = tempfile::Builder::new()
            .prefix("captures-preview-")
            .tempdir_in(directory)?;
        let mut file = fs::File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(tempdir.path().join(file_name))?;
        let mut hasher = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
        let mut written = 0_u64;
        let mut buffer = [0u8; 64 * 1024];
        loop {
            check_cancel(cancel)?;
            let count = response.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            written += count as u64;
            if written > limit {
                return Err(Error::Size);
            }
            let chunk = &buffer[..count];
            file.write_all(chunk)?;
            hasher.update(chunk);
            verifier.update(chunk);
            progress(written, total);
        }
        if exact_size && written != expected {
            return Err(Error::Size);
        }
        if let Some(verifying) = verifying.take() {
            verifying();
        }
        verifier.finalize().map_err(|_| Error::Signature)?;
        let sha256 = sha256_hex(hasher.finish().as_ref());
        let mldsa65_signature =
            self.verify_mldsa_sidecar_digest(http, &url, &sha256, signed_filename, cancel)?;
        file.sync_all()?;
        file.seek(SeekFrom::Start(0))?;
        check_cancel(cancel)?;
        let download = Download {
            directory: tempdir,
            sha256,
            request: InstallRequest {
                version: self.info.version.clone(),
                target: self.info.target,
                signature: signature.to_owned(),
                mldsa65_signature,
                installation: self.installation.clone(),
                executable: std::env::current_exe()?,
                preferences_visible: false,
                preview_artifact_ids: Vec::new(),
                capture_windows: Vec::new(),
                preferences_stacking: None,
                capture_stacking: BTreeMap::new(),
                window_frames: BTreeMap::new(),
                recovery: None,
                patch,
                on_quit: false,
            },
        };
        Ok((download, file))
    }
}

fn verify_named(
    key: &PublicKey,
    signature: &str,
    bytes: &[u8],
    filename: &str,
) -> Result<(), Error> {
    let decoded = decode_envelope(signature)?;
    let signature = Signature::decode(std::str::from_utf8(&decoded).map_err(|_| Error::Signature)?)
        .map_err(|_| Error::Signature)?;
    key.verify(bytes, &signature, false)
        .map_err(|_| Error::Signature)?;
    // CLI 2.11 signs the filename, not a version field. Production artifacts
    // deliberately put both version and target in that authenticated filename.
    let filename = format!("file:{filename}");
    if !signature
        .trusted_comment()
        .split('\t')
        .any(|field| field == filename)
    {
        return Err(Error::Signature);
    }
    Ok(())
}

// The repository already uses a small RFC 4648 encoder for bridge payloads.
// Decode only a bounded canonical standard-base64 envelope; cryptographic
// parsing and verification remain in minisign-verify, not this transport codec.
fn decode_envelope(value: &str) -> Result<Vec<u8>, Error> {
    let value = value.trim();
    if value.is_empty()
        || !value.len().is_multiple_of(4)
        || value.len() as u64 > MAX_SIGNATURE_BYTES
    {
        return Err(Error::Signature);
    }
    let mut result = Vec::new();
    for (index, group) in value.as_bytes().chunks_exact(4).enumerate() {
        let mut decoded = [0u8; 4];
        let mut padding = 0;
        for (slot, &byte) in group.iter().enumerate() {
            decoded[slot] = match byte {
                b'A'..=b'Z' => byte - b'A',
                b'a'..=b'z' => byte - b'a' + 26,
                b'0'..=b'9' => byte - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' if slot >= 2 && (index + 1) * 4 == value.len() => {
                    padding += 1;
                    0
                }
                _ => return Err(Error::Signature),
            };
            if padding > 0 && byte != b'=' {
                return Err(Error::Signature);
            }
        }
        if (padding == 2 && decoded[1] & 15 != 0) || (padding == 1 && decoded[2] & 3 != 0) {
            return Err(Error::Signature);
        }
        result.push((decoded[0] << 2) | (decoded[1] >> 4));
        if padding < 2 {
            result.push((decoded[1] << 4) | (decoded[2] >> 2));
        }
        if padding == 0 {
            result.push((decoded[2] << 6) | decoded[3]);
        }
    }
    Ok(result)
}

impl Download {
    /// Launch only after editor/recording vetoes and before orderly worker drain.
    /// The copied helper waits for the host-lifetime package lock to release, so
    /// even an early spawn can never replace a still-running native application.
    pub fn launch(mut self, restart: super::RestartIntent) -> Result<(), Error> {
        self.request.preferences_visible = restart.restore_preferences;
        self.request.preview_artifact_ids = restart.preview_artifact_ids;
        self.request.capture_windows = restart.capture_windows;
        self.request.preferences_stacking = restart.preferences_stacking;
        self.request.capture_stacking = restart.capture_stacking;
        self.request.window_frames = restart.window_frames;
        self.spawn_helper()
    }

    /// [`Download::launch`] for an ordinary Quit: the helper installs once
    /// Captures has exited and does not reopen it.
    pub fn launch_on_quit(mut self) -> Result<(), Error> {
        self.request.on_quit = true;
        self.spawn_helper()
    }

    fn spawn_helper(self) -> Result<(), Error> {
        if !self.request.installation.installable() {
            return Err(Error::Installation("this package uses manual updates"));
        }
        let bytes = serde_json::to_vec(&self.request).map_err(|_| Error::Manifest)?;
        if bytes.len() > 256 * 1024 {
            return Err(Error::MetadataTooLarge);
        }
        let helper_name = if cfg!(windows) {
            "native_preview_update_helper.exe"
        } else {
            "native_preview_update_helper"
        };
        let helper = self
            .request
            .executable
            .parent()
            .ok_or(Error::Package)?
            .join(helper_name);
        let copy = self.directory.path().join(helper_name);
        fs::copy(&helper, &copy)?;
        let request = self.directory.path().join("install.json");
        let mut file = fs::File::options()
            .create_new(true)
            .write(true)
            .open(&request)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        let log = fs::File::options()
            .create_new(true)
            .write(true)
            .open(self.directory.path().join("install.log"))?;
        spawn_fresh(
            Command::new(copy)
                .arg("--install")
                .arg(&request)
                .stdin(Stdio::null())
                .stdout(log.try_clone()?)
                .stderr(log),
        )?;
        // The child now owns the persistent request/artifact/log directory. It
        // retains it on failure so there is actionable recovery evidence.
        let _ = self.directory.keep();
        Ok(())
    }
}

const MLDSA65_SEED_BYTES: usize = 32;
const MLDSA65_PUBLIC_KEY_BYTES: usize = 1952;
const MLDSA65_SIGNATURE_BYTES: usize = 3309;

#[derive(Clone, Debug, PartialEq, Eq)]
struct MldsaPublicKey(Vec<u8>);

fn decode_mldsa_public_key(encoded: &str) -> Result<MldsaPublicKey, Error> {
    let bytes = decode_envelope(encoded)?;
    if bytes.len() != MLDSA65_PUBLIC_KEY_BYTES {
        return Err(Error::Signature);
    }
    Ok(MldsaPublicKey(bytes))
}

fn decode_mldsa_seed(encoded: &str) -> Result<[u8; MLDSA65_SEED_BYTES], Error> {
    decode_envelope(encoded)?
        .try_into()
        .map_err(|_| Error::Signature)
}

fn sha256_hex(digest: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(digest.len() * 2);
    for &byte in digest {
        out.push(HEX[usize::from(byte >> 4)] as char);
        out.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    out
}

fn sha256_bytes_hex(bytes: &[u8]) -> String {
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, bytes);
    sha256_hex(digest.as_ref())
}

fn decode_named_signature(signature: &str, filename: &str) -> Result<Signature, Error> {
    let decoded = decode_envelope(signature)?;
    let parsed = Signature::decode(std::str::from_utf8(&decoded).map_err(|_| Error::Signature)?)
        .map_err(|_| Error::Signature)?;
    let expected = format!("file:{filename}");
    if !parsed
        .trusted_comment()
        .split('\t')
        .any(|field| field == expected)
    {
        return Err(Error::Signature);
    }
    Ok(parsed)
}

/// A privately created file holding cryptographically verified update bytes.
/// Deleted automatically on drop unless explicitly persisted via [`keep_file`].
struct VerifiedArtifact {
    file: Option<fs::File>,
    path: PathBuf,
    keep: bool,
}

impl VerifiedArtifact {
    fn file_mut(&mut self) -> &mut fs::File {
        self.file.as_mut().expect("verified artifact file is open")
    }

    fn keep_file(mut self) -> PathBuf {
        self.file.take();
        self.keep = true;
        std::mem::take(&mut self.path)
    }
}

impl Drop for VerifiedArtifact {
    fn drop(&mut self) {
        self.file.take();
        if !self.keep && !self.path.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Streams `source` once in 256 KiB chunks through minisign and optional
/// ML-DSA-65 SHA-256 verification while writing a private verified copy to
/// `dest` (opened with `create_new(true)` so Windows long paths >260 chars
/// work natively without `NamedTempFile` rename restrictions). Avoids
/// buffering 50–150 MB installers in RAM while preserving the TOCTOU guarantee
/// that installation reads only verified bytes.
#[allow(clippy::too_many_arguments)]
fn stream_verify_to_file(
    source: &Path,
    dest: PathBuf,
    key: &PublicKey,
    signature: &str,
    mldsa_key: Option<&MldsaPublicKey>,
    mldsa_signature: Option<&str>,
    filename: &str,
) -> Result<VerifiedArtifact, Error> {
    if fs::metadata(source)?.len() > MAX_ARTIFACT_BYTES {
        return Err(Error::Size);
    }
    let mldsa_sig = match mldsa_key {
        Some(_) => Some(mldsa_signature.ok_or(Error::Signature)?),
        None => None,
    };
    let parsed = decode_named_signature(signature, filename)?;
    let mut verifier = key.verify_stream(&parsed).map_err(|_| Error::Signature)?;
    let mut hasher = mldsa_key
        .is_some()
        .then(|| aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256));
    let mut input = fs::File::open(source)?;
    let file = fs::File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&dest)?;
    let mut verified = VerifiedArtifact {
        file: Some(file),
        path: dest,
        keep: false,
    };
    let mut buffer = vec![0_u8; 256 * 1024];
    let mut total = 0_u64;
    loop {
        let count = match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        };
        total = total.checked_add(count as u64).ok_or(Error::Size)?;
        if total > MAX_ARTIFACT_BYTES {
            return Err(Error::Size);
        }
        let chunk = &buffer[..count];
        verifier.update(chunk);
        if let Some(hasher) = hasher.as_mut() {
            hasher.update(chunk);
        }
        verified.file_mut().write_all(chunk)?;
    }
    verifier.finalize().map_err(|_| Error::Signature)?;
    if let (Some(mldsa_key), Some(mldsa_sig), Some(hasher)) = (mldsa_key, mldsa_sig, hasher) {
        let digest = sha256_hex(hasher.finish().as_ref());
        verify_mldsa_digest(mldsa_key, mldsa_sig, &digest, filename)?;
    }
    verified.file_mut().sync_all()?;
    verified.file_mut().seek(SeekFrom::Start(0))?;
    Ok(verified)
}

fn mldsa_message(filename: &str, bytes: &[u8]) -> Vec<u8> {
    let digest = sha256_bytes_hex(bytes);
    mldsa_message_from_digest(filename, &digest)
}

fn mldsa_message_from_digest(filename: &str, digest: &str) -> Vec<u8> {
    format!("captures-update-mldsa65-v1\n{filename}\n{digest}\n").into_bytes()
}

fn sidecar_url(url: &Url, suffix: &str) -> Result<Url, Error> {
    let mut sidecar = url.clone();
    sidecar.set_path(&format!("{}{suffix}", url.path()));
    validate_url(&sidecar, cfg!(test) && is_loopback(&sidecar))?;
    Ok(sidecar)
}

/// Derives the base64 ML-DSA-65 (FIPS 204) public key from a base64 32-byte seed file.
pub fn mldsa_public_key_from_seed_file(seed_file: &Path) -> Result<String, Error> {
    let seed = decode_mldsa_seed(&fs::read_to_string(seed_file)?)?;
    let key_pair = aws_lc_rs::signature::PqdsaKeyPair::from_seed(
        &aws_lc_rs::signature::ML_DSA_65_SIGNING,
        &seed,
    )
    .map_err(|_| Error::Signature)?;
    let public = aws_lc_rs::signature::KeyPair::public_key(&key_pair).as_ref();
    if public.len() != MLDSA65_PUBLIC_KEY_BYTES {
        return Err(Error::Signature);
    }
    Ok(crate::editor_layers::base64(public))
}

/// Signs `artifact` with FIPS 204 ML-DSA-65, binding both its SHA-256 digest
/// and its filename, and writes `<artifact>.mldsa65.sig`.
pub fn sign_mldsa_file(seed_file: &Path, artifact: &Path) -> Result<(), Error> {
    let filename = artifact
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .ok_or(Error::Package)?;
    if fs::metadata(artifact)?.len() > MAX_ARTIFACT_BYTES {
        return Err(Error::Size);
    }
    let seed = decode_mldsa_seed(&fs::read_to_string(seed_file)?)?;
    let bytes = fs::read(artifact)?;
    let signature = sign_mldsa_named(&seed, filename, &bytes)?;
    let mut path = artifact.as_os_str().to_owned();
    path.push(".mldsa65.sig");
    fs::write(PathBuf::from(path), signature)?;
    Ok(())
}

fn sign_mldsa_named(
    seed: &[u8; MLDSA65_SEED_BYTES],
    filename: &str,
    bytes: &[u8],
) -> Result<String, Error> {
    let key_pair = aws_lc_rs::signature::PqdsaKeyPair::from_seed(
        &aws_lc_rs::signature::ML_DSA_65_SIGNING,
        seed,
    )
    .map_err(|_| Error::Signature)?;
    let message = mldsa_message(filename, bytes);
    let mut signature = vec![0u8; MLDSA65_SIGNATURE_BYTES];
    let written = key_pair
        .sign(&message, &mut signature)
        .map_err(|_| Error::Signature)?;
    if written != MLDSA65_SIGNATURE_BYTES {
        return Err(Error::Signature);
    }
    Ok(crate::editor_layers::base64(&signature))
}

fn verify_mldsa_digest(
    key: &MldsaPublicKey,
    signature: &str,
    digest: &str,
    filename: &str,
) -> Result<(), Error> {
    let decoded = decode_envelope(signature)?;
    if decoded.len() != MLDSA65_SIGNATURE_BYTES {
        return Err(Error::Signature);
    }
    let message = mldsa_message_from_digest(filename, digest);
    aws_lc_rs::signature::UnparsedPublicKey::new(&aws_lc_rs::signature::ML_DSA_65, &key.0)
        .verify(&message, &decoded)
        .map_err(|_| Error::Signature)
}

fn verify_mldsa_named(
    key: &MldsaPublicKey,
    signature: &str,
    bytes: &[u8],
    filename: &str,
) -> Result<(), Error> {
    let digest = sha256_bytes_hex(bytes);
    verify_mldsa_digest(key, signature, &digest, filename)
}

/// Packaging gate: authenticate the final bytes with the compiled shipping key,
/// using the same filename binding as the installed client, before uploading.
pub fn verify_package(version: &str, artifact: &Path, signature: &Path) -> Result<(), Error> {
    Version::parse(version).map_err(|_| Error::Version)?;
    let key = PublicKey::decode(crate::preview_channel::public_key().ok_or(Error::Signature)?)
        .map_err(|_| Error::Signature)?;
    let mldsa_key = crate::preview_channel::mldsa_public_key()
        .map(decode_mldsa_public_key)
        .transpose()?;
    if fs::metadata(artifact)?.len() > MAX_ARTIFACT_BYTES
        || fs::metadata(signature)?.len() > MAX_SIGNATURE_BYTES
    {
        return Err(Error::Size);
    }
    let target = Target::current_host().ok_or(Error::Target)?;
    let mut name = artifact_name(target, version);
    // Only the packaging verifier accepts Debian artifacts, for old Tauri
    // installs' cutover. Native AppImage acquisition remains format-bound.
    if target == Target::LinuxX64 && artifact.extension().is_some_and(|ext| ext == "deb") {
        name = name.replace(".AppImage", ".deb");
    }
    // Patch files are named for their target, version and starting version.
    if artifact
        .extension()
        .is_some_and(|ext| ext == "capturespatch")
    {
        let file = artifact
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if !file.starts_with(&format!("Captures-{version}-{}.from-", target.as_str())) {
            return Err(Error::Signature);
        }
        name = file.to_owned();
    }
    let bytes = fs::read(artifact)?;
    verify_named(&key, &fs::read_to_string(signature)?, &bytes, &name)?;
    if let Some(mldsa_key) = &mldsa_key {
        let mut mldsa_path = artifact.as_os_str().to_owned();
        mldsa_path.push(".mldsa65.sig");
        let mldsa_path = PathBuf::from(mldsa_path);
        if fs::metadata(&mldsa_path)?.len() > MAX_SIGNATURE_BYTES {
            return Err(Error::Size);
        }
        verify_mldsa_named(mldsa_key, &fs::read_to_string(&mldsa_path)?, &bytes, &name)?;
    }
    Ok(())
}

/// Entry point for the separately copied helper. Never called by a GUI process.
pub fn install(request_path: &Path) -> Result<(), Error> {
    let current = crate::preview_channel::version()
        .ok_or(Error::Configuration("not a release update helper"))?;
    let key = PublicKey::decode(crate::preview_channel::public_key().ok_or(Error::Signature)?)
        .map_err(|_| Error::Signature)?;
    let mldsa_key = crate::preview_channel::mldsa_public_key()
        .map(decode_mldsa_public_key)
        .transpose()?;
    install_with_mldsa(request_path, current, &key, mldsa_key.as_ref(), || {
        crate::preview_channel::package_lock()
            .map_err(|_| Error::Installation("could not open package lock"))
    })
}

// Its callers are the Linux recovery test and the Windows tests.
#[cfg(all(test, any(windows, target_os = "linux")))]
fn install_with(
    request_path: &Path,
    current: &str,
    key: &PublicKey,
    package_lock: impl FnOnce() -> Result<fs::File, Error>,
) -> Result<(), Error> {
    install_with_mldsa(request_path, current, key, None, package_lock)
}

fn install_with_mldsa(
    request_path: &Path,
    current: &str,
    key: &PublicKey,
    mldsa_key: Option<&MldsaPublicKey>,
    package_lock: impl FnOnce() -> Result<fs::File, Error>,
) -> Result<(), Error> {
    let mut bytes = Vec::new();
    fs::File::open(request_path)?
        .take(256 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 256 * 1024 {
        return Err(Error::Manifest);
    }
    let request: InstallRequest = serde_json::from_slice(&bytes).map_err(|_| Error::Manifest)?;
    if request.target != Target::current_host().ok_or(Error::Target)?
        || Version::parse(&request.version).map_err(|_| Error::Version)?
            <= Version::parse(current).map_err(|_| Error::Version)?
    {
        return Err(Error::Version);
    }
    let directory = request_path.parent().ok_or(Error::Package)?;
    // Either the full artifact or a patch from this installed version, each
    // checked against its signed name before anything is replaced.
    let read = |name: &str| -> Result<Vec<u8>, Error> {
        let path = directory.join(name);
        if fs::metadata(&path)?.len() > MAX_ARTIFACT_BYTES {
            return Err(Error::Size);
        }
        Ok(fs::read(path)?)
    };
    let (mut verified_artifact, patch) = match &request.patch {
        None => {
            let filename = artifact_name(request.target, &request.version);
            let dest = if matches!(request.installation, InstallTarget::Windows { .. }) {
                directory.join("verified-setup.exe")
            } else {
                directory.join(format!(".verified-{}", uuid::Uuid::new_v4()))
            };
            let verified = stream_verify_to_file(
                &directory.join("artifact"),
                dest,
                key,
                &request.signature,
                mldsa_key,
                request.mldsa65_signature.as_deref(),
                &filename,
            )?;
            (Some(verified), None)
        }
        Some(from) => {
            let from = Version::parse(from).map_err(|_| Error::Version)?;
            if from != Version::parse(current).map_err(|_| Error::Version)? {
                return Err(Error::Version);
            }
            let bytes = read("patch")?;
            let filename = delta::patch_name(request.target, &request.version, &from.to_string());
            verify_named(key, &request.signature, &bytes, &filename)?;
            if let Some(mldsa_key) = mldsa_key {
                let mldsa_sig = request
                    .mldsa65_signature
                    .as_deref()
                    .ok_or(Error::Signature)?;
                verify_mldsa_named(mldsa_key, mldsa_sig, &bytes, &filename)?;
            }
            (None, Some((from, bytes)))
        }
    };
    let rebuild = |root: PathBuf, base: &Path| {
        let (from, patch_bytes) = patch.as_ref().ok_or(Error::Package)?;
        delta::rebuild(
            &mut io::Cursor::new(patch_bytes.as_slice()),
            request.target,
            from,
            &request.version,
            base,
            root,
            &CancelToken::default(),
        )
    };
    let lock = package_lock()?;
    let start = std::time::Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock)
                if start.elapsed() < Duration::from_secs(120) =>
            {
                std::thread::sleep(Duration::from_millis(100))
            }
            _ => {
                return Err(Error::Installation(
                    "Captures did not finish closing; nothing was replaced",
                ));
            }
        }
    }
    // Use the verified in-memory bytes, not an artifact path that could change
    // between verification and installation.
    if let Some(recovery) = &request.recovery {
        recovery.begin(&request.installation, &request.version)?;
    }
    // A quit install's previous package, kept until the new version starts.
    let mut previous = Vec::new();
    match &request.installation {
        InstallTarget::Windows { executable } => {
            if request.target != Target::WindowsX64
                || executable.file_name().is_none_or(|name| {
                    name.to_str() != Some(&format!("{}.exe", crate::preview_channel::EXECUTABLE))
                })
            {
                return Err(Error::Package);
            }
            if let Some(verified) = verified_artifact.take() {
                let installer = verified.keep_file();
                if request.on_quit {
                    // Held through the install, so a launch meanwhile waits
                    // instead of racing the installer.
                    install_quietly(&installer)?;
                    drop(lock);
                } else {
                    // NSIS owns the installed path and update/relaunch registry
                    // identity. Release the cooperative lock before /R launches
                    // the new process.
                    drop(lock);
                    launch_and_confirm(&installer, directory, &request, true)?;
                }
            } else {
                // Patch: rebuild beside the installed files, swap them in and
                // start the new executable, without the installer.
                let folder = executable.parent().ok_or(Error::Package)?;
                let stage = tempfile::Builder::new()
                    .prefix(".captures-update-")
                    .tempdir_in(folder)?;
                let (package, _) = rebuild(stage.path().join("package"), folder)?;
                let replaced = replace_files(folder, &package)?;
                set_display_version(&request.version);
                drop(lock);
                if request.on_quit {
                    previous.extend(replaced.into_iter().filter_map(|(_, previous)| previous));
                } else {
                    if let Err(error) = launch_and_confirm(executable, directory, &request, false) {
                        restore_replaced_files(&replaced);
                        set_display_version(current);
                        return Err(error);
                    }
                    for (_, previous) in replaced {
                        if let Some(previous) = previous {
                            let _ = fs::remove_file(previous);
                        }
                    }
                }
            }
        }
        InstallTarget::AppImage { path } => {
            if request.target != Target::LinuxX64
                || !path.is_absolute()
                || !fs::symlink_metadata(path)?.is_file()
            {
                return Err(Error::Package);
            }
            let parent = path.parent().ok_or(Error::Package)?;
            let mut replacement = tempfile::NamedTempFile::new_in(parent)?;
            match verified_artifact.take() {
                Some(mut verified) => {
                    io::copy(verified.file_mut(), replacement.as_file_mut())?;
                    drop(verified);
                }
                // The app rebuilt the AppDir from its own mount; stream-pack
                // directly into `replacement`, rechecking every file against
                // the verified in-memory patch (~2 MB peak RAM instead of ~150-200 MB).
                None => appimage_from_stage_to_file(
                    directory,
                    &request,
                    patch.as_ref(),
                    replacement.as_file_mut(),
                )?,
            }
            replacement.as_file().sync_all()?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                replacement
                    .as_file()
                    .set_permissions(fs::Permissions::from_mode(0o755))?;
            }
            let backup = parent.join(format!(
                ".Captures-previous-{}.AppImage",
                uuid::Uuid::new_v4()
            ));
            record_backup(directory, path, &backup)?;
            fs::rename(path, &backup)?;
            if let Err(error) = replacement.persist_noclobber(path) {
                fs::rename(&backup, path)?;
                return Err(Error::Io(error.error));
            }
            drop(lock);
            if request.on_quit {
                previous.push(backup);
            } else {
                launch_and_confirm(path, directory, &request, false)?;
                fs::remove_file(backup)?;
            }
        }
        InstallTarget::Mac { app } => {
            if !matches!(request.target, Target::MacArm64 | Target::MacX64)
                || !app.is_absolute()
                || !fs::symlink_metadata(app)?.is_dir()
                || app
                    .file_name()
                    .is_none_or(|name| name != crate::preview_channel::APP_BUNDLE)
            {
                return Err(Error::Package);
            }
            let parent = app.parent().ok_or(Error::Package)?;
            let stage = tempfile::Builder::new()
                .prefix(".captures-preview-")
                .tempdir_in(parent)?;
            let replacement = match verified_artifact.take() {
                Some(mut verified) => {
                    extract_app(
                        io::BufReader::with_capacity(256 * 1024, verified.file_mut()),
                        stage.path(),
                    )?;
                    stage.path().join(crate::preview_channel::APP_BUNDLE)
                }
                None => {
                    let (package, executables) = rebuild(stage.path().join("patched"), app)?;
                    public_modes(&package, &executables)?;
                    package
                }
            };
            if replacement.file_name() != Some(crate::preview_channel::APP_BUNDLE.as_ref()) {
                return Err(Error::Package);
            }
            let info = plist::Value::from_file(replacement.join("Contents/Info.plist"))
                .map_err(|_| Error::Package)?;
            let info = info.as_dictionary().ok_or(Error::Package)?;
            if info
                .get("CFBundleIdentifier")
                .and_then(plist::Value::as_string)
                != Some(crate::preview_channel::BUNDLE_IDENTIFIER)
                || info
                    .get("CFBundleShortVersionString")
                    .and_then(plist::Value::as_string)
                    != Some(&request.version)
                || info
                    .get("CFBundleExecutable")
                    .and_then(plist::Value::as_string)
                    != Some(crate::preview_channel::EXECUTABLE)
            {
                return Err(Error::Package);
            }
            let backup = parent.join(format!(".Captures-previous-{}.app", uuid::Uuid::new_v4()));
            record_backup(directory, app, &backup)?;
            fs::rename(app, &backup)?;
            if let Err(error) = fs::rename(&replacement, app) {
                fs::rename(&backup, app)?;
                return Err(error.into());
            }
            drop(lock);
            if request.on_quit {
                previous.push(backup);
            } else {
                launch_and_confirm(
                    &app.join("Contents/MacOS")
                        .join(crate::preview_channel::EXECUTABLE),
                    directory,
                    &request,
                    false,
                )?;
                fs::remove_dir_all(backup)?;
            }
        }
        InstallTarget::Manual => {
            return Err(Error::Installation(
                "Debian packages update through a manual installer",
            ));
        }
    }
    if request.on_quit {
        // The new version's startup watcher removes `previous` and completes
        // this folder once that version has started healthy.
        write_new_json(
            &directory.join(QUIT_INSTALL),
            &QuitInstall {
                version: request.version.clone(),
                previous,
            },
        )?;
    } else {
        fs::write(directory.join("completed"), b"installed\n")?;
    }
    // The copied helper/log may still be open (not removable on Windows).
    // Remove the large payloads now; the next ordinary startup prunes the rest.
    for name in ["artifact", "verified-setup.exe", "patch"] {
        let _ = fs::remove_file(directory.join(name));
    }
    let _ = fs::remove_dir_all(directory.join("stage"));
    Ok(())
}

/// Stream-pack the AppImage for a patch install directly to `file`: the app's
/// rebuilt stage packed with the runtime it carries, every file rechecked
/// against the verified patch bytes.
#[cfg(target_os = "linux")]
fn appimage_from_stage_to_file(
    directory: &Path,
    request: &InstallRequest,
    patch: Option<&(Version, Vec<u8>)>,
    file: &mut fs::File,
) -> Result<(), Error> {
    let (from, patch_bytes) = patch.ok_or(Error::Package)?;
    let (root, entries) = super::patch::entries(
        &mut io::Cursor::new(patch_bytes.as_slice()),
        &super::patch::Expected {
            target: request.target,
            base_version: from,
            version: &request.version,
        },
    )?;
    appimage::pack_to_writer(
        &directory.join("stage").join(root),
        &entries,
        appimage::INSTALL_LEVEL,
        io::BufWriter::with_capacity(256 * 1024, file),
    )
}

#[cfg(not(target_os = "linux"))]
fn appimage_from_stage_to_file(
    _: &Path,
    _: &InstallRequest,
    _: Option<&(Version, Vec<u8>)>,
    _: &mut fs::File,
) -> Result<(), Error> {
    Err(Error::Target)
}

/// A rebuilt stage is private (700/600); installed bundles are 755/644.
fn public_modes(
    package: &Path,
    executables: &std::collections::HashSet<PathBuf>,
) -> Result<(), Error> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut pending = vec![package.to_owned()];
        while let Some(folder) = pending.pop() {
            fs::set_permissions(&folder, fs::Permissions::from_mode(0o755))?;
            for item in fs::read_dir(&folder)? {
                let path = item?.path();
                let metadata = fs::symlink_metadata(&path)?;
                if metadata.is_dir() {
                    pending.push(path);
                } else if metadata.is_file() {
                    let mode = if executables.contains(&path) {
                        0o755
                    } else {
                        0o644
                    };
                    fs::set_permissions(&path, fs::Permissions::from_mode(mode))?;
                }
            }
        }
    }
    #[cfg(not(unix))]
    let _ = (package, executables);
    Ok(())
}

/// Move every rebuilt file over the installed one, keeping the replaced file as
/// `<name>.captures-previous` until the new version confirms startup. A failure
/// restores what it already moved. Files the release dropped stay; the
/// uninstaller removes the folder.
fn replace_files(
    installed: &Path,
    package: &Path,
) -> Result<Vec<(PathBuf, Option<PathBuf>)>, Error> {
    let mut files = Vec::new();
    let mut pending = vec![(package.to_owned(), installed.to_owned())];
    while let Some((from, to)) = pending.pop() {
        for item in fs::read_dir(&from)? {
            let item = item?;
            let metadata = fs::symlink_metadata(item.path())?;
            let target = to.join(item.file_name());
            if metadata.is_dir() {
                pending.push((item.path(), target));
            } else if metadata.is_file() {
                files.push((item.path(), target));
            } else {
                return Err(Error::Package);
            }
        }
    }
    let mut replaced: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    let result = (|| -> Result<(), Error> {
        for (new, target) in &files {
            fs::create_dir_all(target.parent().ok_or(Error::Package)?)?;
            let previous = target.exists().then(|| {
                let mut name = target.file_name().unwrap_or_default().to_owned();
                name.push(".captures-previous");
                target.with_file_name(name)
            });
            if let Some(previous) = &previous {
                let _ = fs::remove_file(previous);
                retry(|| fs::rename(target, previous))?;
            }
            replaced.push((target.clone(), previous));
            retry(|| fs::rename(new, target))?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        restore_replaced_files(&replaced);
        return Err(error);
    }
    Ok(replaced)
}

fn restore_replaced_files(replaced: &[(PathBuf, Option<PathBuf>)]) {
    for (target, previous) in replaced.iter().rev() {
        let _ = fs::remove_file(target);
        if let Some(previous) = previous {
            let _ = fs::rename(previous, target);
        }
    }
}

/// Windows may hold a just-closed executable or scanner-opened file briefly.
fn retry(mut operation: impl FnMut() -> io::Result<()>) -> Result<(), Error> {
    let start = std::time::Instant::now();
    loop {
        match operation() {
            Ok(()) => return Ok(()),
            Err(error)
                if cfg!(windows)
                    && matches!(error.raw_os_error(), Some(5 | 32))
                    && start.elapsed() < Duration::from_secs(30) =>
            {
                std::thread::sleep(Duration::from_millis(250))
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// Keep Settings > Apps showing the installed version after a patch install;
/// the NSIS installer records it under this per-user uninstall key.
#[cfg(windows)]
fn set_display_version(version: &str) {
    let name = crate::preview_channel::APP_BUNDLE.trim_end_matches(".app");
    if let Ok(key) = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey_with_flags(
            format!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{name}"),
            winreg::enums::KEY_SET_VALUE,
        )
    {
        let _ = key.set_value("DisplayVersion", &version);
    }
}

#[cfg(not(windows))]
fn set_display_version(_: &str) {}

fn record_backup(directory: &Path, installed: &Path, backup: &Path) -> Result<(), Error> {
    let mut file = fs::File::options()
        .write(true)
        .create_new(true)
        .open(directory.join("backup.json"))?;
    serde_json::to_writer(
        &mut file,
        &serde_json::json!({"installed":installed,"backup":backup}),
    )
    .map_err(|_| Error::Manifest)?;
    file.sync_all()?;
    Ok(())
}

/// Starts a program this process just wrote or copied. A thread that forks
/// while that file is still open for writing hands its child the descriptor
/// until the child execs, so the exec can briefly fail with ETXTBSY on Linux.
/// Retry that instead of failing an update or recovery whose files are in place.
fn spawn_fresh(command: &mut Command) -> std::io::Result<std::process::Child> {
    let started = std::time::Instant::now();
    loop {
        match command.spawn() {
            Err(error)
                if error.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && started.elapsed() < Duration::from_secs(2) =>
            {
                std::thread::sleep(Duration::from_millis(20))
            }
            result => return result,
        }
    }
}

/// `installer`: `executable` is the verified NSIS installer, which relaunches
/// Captures itself.
fn launch_and_confirm(
    executable: &Path,
    directory: &Path,
    request: &InstallRequest,
    installer: bool,
) -> Result<(), Error> {
    use std::io::{Seek, SeekFrom};
    let ready = directory.join("ready");
    let mut file = fs::File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&ready)?;
    let token = uuid::Uuid::new_v4().to_string();
    health::write_restart_intent(
        &ready,
        &super::RestartIntent {
            restore_preferences: request.preferences_visible,
            preview_artifact_ids: request.preview_artifact_ids.clone(),
            capture_windows: request.capture_windows.clone(),
            preferences_stacking: request.preferences_stacking,
            capture_stacking: request.capture_stacking.clone(),
            window_frames: request.window_frames.clone(),
        },
    )?;
    let windows = installer;
    let mut child = if windows {
        #[cfg(windows)]
        {
            let status = windows_installer_command(executable, &ready, &token)?
                .stdin(Stdio::null())
                .status()?;
            if !status.success() {
                return Err(Error::Installation("the Windows installer failed"));
            }
            // /R launches asynchronously through RunAsUser. Installer exit is
            // not application readiness, and NSIS does not return a child handle.
            None
        }
        #[cfg(not(windows))]
        return Err(Error::Target);
    } else if let InstallTarget::Mac { app } = &request.installation {
        // Launch through LaunchServices, never as this helper's child. macOS
        // attributes a child's Screen Recording access to its responsible
        // process, here this temp-copied helper with its own code identity,
        // so a directly spawned Captures got only the wallpaper and its own
        // windows from every capture until the user reopened it. `-W` keeps
        // `open` alive while the new app runs, so exiting still means it died.
        // `-g` leaves the user's app in front: the app reopens Preferences or
        // an editor in front only where it was in front before the update.
        Some(
            Command::new("/usr/bin/open")
                .arg("-n")
                .arg("-W")
                .arg("-g")
                .arg("-a")
                .arg(app)
                .arg("--args")
                .arg("--live")
                .arg("--native-update-ready-file")
                .arg(&ready)
                .arg("--native-update-ready-token")
                .arg(&token)
                .stdin(Stdio::null())
                .spawn()?,
        )
    } else {
        Some(spawn_fresh(
            Command::new(executable)
                .env_remove("APPIMAGE")
                .env_remove("APPDIR")
                .arg("--live")
                .arg("--native-update-ready-file")
                .arg(&ready)
                .arg("--native-update-ready-token")
                .arg(&token)
                .stdin(Stdio::null()),
        )?)
    };
    let started = std::time::Instant::now();
    loop {
        file.seek(SeekFrom::Start(0))?;
        let mut bytes = Vec::new();
        Read::by_ref(&mut file).take(128).read_to_end(&mut bytes)?;
        if bytes == format!("{token}\n").as_bytes() {
            return Ok(());
        }
        let exited = child
            .as_mut()
            .map(|child| child.try_wait())
            .transpose()?
            .flatten()
            .is_some();
        if exited || started.elapsed() > Duration::from_secs(120) {
            // Do not overwrite a possibly running process. Keep the old package
            // and recovery journal rather than guessing that a timeout is death.
            return Err(Error::Installation(if windows {
                "Windows installation finished but startup was not confirmed; recovery files retained"
            } else {
                "new version did not confirm startup; previous package retained (see backup.json)"
            }));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A quit install of the verified NSIS installer: silent, and without `/R`
/// it does not start Captures.
#[cfg(windows)]
fn install_quietly(installer: &Path) -> Result<(), Error> {
    use std::os::windows::process::CommandExt;
    let status = Command::new(installer)
        .raw_arg("/S /UPDATE")
        .stdin(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(Error::Installation("the Windows installer failed"));
    }
    Ok(())
}

#[cfg(not(windows))]
fn install_quietly(_: &Path) -> Result<(), Error> {
    Err(Error::Target)
}

fn write_new_json(path: &Path, value: &impl Serialize) -> Result<(), Error> {
    let mut file = fs::File::options()
        .write(true)
        .create_new(true)
        .open(path)?;
    serde_json::to_writer(&mut file, value).map_err(|_| Error::Manifest)?;
    file.sync_all()?;
    Ok(())
}

/// The running `version` started healthy: remove the previous package each
/// quit install of it kept, and complete its folder so startup prunes it.
/// Records of other versions stay, as evidence of an install that did not
/// take.
pub(super) fn finish_quit_installs(updates: &Path, version: &str) {
    let Ok(entries) = fs::read_dir(updates) else {
        return;
    };
    for entry in entries.flatten() {
        let record = entry.path().join(QUIT_INSTALL);
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with("captures-preview-")
            || entry.path().join("completed").exists()
            || !fs::symlink_metadata(&record).is_ok_and(|m| m.is_file() && m.len() <= 64 * 1024)
        {
            continue;
        }
        let Ok(install) = fs::read(&record)
            .map_err(|_| ())
            .and_then(|bytes| serde_json::from_slice::<QuitInstall>(&bytes).map_err(|_| ()))
        else {
            continue;
        };
        if Version::parse(&install.version).ok() != Version::parse(version).ok() {
            continue;
        }
        for previous in install.previous {
            // Only what the helper moved aside: `.captures-previous` files
            // and `.Captures-previous-*` packages, never through a link.
            let name = previous
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            if !previous.is_absolute()
                || !(name.ends_with(".captures-previous")
                    || name.starts_with(".Captures-previous-"))
            {
                continue;
            }
            match fs::symlink_metadata(&previous) {
                Ok(metadata) if metadata.is_dir() => {
                    let _ = fs::remove_dir_all(&previous);
                }
                Ok(_) => {
                    let _ = fs::remove_file(&previous);
                }
                Err(_) => {}
            }
        }
        let _ = fs::write(entry.path().join("completed"), b"installed on quit\n");
    }
}

#[cfg(windows)]
fn windows_installer_command(
    installer: &Path,
    ready: &Path,
    token: &str,
) -> Result<Command, Error> {
    use std::{
        ffi::OsString,
        os::windows::{ffi::OsStrExt, process::CommandExt},
    };
    // NSIS GetOptions is not a CRT argv parser. Keep /ARGS last, quote only
    // the filename, and preserve UTF-16 rather than using Path::display().
    // The generated filename ends in `ready`, never a quote or trailing slash.
    let mut arguments = OsString::from("/P /UPDATE /R /ARGS --live --native-update-ready-file \"");
    arguments.push(ready);
    arguments.push("\" --native-update-ready-token ");
    arguments.push(token);
    // Tauri's pinned Unicode NSIS 3.11 has 1024-character strings, including
    // NUL. $CMDLINE includes the quoted installer executable and separator.
    if installer.as_os_str().encode_wide().count() + 3 + arguments.encode_wide().count() >= 1024 {
        return Err(Error::Configuration(
            "Windows update command exceeds the NSIS string limit",
        ));
    }
    let mut command = Command::new(installer);
    command.raw_arg(arguments);
    Ok(command)
}

fn extract_app(payload: impl io::Read, destination: &Path) -> Result<(), Error> {
    use std::path::Component;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(payload));
    let mut size = 0u64;
    for (count, item) in archive.entries()?.enumerate() {
        if count >= staging::MAX_ENTRIES {
            return Err(Error::Archive);
        }
        let mut item = item?;
        let path = item.path()?.into_owned();
        let mut components = path.components();
        if components.next()
            != Some(Component::Normal(
                crate::preview_channel::APP_BUNDLE.as_ref(),
            ))
            || components.any(|part| !matches!(part, Component::Normal(_)))
        {
            return Err(Error::ArchivePath);
        }
        // Native AppKit packages contain regular files/directories, not framework
        // symlinks. Refuse links and special files rather than following them.
        if !item.header().entry_type().is_file() && !item.header().entry_type().is_dir() {
            return Err(Error::ArchivePath);
        }
        size = size.checked_add(item.size()).ok_or(Error::Archive)?;
        if item.size() > staging::MAX_FILE_BYTES || size > staging::MAX_EXPANDED_BYTES {
            return Err(Error::Archive);
        }
        if !item.unpack_in(destination)? {
            return Err(Error::ArchivePath);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Cursor, net::TcpListener};

    #[test]
    fn changelog_keeps_releases_after_the_current_one_newest_first() {
        let entry = |version: &str, display: Option<&str>| ChangelogEntry {
            version: version.into(),
            display_version: display.map(Into::into),
            notes: Some(format!("* {version}")),
        };
        let stacked = stacked_changelog(
            vec![
                entry("2026.11.2201", None),
                entry("2026.11.2203", Some("2026.11.22.3")),
                entry("2026.11.2110", None),
                entry("2026.11.2204", None),
                entry("not a version", None),
                entry("2026.11.2202", None),
            ],
            &Version::parse("2026.11.2110").unwrap(),
            &Version::parse("2026.11.2203").unwrap(),
        );
        assert_eq!(
            stacked
                .iter()
                .map(|e| (e.version.as_str(), e.display_version.as_str()))
                .collect::<Vec<_>>(),
            [
                ("2026.11.2203", "2026.11.22.3"),
                ("2026.11.2202", "2026.11.22.2"),
                ("2026.11.2201", "2026.11.22.1"),
            ]
        );
    }

    #[test]
    fn preview_http_download_authenticates_bytes_version_and_platform() {
        let pair = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let key = pair.pk.to_box().unwrap().to_string();
        let payload = b"native package fixture";
        // Independent filename contract shared with the release bundler, not
        // derived from artifact_name (which is the implementation under test).
        let comment = "timestamp:1\tfile:Captures-2026.10.1101-x86_64-unknown-linux-gnu.AppImage";
        for (version, platform, downloaded, signed_comment, valid, fetches_package) in [
            (
                "2026.10.1101",
                Target::LinuxX64,
                payload.as_slice(),
                comment,
                true,
                true,
            ),
            (
                "2026.10.1102",
                Target::LinuxX64,
                payload.as_slice(),
                comment,
                false,
                false,
            ),
            (
                "2026.10.1101",
                Target::WindowsX64,
                payload.as_slice(),
                comment,
                false,
                false,
            ),
            (
                "2026.10.1101",
                Target::LinuxX64,
                b"tampered bytes".as_slice(),
                comment,
                false,
                true,
            ),
            (
                "2026.10.1101",
                Target::LinuxX64,
                payload.as_slice(),
                "timestamp:1\tfile:Captures-2026.10.1101-x86_64-unknown-linux-gnu.deb",
                false,
                false,
            ),
        ] {
            let signature = minisign::sign(
                None,
                &pair.sk,
                Cursor::new(payload),
                Some(signed_comment),
                None,
            )
            .unwrap();
            let signature = crate::editor_layers::base64(signature.into_string().as_bytes());
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let metadata = serde_json::to_vec(&serde_json::json!({
                "version": version,
                "platforms": {
                    "linux-x86_64": {"url":format!("{url}/package"),"signature":signature},
                    "windows-x86_64": {"url":format!("{url}/package"),"signature":signature}
                }
            }))
            .unwrap();
            let responses = if fetches_package {
                vec![(200, metadata), (200, downloaded.to_vec())]
            } else {
                vec![(200, metadata)]
            };
            let server = super::super::tests::serve(listener, responses);
            let client = Client::new(
                &[&format!("{url}/latest.json")],
                &key,
                Renderer::Wgpu,
                platform,
                "2026.10.1001",
                InstallTarget::Manual,
            )
            .unwrap();
            let cancel = CancelToken::default();
            let pending = client.check(&cancel).unwrap().unwrap();
            let directory = tempfile::tempdir().unwrap();
            // Verifying follows the last byte, once, whenever the download runs;
            // invalid or mismatched signature envelopes are rejected before any
            // package bytes are fetched.
            let events = std::cell::RefCell::new(Vec::new());
            let result = pending.download_verifying(
                directory.path(),
                &cancel,
                |downloaded, _| events.borrow_mut().push(Some(downloaded)),
                || events.borrow_mut().push(None),
            );
            let events = events.into_inner();
            if fetches_package {
                assert_eq!(events.last(), Some(&None), "{events:?}");
                assert_eq!(events.iter().filter(|event| event.is_none()).count(), 1);
                assert_eq!(
                    events[events.len() - 2],
                    Some(downloaded.len() as u64),
                    "{events:?}"
                );
            } else {
                assert!(events.is_empty(), "{events:?}");
            }
            if valid {
                let downloaded = result.unwrap();
                assert_eq!(
                    fs::read(downloaded.directory.path().join("artifact")).unwrap(),
                    payload
                );
            } else {
                assert!(matches!(result, Err(Error::Signature)));
                assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
            }
            let expected_requests: &[&str] = if fetches_package {
                &["/latest.json", "/package"]
            } else {
                &["/latest.json"]
            };
            assert_eq!(server.join().unwrap(), expected_requests);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_quit_install_replaces_without_reopening_and_keeps_the_old_package_until_it_starts() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let installed = root.path().join("Captures.AppImage");
        fs::write(&installed, b"previous version").unwrap();
        fs::set_permissions(&installed, fs::Permissions::from_mode(0o755)).unwrap();
        // Starting it would leave this file behind.
        let launched = root.path().join("launched");
        let payload = format!("#!/bin/sh\ntouch '{}'\n", launched.display()).into_bytes();
        let pair = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let key = PublicKey::decode(&pair.pk.to_box().unwrap().to_string()).unwrap();
        let signature = minisign::sign(
            None,
            &pair.sk,
            Cursor::new(&payload),
            Some("timestamp:1\tfile:Captures-2026.10.1101-x86_64-unknown-linux-gnu.AppImage"),
            None,
        )
        .unwrap();
        let updates = root.path().join("updates");
        let directory = updates.join("captures-preview-quit");
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("artifact"), &payload).unwrap();
        let request = InstallRequest {
            version: "2026.10.1101".into(),
            target: Target::LinuxX64,
            signature: crate::editor_layers::base64(signature.into_string().as_bytes()),
            mldsa65_signature: None,
            installation: InstallTarget::AppImage {
                path: installed.clone(),
            },
            executable: installed.clone(),
            preferences_visible: false,
            preview_artifact_ids: Vec::new(),
            capture_windows: Vec::new(),
            preferences_stacking: None,
            capture_stacking: BTreeMap::new(),
            window_frames: BTreeMap::new(),
            recovery: None,
            patch: None,
            on_quit: true,
        };
        let request_path = directory.join("install.json");
        fs::write(&request_path, serde_json::to_vec(&request).unwrap()).unwrap();
        let lock = root.path().join("package.lock");
        install_with(&request_path, "2026.10.1001", &key, || {
            Ok(fs::File::options()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&lock)?)
        })
        .unwrap();
        assert_eq!(fs::read(&installed).unwrap(), payload);
        std::thread::sleep(Duration::from_millis(200));
        assert!(!launched.exists(), "a quit install never reopens Captures");
        let backups = || -> Vec<PathBuf> {
            fs::read_dir(root.path())
                .unwrap()
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with(".Captures-previous-")
                })
                .collect()
        };
        assert_eq!(backups().len(), 1);
        assert_eq!(fs::read(&backups()[0]).unwrap(), b"previous version");
        assert!(!directory.join("completed").exists());
        assert!(!directory.join("artifact").exists());

        // Another version starting proves nothing about this install.
        finish_quit_installs(&updates, "2026.10.1001");
        assert_eq!(backups().len(), 1);
        assert!(!directory.join("completed").exists());
        // The installed version started healthy: the old package goes.
        finish_quit_installs(&updates, "2026.10.1101");
        assert!(backups().is_empty());
        assert!(directory.join("completed").is_file());
        assert_eq!(fs::read(&installed).unwrap(), payload);
    }

    #[test]
    fn patch_updates_rebuild_the_installed_package_or_fall_back_to_the_full_artifact() {
        let pair = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let key = pair.pk.to_box().unwrap().to_string();
        let sign = |bytes: &[u8], name: &str| {
            let comment = format!("timestamp:1\tfile:{name}");
            let signature =
                minisign::sign(None, &pair.sk, Cursor::new(bytes), Some(&comment), None).unwrap();
            crate::editor_layers::base64(signature.into_string().as_bytes())
        };
        let root = tempfile::tempdir().unwrap();
        // Incompressible, so the patch is a real saving only through bsdiff.
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let old: Vec<u8> = (0..300_000)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u8
            })
            .collect();
        let mut new = old.clone();
        new[4096..4105].copy_from_slice(b"new build");
        let full = b"the full updater artifact".to_vec();
        let write = |path: PathBuf, bytes: &[u8]| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        };
        // Independent of artifact_name and patch_name, the code under test.
        for (target, renderer, platform, folder, program, full_name, patch_name) in [
            (
                Target::MacArm64,
                Renderer::Appkit,
                "darwin-aarch64",
                "Captures.app",
                "Contents/MacOS/captures",
                "Captures-2026.11.2110-aarch64-apple-darwin.app.tar.gz",
                "Captures-2026.11.2110-aarch64-apple-darwin.from-2026.11.2109.capturespatch",
            ),
            (
                Target::WindowsX64,
                Renderer::Wgpu,
                "windows-x86_64",
                "Captures",
                "captures.exe",
                "Captures-2026.11.2110-x86_64-pc-windows-msvc-setup.exe",
                "Captures-2026.11.2110-x86_64-pc-windows-msvc.from-2026.11.2109.capturespatch",
            ),
        ] {
            let case = root.path().join(platform);
            let installed = case.join("installed").join(folder);
            let released = case.join("released").join(folder);
            for (package, binary, notice) in [
                (&installed, &old, b"old notice".as_slice()),
                (&released, &new, b"new notice"),
            ] {
                write(package.join(program), binary);
                write(package.join("notices/LICENSE"), b"same license");
                write(package.join("notices/ffmpeg.txt"), notice);
            }
            let output = case.join(patch_name);
            let summary = delta::make(
                target,
                &installed,
                &Version::parse("2026.11.2109").unwrap(),
                &released,
                &Version::parse("2026.11.2110").unwrap(),
                &output,
            )
            .unwrap();
            assert_eq!((summary.copied, summary.bsdiff), (1, 1), "{summary:?}");
            let patch = fs::read(&output).unwrap();
            assert!(patch.len() < 20_000, "{} bytes", patch.len());
            let installation = match target {
                Target::WindowsX64 => InstallTarget::Windows {
                    executable: installed.join(program),
                },
                _ => InstallTarget::Mac {
                    app: installed.clone(),
                },
            };
            // The patch applies; the installed files changed; and a patch
            // signed for another starting version, with a full artifact signed
            // for another release, never installs anything.
            for scenario in ["patch", "changed install", "wrong names"] {
                let listener = TcpListener::bind("127.0.0.1:0").unwrap();
                let url = format!("http://{}", listener.local_addr().unwrap());
                let (full_signed, patch_signed) = if scenario == "wrong names" {
                    (
                        full_name.replace("2110", "2111"),
                        patch_name.replace("from-2026.11.2109", "from-2026.11.2108"),
                    )
                } else {
                    (full_name.to_owned(), patch_name.to_owned())
                };
                let metadata = serde_json::to_vec(&serde_json::json!({
                    "version": "2026.11.2110",
                    "platforms": {platform: {
                        "url": format!("{url}/full"), "signature": sign(&full, &full_signed),
                        "size": 10 * patch.len(),
                        "patches": [
                            {"from": "2026.11.2108", "url": format!("{url}/older"), "size": 1, "signature": "c2ln"},
                            {"from": "2026.11.2109", "url": format!("{url}/patch"),
                                "size": patch.len(), "signature": sign(&patch, &patch_signed)},
                        ]
                    }}
                }))
                .unwrap();
                // Copied unchanged, so the rebuild must read and check it.
                let license = installed.join("notices/LICENSE");
                if scenario == "changed install" {
                    fs::write(&license, b"same license, edited").unwrap();
                }
                let mut responses = vec![(200, metadata)];
                if scenario != "wrong names" {
                    responses.push((200, patch.clone()));
                    if scenario != "patch" {
                        responses.push((200, full.clone()));
                    }
                }
                let server = super::super::tests::serve(listener, responses);
                let client = Client::new(
                    &[&format!("{url}/latest.json")],
                    &key,
                    renderer,
                    target,
                    "2026.11.2109",
                    installation.clone(),
                )
                .unwrap();
                let cancel = CancelToken::default();
                let pending = client.check(&cancel).unwrap().unwrap();
                assert_eq!(pending.info.size, patch.len() as u64);
                let events = std::cell::RefCell::new(Vec::new());
                let directory = tempfile::tempdir().unwrap();
                let result = pending.download_verifying(
                    directory.path(),
                    &cancel,
                    |_, total| events.borrow_mut().push(Some(total)),
                    || events.borrow_mut().push(None),
                );
                // Verifying comes once, last, whenever a download runs; a
                // signature bound to the wrong filename is rejected before
                // downloading either the patch or the full package.
                let events = events.into_inner();
                let mut expected = vec!["/latest.json"];
                if scenario != "wrong names" {
                    assert_eq!(events.iter().filter(|e| e.is_none()).count(), 1);
                    assert_eq!(events.last(), Some(&None), "{platform} {scenario}");
                    expected.push("/patch");
                } else {
                    assert!(events.is_empty(), "{platform} {scenario}: {events:?}");
                }
                match scenario {
                    "patch" => {
                        let download = result.unwrap();
                        let folder = download.directory.path();
                        assert_eq!(fs::read(folder.join("patch")).unwrap(), patch);
                        assert_eq!(download.request.patch.as_deref(), Some("2026.11.2109"));
                        assert!(!folder.join("artifact").exists());
                        // Only an AppImage keeps the proving rebuild.
                        assert!(!folder.join("stage").exists());
                    }
                    "changed install" => {
                        let download = result.unwrap();
                        let folder = download.directory.path();
                        assert_eq!(fs::read(folder.join("artifact")).unwrap(), full);
                        assert_eq!(download.request.patch, None);
                        assert!(!folder.join("patch").exists());
                        assert_eq!(events[events.len() - 2], Some(full.len() as u64));
                        expected.push("/full");
                        fs::write(&license, b"same license").unwrap();
                    }
                    _ => {
                        assert!(matches!(result, Err(Error::Signature)), "{platform}");
                        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
                    }
                }
                assert_eq!(server.join().unwrap(), expected, "{platform} {scenario}");
            }
            // The installed package is only ever read.
            assert_eq!(fs::read(installed.join(program)).unwrap(), old);
        }
    }

    #[test]
    fn replaced_files_keep_the_previous_ones_and_a_failure_restores_them() {
        let root = tempfile::tempdir().unwrap();
        let installed = root.path().join("Captures");
        let package = root.path().join("package");
        for (folder, prefix) in [(&installed, "old"), (&package, "new")] {
            fs::create_dir_all(folder.join("notices")).unwrap();
            fs::write(folder.join("captures.exe"), format!("{prefix} exe")).unwrap();
            fs::write(
                folder.join("notices/ffmpeg.txt"),
                format!("{prefix} notice"),
            )
            .unwrap();
        }
        fs::write(package.join("added.dll"), "added").unwrap();
        fs::write(installed.join("dropped.dll"), "dropped").unwrap();
        let replaced = replace_files(&installed, &package).unwrap();
        assert_eq!(
            fs::read(installed.join("captures.exe")).unwrap(),
            b"new exe"
        );
        assert_eq!(
            fs::read(installed.join("notices/ffmpeg.txt")).unwrap(),
            b"new notice"
        );
        assert_eq!(fs::read(installed.join("added.dll")).unwrap(), b"added");
        assert_eq!(fs::read(installed.join("dropped.dll")).unwrap(), b"dropped");
        assert_eq!(
            fs::read(installed.join("captures.exe.captures-previous")).unwrap(),
            b"old exe"
        );
        assert_eq!(replaced.len(), 3);
        assert_eq!(
            replaced
                .iter()
                .filter(|(_, previous)| previous.is_none())
                .count(),
            1
        );

        // Top-level files move before nested ones, so this fails after
        // replacing them: `notices` is a file where the package has a folder.
        let installed = root.path().join("failing");
        fs::create_dir_all(&installed).unwrap();
        fs::write(installed.join("captures.exe"), "old exe").unwrap();
        fs::write(installed.join("notices"), "a file").unwrap();
        let package = root.path().join("failing-package");
        fs::create_dir_all(package.join("notices")).unwrap();
        fs::write(package.join("captures.exe"), "new exe").unwrap();
        fs::write(package.join("added.dll"), "added").unwrap();
        fs::write(package.join("notices/ffmpeg.txt"), "new notice").unwrap();
        assert!(replace_files(&installed, &package).is_err());
        let mut left: Vec<_> = fs::read_dir(&installed)
            .unwrap()
            .map(|item| item.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["captures.exe", "notices"]);
        assert_eq!(
            fs::read(installed.join("captures.exe")).unwrap(),
            b"old exe"
        );
        assert_eq!(fs::read(installed.join("notices")).unwrap(), b"a file");
    }

    #[test]
    fn app_archive_rejects_links_and_unrelated_roots_before_publication() {
        for (path, kind, accepted) in [
            (
                "Captures.app/Contents/MacOS/captures",
                tar::EntryType::Regular,
                true,
            ),
            (
                "Other.app/Contents/MacOS/captures",
                tar::EntryType::Regular,
                false,
            ),
            (
                "Captures.app/Contents/MacOS/captures",
                tar::EntryType::Symlink,
                false,
            ),
        ] {
            let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(
                Vec::new(),
                flate2::Compression::fast(),
            ));
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(kind);
            header.set_mode(0o755);
            header.set_size(if kind.is_file() { 6 } else { 0 });
            if kind.is_symlink() {
                header.set_link_name("/outside").unwrap();
            }
            header.set_cksum();
            let bytes: &[u8] = if kind.is_file() { b"native" } else { b"" };
            archive.append_data(&mut header, path, bytes).unwrap();
            let bytes = archive.into_inner().unwrap().finish().unwrap();
            let stage = tempfile::tempdir().unwrap();
            assert_eq!(
                extract_app(bytes.as_slice(), stage.path()).is_ok(),
                accepted
            );
            if accepted {
                assert_eq!(fs::read(stage.path().join(path)).unwrap(), b"native");
            } else {
                assert_eq!(fs::read_dir(stage.path()).unwrap().count(), 0);
            }
        }
    }

    #[test]
    fn mldsa65_hybrid_signing_and_sidecar_verification_enforces_both_signatures() {
        let dir = tempfile::tempdir().unwrap();
        let seed_bytes = [0x37u8; MLDSA65_SEED_BYTES];
        let seed_file = dir.path().join("mldsa.seed");
        fs::write(&seed_file, crate::editor_layers::base64(&seed_bytes)).unwrap();

        let mldsa_pub_b64 = mldsa_public_key_from_seed_file(&seed_file).unwrap();
        let mldsa_pub = decode_mldsa_public_key(&mldsa_pub_b64).unwrap();
        assert_eq!(mldsa_pub.0.len(), MLDSA65_PUBLIC_KEY_BYTES);

        let target = Target::LinuxX64;
        let version = "2026.12.501";
        let name = artifact_name(target, version);
        let payload = b"captures hybrid release payload".to_vec();
        let artifact_path = dir.path().join(&name);
        fs::write(&artifact_path, &payload).unwrap();

        sign_mldsa_file(&seed_file, &artifact_path).unwrap();
        let mldsa_sig = fs::read_to_string(dir.path().join(format!("{name}.mldsa65.sig"))).unwrap();
        assert_eq!(
            decode_envelope(&mldsa_sig).unwrap().len(),
            MLDSA65_SIGNATURE_BYTES
        );
        verify_mldsa_named(&mldsa_pub, &mldsa_sig, &payload, &name).unwrap();
        // Wrong filename binding or tampered payload fails even with a real signature.
        assert!(matches!(
            verify_mldsa_named(&mldsa_pub, &mldsa_sig, &payload, "other.AppImage"),
            Err(Error::Signature)
        ));
        assert!(matches!(
            verify_mldsa_named(&mldsa_pub, &mldsa_sig, b"tampered", &name),
            Err(Error::Signature)
        ));

        // End-to-end Client + Pending download with minisign + ML-DSA-65 sidecar.
        let pair = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let comment = format!("timestamp:1\tfile:{name}");
        let minisig = minisign::sign(
            None,
            &pair.sk,
            std::io::Cursor::new(&payload),
            Some(&comment),
            None,
        )
        .unwrap();
        let minisig_b64 = crate::editor_layers::base64(minisig.into_string().as_bytes());
        let pub_text = pair.pk.to_box().unwrap().to_string();

        // Both signatures valid -> succeeds and populates InstallRequest.mldsa65_signature.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let manifest_bytes = serde_json::to_vec(&serde_json::json!({
            "version": version,
            "platforms": {
                "linux-x86_64": {
                    "url": format!("{url}/{name}"),
                    "signature": minisig_b64,
                    "size": payload.len(),
                }
            }
        }))
        .unwrap();
        let server = crate::updater::tests::serve(
            listener,
            vec![
                (200, manifest_bytes.clone()),
                (200, payload.clone()),
                (200, mldsa_sig.as_bytes().to_vec()),
            ],
        );
        let client = Client::new(
            &[&format!("{url}/latest.json")],
            &pub_text,
            Renderer::Wgpu,
            target,
            "2026.12.500",
            InstallTarget::Manual,
        )
        .unwrap()
        .with_mldsa_public_key(&mldsa_pub_b64)
        .unwrap();
        let pending = client.check(&CancelToken::default()).unwrap().unwrap();
        let download = pending
            .download(dir.path(), &CancelToken::default(), |_, _| {})
            .unwrap();
        assert_eq!(
            download.request.mldsa65_signature.as_deref(),
            Some(mldsa_sig.trim())
        );
        assert_eq!(
            server.join().unwrap(),
            vec![
                "/latest.json",
                &format!("/{name}"),
                &format!("/{name}.mldsa65.sig"),
            ]
        );

        // Missing .mldsa65.sig (404) -> rejected even though minisign is valid.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let manifest_bytes = serde_json::to_vec(&serde_json::json!({
            "version": version,
            "platforms": {
                "linux-x86_64": {
                    "url": format!("{url}/{name}"),
                    "signature": minisig_b64,
                    "size": payload.len(),
                }
            }
        }))
        .unwrap();
        let server = crate::updater::tests::serve(
            listener,
            vec![
                (200, manifest_bytes),
                (200, payload.clone()),
                (404, Vec::new()),
            ],
        );
        let client = Client::new(
            &[&format!("{url}/latest.json")],
            &pub_text,
            Renderer::Wgpu,
            target,
            "2026.12.500",
            InstallTarget::Manual,
        )
        .unwrap()
        .with_mldsa_public_key(&mldsa_pub_b64)
        .unwrap();
        let pending = client.check(&CancelToken::default()).unwrap().unwrap();
        assert!(
            pending
                .download(dir.path(), &CancelToken::default(), |_, _| {})
                .is_err()
        );
        server.join().unwrap();
    }
}
