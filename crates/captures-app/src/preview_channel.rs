//! Installed native Preview identity and first-run data handoff. Development
//! workbenches never opt into this channel simply by being built in release mode.
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
};

use captures_media::CancelToken;
use serde::{Deserialize, Serialize};

pub const IDENTITY: &str = "io.github.joswayski.captures";
pub const PROFILE_MARKER: &str = ".captures-native-preview-profile.json";

pub const fn version() -> Option<&'static str> {
    option_env!("CAPTURES_NATIVE_PREVIEW_VERSION")
}

/// Side-by-side test installers (`native-preview-build.mjs --side-by-side`)
/// set `CAPTURES_NATIVE_PREVIEW_TEST`: they keep the Preview profile and
/// launch behavior but never check, download or install from the real feed,
/// including through startup recovery, so they cannot replace the installed
/// Captures. Staging builds (`--staging`) are side-by-side test installs that
/// update only from their compiled-in `CAPTURES_NATIVE_PREVIEW_FEED`.
pub const fn updates_enabled() -> bool {
    version().is_some() && (!TEST || staging_feed().is_some())
}

const TEST: bool = option_env!("CAPTURES_NATIVE_PREVIEW_TEST").is_some();

/// The only update feed of a staging build; `None` for every other build.
pub const fn staging_feed() -> Option<&'static str> {
    if TEST {
        option_env!("CAPTURES_NATIVE_PREVIEW_FEED")
    } else {
        None
    }
}

/// Installed package names the updater may replace. Test installs use the
/// side-by-side identity from `native-preview-build.mjs`.
pub const APP_BUNDLE: &str = if TEST {
    "Captures Native Test.app"
} else {
    "Captures.app"
};
pub const EXECUTABLE: &str = if TEST {
    "captures-native-test"
} else {
    "captures"
};
pub const BUNDLE_IDENTIFIER: &str = if TEST {
    "io.github.joswayski.captures.nativetest"
} else {
    IDENTITY
};

/// The tray tooltip, so a side-by-side test install is distinguishable from
/// the installed Captures in the notification area.
pub const TRAY_NAME: &str = if TEST {
    "Captures Native Test"
} else {
    "Captures"
};

/// The installed channel's login item name. Test installs use their own, so
/// neither first-run enrollment nor their Preferences toggle can replace the
/// installed Captures login item.
pub const LOGIN_ITEM_NAME: &str = if TEST {
    "CapturesNativeTest"
} else {
    "Captures"
};

pub fn public_key() -> Option<&'static str> {
    option_env!("CAPTURES_NATIVE_PREVIEW_PUBLIC_KEY")
}

pub fn mldsa_public_key() -> Option<&'static str> {
    option_env!("CAPTURES_NATIVE_PREVIEW_MLDSA_PUBLIC_KEY")
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// Desktop launchers using %U pass local file URIs, not filesystem paths.
pub fn local_media_path(argument: PathBuf) -> Result<PathBuf, String> {
    if let Some(value) = argument.to_str().filter(|value| value.starts_with("file:")) {
        return reqwest::Url::parse(value)
            .map_err(|_| "Invalid local file URL".to_owned())?
            .to_file_path()
            .map_err(|_| "Open With accepts only local file URLs".to_owned());
    }
    Ok(argument)
}

#[derive(Debug, Serialize)]
pub struct Startup {
    pub version: String,
    pub settings_file: PathBuf,
    pub history_root: PathBuf,
    pub imported: bool,
}

/// Kept for the entire host lifetime, including all worker shutdown. An update
/// helper takes the exclusive counterpart before touching installed binaries.
pub fn package_use() -> Result<Option<File>, String> {
    if version().is_none() {
        return Ok(None);
    }
    let file = package_lock()?;
    file.try_lock_shared()
        .map_err(|_| "A Captures update is being installed. Try again shortly.")?;
    Ok(Some(file))
}

pub fn package_lock() -> Result<File, String> {
    let profile = profile_path()?;
    let parent = profile.parent().ok_or("Captures profile has no parent")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let path = parent.join("package-use.lock");
    regular_or_absent(&path)?;
    File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|e| e.to_string())
}

