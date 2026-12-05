//! Live-primary-only local diagnostics. No network or capture-file collection.
use std::{path::Path, sync::Arc};

use captures_feedback::crash_diagnostics::{CrashSession, DiagnosticPreview};
use captures_session::ShutdownMonitor;
use serde::Serialize;

/// All text the host can copy or explicitly add to its editable Feedback draft.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Review {
    pub title: &'static str,
    pub explanation: &'static str,
    pub summary: String,
    pub unclean_exit: bool,
    pub has_exception_evidence: bool,
}

impl Review {
    pub fn from_preview(preview: DiagnosticPreview) -> Option<Self> {
        if !preview.unclean_exit && !preview.has_exception_evidence() {
            return None;
        }
        let has_exception_evidence = preview.has_exception_evidence();
        let title = if has_exception_evidence {
            "Previous session exception evidence"
        } else {
            "Previous session did not close normally"
        };
        let explanation = "Review the local summary before sharing it. A forced stop or power loss is not proof of a crash. Nothing has been sent. Captures, logs and environment variables are not attached.";
        let mut summary = format!("{title}\n");
        if let Some(panic) = preview.rust_panic {
            summary.push_str("\nRedacted Rust panic:\n");
            summary.push_str(&panic);
        }
        if let Some(report) = preview.os_report {
            summary.push_str("\n\nRedacted OS exception summary:\n");
            summary.push_str(&report);
        }
        if !has_exception_evidence {
            summary
                .push_str("\nA session marker remained; no panic or OS exception was confirmed.");
        }
        Some(Self {
            title,
            explanation,
            summary,
            unclean_exit: preview.unclean_exit,
            has_exception_evidence,
        })
    }
}

/// Construct only after winning profile election. Clean/disarm before releasing
/// that election, and resume only after reacquiring it on a failed restart.
pub struct Session {
    evidence: Arc<CrashSession>,
    shutdown: ShutdownMonitor,
}

impl Session {
    pub fn start(profile: &Path) -> Result<Self, String> {
        let evidence = Arc::new(
            CrashSession::start(profile).map_err(|_| "Local diagnostics could not start.")?,
        );
        let cancelled = evidence.clone();
        let shutdown = match ShutdownMonitor::install(evidence.clean_exit_paths(), move || {
            if cancelled.resume_after_cancelled_exit().is_err() {
                eprintln!("Captures could not restore diagnostics after cancelled OS shutdown.");
            }
        }) {
            Ok(shutdown) => shutdown,
            Err(_) => {
                let _ = evidence.mark_clean_exit();
                return Err("Local diagnostics could not register OS shutdown handling.".into());
            }
        };
        evidence.install_panic_hook();
        Ok(Self { evidence, shutdown })
    }

    pub fn preview(&self) -> Option<Review> {
        let mut preview = self.evidence.preview();
        if preview.unclean_exit && preview.os_report.is_none() {
            preview.os_report = latest_os_report(preview.previous_session_started_at);
        }
        Review::from_preview(preview)
    }

    pub fn dismiss(&self) -> Result<(), String> {
        self.evidence
            .dismiss_previous()
            .map_err(|_| "Previous-session evidence could not be dismissed.".into())
    }

    pub fn clean_exit(&self) -> Result<(), String> {
        self.shutdown.disarm();
        self.evidence
            .mark_clean_exit()
            .map_err(|_| "Local diagnostics could not close cleanly.".into())
    }

    pub fn resume(&self) -> Result<(), String> {
        self.evidence
            .resume_after_cancelled_exit()
            .map_err(|_| "Local diagnostics could not resume.".to_owned())?;
        self.shutdown.rearm();
        Ok(())
    }
}

/// Shipping `latest_macos_crash_snippet`: a Swift or AppKit crash leaves no
/// Rust panic, so the newest matching DiagnosticReports file from the prior
/// session is summarized after the report's own process name is checked.
#[cfg(target_os = "macos")]
fn latest_os_report(started: Option<std::time::SystemTime>) -> Option<String> {
    use captures_feedback::crash_diagnostics::{ReportIdentity, summarize_report_path};
    let executable = std::env::current_exe().ok()?;
    let name = executable.file_name()?.to_str()?.to_owned();
    let reports =
        std::path::PathBuf::from(std::env::var_os("HOME")?).join("Library/Logs/DiagnosticReports");
    newest_report(&reports, &name).and_then(|(modified, path)| {
        summarize_report_path(
            &path,
            modified,
            started,
            &ReportIdentity {
                executable_name: &name,
                bundle_id: None,
                executable_path: None,
            },
        )
        .ok()
        .flatten()
    })
}