pub fn profile_path() -> Result<PathBuf, String> {
    std::path::absolute(captures_settings::native_preview_profile_path()).map_err(|e| e.to_string())
}

/// Called before profile election. The import lock serializes concurrent cold
/// launches; a published profile is validated, never overwritten or reimported.
pub fn startup() -> Result<Option<Startup>, String> {
    let Some(version) = version() else {
        return Ok(None);
    };
    semver::Version::parse(version).map_err(|_| "Invalid installed version")?;
    let destination = profile_path()?;
    let settings = std::path::absolute(captures_settings::shipping_settings_path())
        .map_err(|e| e.to_string())?;
    let data = captures_settings::shipping_data_directory()
        .ok_or("Could not locate the previous Captures data directory")?;
    let imported = prepare_profile(&settings, &data, &destination, ensure_previous_app_stopped)?;
    let updates_dir = destination.join("updates");
    std::thread::spawn(move || {
        if let Ok(entries) = fs::read_dir(updates_dir) {
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("captures-preview-")
                    && entry.file_type().is_ok_and(|kind| kind.is_dir())
                    && entry.path().join("completed").is_file()
                {
                    let _ = fs::remove_dir_all(entry.path());
                }
            }
        }
    });
    Ok(Some(Startup {
        version: version.into(),
        settings_file: destination.join("settings.json"),
        history_root: destination.join("history"),
        imported,
    }))
}

fn regular_or_absent(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
        Ok(_) => Err("Captures profile metadata must be a regular file, not a link".into()),
    }
}