/// Shipping `latest_windows_crash_snippet`: a native crash leaves no Rust
/// panic, so the newest Windows Error Reporting report from the prior
/// session whose own Application Name is this executable is summarized.
#[cfg(target_os = "windows")]
fn latest_os_report(started: Option<std::time::SystemTime>) -> Option<String> {
    let executable = std::env::current_exe().ok()?;
    let name = executable.file_name()?.to_str()?;
    let wer = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
        .join("Microsoft")
        .join("Windows")
        .join("WER");
    newest_wer_summary(
        &[wer.join("ReportArchive"), wer.join("ReportQueue")],
        started,
        name,
    )
}

/// Shipping `latest_linux_crash_snippet` read Apport's reports (`/var/crash`,
/// `~/.cache/apport`; Ubuntu); distributions that hand crashes to
/// systemd-coredump instead (Fedora, Arch, Debian) are asked through
/// `coredumpctl`. Either way the report's own executable must be this one.
#[cfg(target_os = "linux")]
fn latest_os_report(started: Option<std::time::SystemTime>) -> Option<String> {
    let executable = std::env::current_exe().ok()?;
    let name = executable.file_name()?.to_str()?;
    let mut apport = vec![std::path::PathBuf::from("/var/crash")];
    if let Some(home) = std::env::var_os("HOME") {
        apport.push(std::path::PathBuf::from(home).join(".cache/apport"));
    }
    newest_apport_summary(&apport, started, name)
        .or_else(|| coredump_summary(&coredumpctl_list(started)?, started, name))
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn latest_os_report(_started: Option<std::time::SystemTime>) -> Option<String> {
    None
}

/// The newest Apport `.crash` report in `directories` from the prior session
/// whose own ExecutablePath is `executable`, summarized.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn newest_apport_summary(
    directories: &[std::path::PathBuf],
    started: Option<std::time::SystemTime>,
    executable: &str,
) -> Option<String> {
    use captures_feedback::crash_diagnostics::{ReportIdentity, summarize_report_path};
    let mut reports: Vec<_> = directories
        .iter()
        .filter_map(|directory| std::fs::read_dir(directory).ok())
        .flatten()
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            (path.extension()? == "crash").then_some(())?;
            Some((path.metadata().ok()?.modified().ok()?, path))
        })
        .collect();
    reports.sort_by(|a, b| b.0.cmp(&a.0));
    let identity = ReportIdentity {
        executable_name: executable,
        bundle_id: None,
        executable_path: None,
    };
    reports.into_iter().find_map(|(modified, path)| {
        summarize_report_path(&path, modified, started, &identity)
            .ok()
            .flatten()
    })
}

/// `coredumpctl --json=short list` for the prior session, or `None` when
/// systemd-coredump is absent or does not answer within 1.5 s (this runs on
/// launch after an unclean exit).
#[cfg(target_os = "linux")]
fn coredumpctl_list(started: Option<std::time::SystemTime>) -> Option<String> {
    use std::io::Read as _;
    use std::time::{Duration, Instant, UNIX_EPOCH};
    let since = started
        .unwrap_or_else(|| std::time::SystemTime::now() - Duration::from_secs(24 * 60 * 60))
        .checked_sub(Duration::from_secs(5))?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs();
    let mut child = std::process::Command::new("coredumpctl")
        .args([
            "--json=short",
            "--no-pager",
            &format!("--since=@{since}"),
            "list",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    // Drain stdout concurrently so >64 KiB of coredumpctl JSON cannot fill the
    // OS pipe buffer and deadlock `child.try_wait()` until the 1.5 s timeout.
    let reader = std::thread::spawn(move || {
        let mut output = String::new();
        stdout.take(256 * 1024).read_to_string(&mut output).ok()?;
        Some(output)
    });
    let deadline = Instant::now() + Duration::from_millis(1_500);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return reader.join().ok().flatten(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return None;
            }
        }
    }
}

/// The newest systemd-coredump entry in `list` (coredumpctl's `--json=short`
/// array: `time` in microseconds, `sig`, `exe`) from the prior session whose
/// executable is `executable`, summarized through the shared Apport fields
/// so identity checks and redaction match the other reports.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn coredump_summary(
    list: &str,
    started: Option<std::time::SystemTime>,
    executable: &str,
) -> Option<String> {
    use captures_feedback::crash_diagnostics::{ReportIdentity, summarize_report_text};
    use std::time::{Duration, UNIX_EPOCH};
    let entries: Vec<serde_json::Value> = serde_json::from_str(list).ok()?;
    let identity = ReportIdentity {
        executable_name: executable,
        bundle_id: None,
        executable_path: None,
    };
    let floor = started.and_then(|start| start.checked_sub(Duration::from_secs(5)));
    entries.iter().rev().find_map(|entry| {
        let time = UNIX_EPOCH + Duration::from_micros(entry.get("time")?.as_u64()?);
        if floor.is_some_and(|floor| time < floor) {
            return None;
        }
        let exe = entry.get("exe")?.as_str()?;
        // A number, or a signal name from newer format-table output.
        let signal = entry.get("sig").and_then(|sig| match sig {
            serde_json::Value::Number(number) => Some(number.to_string()),
            serde_json::Value::String(name) => Some(name.clone()),
            _ => None,
        })?;
        summarize_report_text(
            &format!("ProblemType: Crash\nExecutablePath: {exe}\nSignal: {signal}\n"),
            &identity,
        )
    })
}