fn prepare_profile(
    settings: &Path,
    data: &Path,
    destination: &Path,
    require_stopped: impl Fn() -> Result<(), String>,
) -> Result<bool, String> {
    let parent = destination
        .parent()
        .ok_or("Captures profile has no parent")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let lock_path = parent.join("first-launch.lock");
    regular_or_absent(&lock_path)?;
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)
        .map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;
    match fs::symlink_metadata(destination) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
            validate_profile(destination)?;
            if !previous_app_used_since_import(settings, data, destination) {
                return Ok(false);
            }
            // The Tauri app ran after this import (native, then back to
            // Tauri, then native again). Keep that copy beside the new one
            // and import the newer Tauri data.
            require_stopped()?;
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_secs();
            fs::rename(
                destination,
                parent.join(format!("profile-superseded-{stamp}")),
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(_) => return Err("Captures profile is not a real directory".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    // Missing settings and data are normal on a new install. Supply private
    // defaults without creating or changing anything in the previous profile.
    let defaults = tempfile::tempdir().map_err(|e| e.to_string())?;
    let settings_source = match fs::symlink_metadata(settings) {
        Ok(_) => {
            require_stopped()?;
            settings.to_owned()
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let path = defaults.path().join("settings.json");
            captures_settings::write_atomic(&path, &captures_settings::AppSettings::default())
                .map_err(|e| e.to_string())?;
            path
        }
        Err(error) => return Err(error.to_string()),
    };
    let data_source = match fs::symlink_metadata(data) {
        Ok(_) => {
            require_stopped()?;
            data.to_owned()
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let path = defaults.path().join("data");
            fs::create_dir(&path).map_err(|e| e.to_string())?;
            path
        }
        Err(error) => return Err(error.to_string()),
    };
    crate::profile_import::import_preview_profile(
        &settings_source,
        &data_source,
        destination,
        &CancelToken::default(),
    )
    .map_err(|e| e.to_string())?;
    validate_profile(destination)?;
    // Empty installs have no History tree until the host opens it. Login
    // registration needs its canonical path before that happens.
    let history = destination.join("history");
    fs::create_dir_all(&history).map_err(|e| e.to_string())?;
    // Enroll only the installed channel's first profile. Subsequent launches
    // leave the OS-authoritative Preferences Off choice alone; development
    // imports, fixtures and side-by-side test and staging installs never
    // enroll a login entry.
    if version().is_some()
        && !TEST
        && captures_settings::load(&destination.join("settings.json"))
            .map_err(|e| e.to_string())?
            .launch_at_login
        && let Err(error) =
            crate::login_item::configure(&history, &destination.join("settings.json"), Some(true))
    {
        eprintln!("Could not enable launch at login; retry in Preferences: {error}");
    }
    Ok(settings_source == settings || data_source == data)
}

/// Whether the previous app's settings or data changed after `profile` was
/// imported. Only that app writes them, so a change means it ran since.
fn previous_app_used_since_import(settings: &Path, data: &Path, profile: &Path) -> bool {
    fn any_newer_than(path: &Path, cutoff: std::time::SystemTime) -> bool {
        let Ok(metadata) = fs::symlink_metadata(path) else {
            return false;
        };
        if metadata.modified().is_ok_and(|modified| modified > cutoff) {
            return true;
        }
        if metadata.is_dir()
            && let Ok(entries) = fs::read_dir(path)
        {
            for entry in entries.flatten() {
                if any_newer_than(&entry.path(), cutoff) {
                    return true;
                }
            }
        }
        false
    }
    let Some(imported) = fs::metadata(profile.join("import-receipt.json"))
        .and_then(|metadata| metadata.modified())
        .ok()
    else {
        return false;
    };
    if any_newer_than(settings, imported) {
        return true;
    }
    if fs::symlink_metadata(data).is_err() {
        return false;
    }
    crate::profile_import::ROOTS
        .iter()
        .any(|(root, _)| any_newer_than(&data.join(root), imported))
}

fn validate_profile(root: &Path) -> Result<(), String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Marker {
        schema_version: u8,
        identity: String,
        root: PathBuf,
    }
    let marker_path = root.join(PROFILE_MARKER);
    regular_or_absent(&marker_path)?;
    let bytes = fs::read(&marker_path).map_err(|e| e.to_string())?;
    if bytes.len() > 16 * 1024 {
        return Err("Captures profile marker is too large".into());
    }
    let marker: Marker = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if marker.schema_version != 1
        || marker.identity != IDENTITY
        || marker.root != root.canonicalize().map_err(|e| e.to_string())?
    {
        return Err("Captures profile belongs to a different location or application".into());
    }
    let settings_path = root.join("settings.json");
    match fs::symlink_metadata(&settings_path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err("Captures settings are missing".into())
        }
        Err(error) => Err(error.to_string()),
        Ok(_) => Err("Captures profile metadata must be a regular file, not a link".into()),
    }
}

fn ensure_previous_app_stopped() -> Result<(), String> {
    // The installed binary name is deliberately preserved across the cutover.
    // Only the first import needs this additional check: later launches use an
    // isolated profile and the native primary-instance protocol.
    // Tauri's restart spawns the replacement before exiting. Allow that brief
    // overlap, but never import while the previous process is still present.
    let started = std::time::Instant::now();
    while previous_app_running()? {
        if started.elapsed() >= std::time::Duration::from_secs(5) {
            return Err("Quit every other Captures app, then open Captures again to import your captures safely.".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Ok(())
}

fn previous_app_running() -> Result<bool, String> {
    #[cfg(windows)]
    use std::os::windows::process::CommandExt;

    #[cfg(windows)]
    let output = std::process::Command::new("powershell.exe")
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW: first-import polling stays in the background.
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            // Windows PowerShell exits 1 when no process matches, even with
            // SilentlyContinue, which made every first import fail as "could
            // not confirm". Exit 0 once the listing ran; a missing or failing
            // PowerShell still errors below.
            "Get-Process -Name captures -ErrorAction SilentlyContinue | ForEach-Object { $_.Id }; exit 0",
        ])
        .output()
        .map_err(|e| e.to_string())?;
    #[cfg(not(windows))]
    let output = std::process::Command::new("ps")
        .args(["-A", "-o", "pid=,comm="])
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err("Could not confirm that the previous Captures app is stopped".into());
    }
    let text = String::from_utf8(output.stdout).map_err(|e| e.to_string())?;
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(pid) = fields.next().and_then(|value| value.parse::<u32>().ok()) else {
            continue;
        };
        #[cfg(not(windows))]
        if !fields
            .next()
            .and_then(|value| Path::new(value).file_name())
            .is_some_and(|name| name == "captures" || name == "Captures")
        {
            continue;
        }
        if pid != std::process::id() {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_handoff_preserves_preferences_and_never_reimports_existing_data() {
        let temp = tempfile::tempdir().unwrap();
        let settings = temp.path().join("old-settings.json");
        let data = temp.path().join("old-data");
        let profile = temp.path().join("preview");
        fs::create_dir(&data).unwrap();
        let original = captures_settings::AppSettings {
            output_directory: temp
                .path()
                .join("my-exports")
                .to_string_lossy()
                .into_owned(),
            launch_at_login: true,
            onboarding_completed: true,
            ..Default::default()
        };
        captures_settings::write_atomic(&settings, &original).unwrap();
        let before = fs::read(&settings).unwrap();
        assert!(prepare_profile(&settings, &data, &profile, || Ok(())).unwrap());
        let mut migrated = captures_settings::load(&profile.join("settings.json")).unwrap();
        assert_eq!(migrated.output_directory, original.output_directory);
        assert!(migrated.launch_at_login && migrated.onboarding_completed);
        assert_eq!(fs::read(&settings).unwrap(), before);
        assert_eq!(
            fs::read(profile.join("source-snapshot/settings.json")).unwrap(),
            before
        );
        assert!(
            !profile
                .join(".captures-native-development-profile.json")
                .exists()
        );
        migrated.launch_at_login = false;
        captures_settings::write_atomic(&profile.join("settings.json"), &migrated).unwrap();
        assert!(!prepare_profile(&settings, &data, &profile, || panic!("not importing")).unwrap());
        assert!(
            !captures_settings::load(&profile.join("settings.json"))
                .unwrap()
                .launch_at_login
        );

        // Back on Tauri after that import: its newer data is imported again,
        // and the earlier native profile is kept beside the new one.
        let returned = captures_settings::AppSettings {
            output_directory: temp.path().join("later").to_string_lossy().into_owned(),
            ..original
        };
        File::options()
            .write(true)
            .open(profile.join("import-receipt.json"))
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60))
            .unwrap();
        captures_settings::write_atomic(&settings, &returned).unwrap();
        assert!(prepare_profile(&settings, &data, &profile, || Ok(())).unwrap());
        assert_eq!(
            captures_settings::load(&profile.join("settings.json"))
                .unwrap()
                .output_directory,
            returned.output_directory
        );
        let kept: Vec<_> = fs::read_dir(temp.path())
            .unwrap()
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("profile-superseded-")
            })
            .collect();
        assert_eq!(kept.len(), 1);
        assert!(
            !captures_settings::load(&kept[0].path().join("settings.json"))
                .unwrap()
                .launch_at_login
        );
        assert!(!prepare_profile(&settings, &data, &profile, || panic!("not importing")).unwrap());
    }

    #[test]
    fn fresh_install_never_creates_a_shipping_profile_and_rejects_unenrolled_destination() {
        let temp = tempfile::tempdir().unwrap();
        let settings = temp.path().join("missing/settings.json");
        let data = temp.path().join("missing-data");
        let profile = temp.path().join("preview");
        assert!(!prepare_profile(&settings, &data, &profile, || panic!("no source")).unwrap());
        assert!(!settings.exists() && !data.exists());
        assert!(profile.join("settings.json").is_file());
        assert!(profile.join("history").is_dir());
        assert!(
            captures_settings::load(&profile.join("settings.json"))
                .unwrap()
                .launch_at_login
        );
        let invalid = temp.path().join("unrelated");
        fs::create_dir(&invalid).unwrap();
        fs::write(invalid.join("keep.txt"), b"not ours").unwrap();
        assert!(prepare_profile(&settings, &data, &invalid, || Ok(())).is_err());
        assert_eq!(fs::read(invalid.join("keep.txt")).unwrap(), b"not ours");
    }
}