/// The newest `Report.wer` in `directories`' report folders that belongs to
/// `executable` and the prior session, summarized. WER names folders after a
/// truncated executable name, so each recent report's own Application Name
/// decides, newest first.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn newest_wer_summary(
    directories: &[std::path::PathBuf],
    started: Option<std::time::SystemTime>,
    executable: &str,
) -> Option<String> {
    use captures_feedback::crash_diagnostics::{ReportIdentity, summarize_report_path};
    let mut reports: Vec<_> = directories
        .iter()
        .filter_map(|directory| std::fs::read_dir(directory).ok())
        .flatten()
        .filter_map(|entry| {
            let report = entry.ok()?.path().join("Report.wer");
            Some((report.metadata().ok()?.modified().ok()?, report))
        })
        .collect();
    reports.sort_by(|a, b| b.0.cmp(&a.0));
    let identity = ReportIdentity {
        executable_name: executable,
        bundle_id: None,
        executable_path: None,
    };
    reports.into_iter().find_map(|(modified, path)| {
        summarize_report_path(&path, modified, started, &identity)
            .ok()
            .flatten()
    })
}

/// The newest `<process>-*.ips` or `.crash` report in `directory`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn newest_report(
    directory: &Path,
    process: &str,
) -> Option<(std::time::SystemTime, std::path::PathBuf)> {
    let prefix = format!("{process}-");
    std::fs::read_dir(directory)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            (name.starts_with(&prefix) && (name.ends_with(".ips") || name.ends_with(".crash")))
                .then_some(())?;
            Some((entry.metadata().ok()?.modified().ok()?, entry.path()))
        })
        .max_by_key(|(modified, _)| *modified)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coredump_summary_takes_this_executables_newest_session_crash() {
        use std::time::{Duration, UNIX_EPOCH};
        let started = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let at = |secs: u64| (secs * 1_000_000).to_string();
        let list = format!(
            r#"[{{"time":{},"pid":1,"sig":6,"exe":"/usr/bin/captures","corefile":"present"}},
                {{"time":{},"pid":2,"sig":11,"exe":"/usr/bin/captures","corefile":"present"}},
                {{"time":{},"pid":3,"sig":4,"exe":"/usr/bin/captures-helper","corefile":"none"}}]"#,
            at(1_799_999_000),
            at(1_800_000_100),
            at(1_800_000_200),
        );
        // The helper is newer but another program; the SIGABRT predates the session.
        let summary = coredump_summary(&list, Some(started), "captures").unwrap();
        assert!(summary.contains("Signal: 11"), "{summary}");
        assert!(
            summary.contains("Executable: /usr/bin/captures"),
            "{summary}"
        );
        let earlier = UNIX_EPOCH + Duration::from_secs(1_799_998_000);
        assert!(
            coredump_summary(&list, Some(earlier), "captures")
                .unwrap()
                .contains("Signal: 11")
        );
        let later = UNIX_EPOCH + Duration::from_secs(1_800_000_150);
        assert!(coredump_summary(&list, Some(later), "captures").is_none());
        assert!(coredump_summary("No coredumps found.", Some(started), "captures").is_none());
        let named = list.replace(r#""sig":11"#, r#""sig":"SEGV""#);
        assert!(
            coredump_summary(&named, Some(started), "captures")
                .unwrap()
                .contains("Signal: SEGV")
        );
    }

    #[test]
    fn newest_apport_summary_reads_this_executables_crash_file() {
        let root = tempfile::tempdir().unwrap();
        let write = |name: &str, exe: &str, signal: u8, age: u64| {
            let path = root.path().join(name);
            std::fs::write(
                &path,
                format!("ProblemType: Crash\nExecutablePath: {exe}\nSignal: {signal}\n"),
            )
            .unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(age))
                .unwrap();
        };
        write("_usr_bin_captures.1000.crash", "/usr/bin/captures", 11, 60);
        write("_usr_bin_other.1000.crash", "/usr/bin/other", 6, 1);
        write("_usr_bin_captures.1000.upload", "/usr/bin/captures", 4, 0);
        let started = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
        let directories = [root.path().to_path_buf(), root.path().join("missing")];
        let summary = newest_apport_summary(&directories, Some(started), "captures").unwrap();
        assert!(summary.contains("Signal: 11"), "{summary}");
        let after = std::time::SystemTime::now() - std::time::Duration::from_secs(30);
        assert!(newest_apport_summary(&directories, Some(after), "captures").is_none());
    }

    #[test]
    fn newest_report_picks_this_process_latest_crash_only() {
        let directory = tempfile::tempdir().unwrap();
        let write = |name: &str, age: u64| {
            let path = directory.path().join(name);
            std::fs::write(&path, "{}").unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(age))
                .unwrap();
        };
        write("CapturesNative-2026-11-20-old.ips", 600);
        write("CapturesNative-2026-11-22-new.ips", 60);
        write("CapturesNativeHelper-2026-11-22-newer.ips", 1);
        write("CapturesNative-2026-11-22-newest.diag", 0);
        let (_, path) = newest_report(directory.path(), "CapturesNative").unwrap();
        assert!(path.ends_with("CapturesNative-2026-11-22-new.ips"));
        assert!(newest_report(directory.path(), "Other").is_none());
    }

    #[test]
    fn newest_wer_summary_reads_this_executables_report_from_the_session() {
        let root = tempfile::tempdir().unwrap();
        let (archive, queue) = (
            root.path().join("ReportArchive"),
            root.path().join("ReportQueue"),
        );
        let started = std::time::SystemTime::now() - std::time::Duration::from_secs(300);
        // WER writes UTF-16LE with a byte-order mark.
        let write = |directory: &Path, folder: &str, app: &str, code: &str, age: u64| {
            let folder = directory.join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            let text = format!(
                "Version=1\r\nEventType=APPCRASH\r\nSig[0].Name=Application Name\r\n\
                 Sig[0].Value={app}\r\nSig[3].Name=Fault Module Name\r\nSig[3].Value=d2d1.dll\r\n\
                 Sig[6].Name=Exception Code\r\nSig[6].Value={code}\r\n"
            );
            let mut bytes = vec![0xff, 0xfe];
            bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
            let path = folder.join("Report.wer");
            std::fs::write(&path, bytes).unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(age))
                .unwrap();
        };
        // Before the session, ours; during it, ours (queued) and a newer
        // crash of another app whose folder name also starts like ours.
        write(
            &archive,
            "AppCrash_Captures.exe_old",
            "Captures.exe",
            "c0000409",
            600,
        );
        write(
            &queue,
            "AppCrash_Captures.exe_new",
            "Captures.exe",
            "c0000005",
            120,
        );
        write(
            &archive,
            "AppCrash_CapturesHelper_x",
            "CapturesHelper.exe",
            "c0000374",
            10,
        );
        std::fs::create_dir_all(archive.join("NonCritical_x")).unwrap();
        let summary = newest_wer_summary(
            &[archive.clone(), queue.clone()],
            Some(started),
            "Captures.exe",
        )
        .unwrap();
        assert!(summary.contains("Application: Captures.exe"), "{summary}");
        assert!(summary.contains("Exception: c0000005"), "{summary}");
        assert!(summary.contains("Fault module: d2d1.dll"), "{summary}");
        // Nothing of ours since the session started: no summary.
        let later = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        assert!(newest_wer_summary(&[archive, queue], Some(later), "Captures.exe").is_none());
    }

    #[test]
    fn unclean_exit_is_not_exception_evidence_and_clean_exit_has_no_review() {
        let clean = DiagnosticPreview {
            previous_session_started_at: None,
            unclean_exit: false,
            rust_panic: None,
            os_report: None,
        };
        assert!(Review::from_preview(clean.clone()).is_none());
        let review = Review::from_preview(DiagnosticPreview {
            unclean_exit: true,
            ..clean.clone()
        })
        .unwrap();
        assert!(!review.has_exception_evidence);
        assert_eq!(review.title, "Previous session did not close normally");
        assert!(
            review
                .summary
                .contains("no panic or OS exception was confirmed")
        );
        let panic = Review::from_preview(DiagnosticPreview {
            unclean_exit: true,
            rust_panic: Some("Panic at ~/source.rs".into()),
            ..clean
        })
        .unwrap();
        assert!(panic.has_exception_evidence);
        assert!(panic.summary.contains("Panic at ~/source.rs"));
        assert!(panic.explanation.contains("Nothing has been sent"));
    }
}
