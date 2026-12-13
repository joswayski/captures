//! Which capture the system clipboard still holds, shared by native hosts.
//!
//! Hosts record a clipboard revision (macOS change count, Windows sequence
//! number, or an application counter on Linux) plus a pixel fingerprint when
//! they copy a capture. A later revision means another app replaced the
//! clipboard. Linux has no system revision, so hosts periodically compare the
//! clipboard image with the recorded fingerprint instead.

use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClipboardFingerprint {
    pub width: u32,
    pub height: u32,
    pub checksum: u64,
}

impl ClipboardFingerprint {
    /// Fast non-cryptographic 64-bit fingerprint over full RGBA pixel data.
    /// Strictly in-process (never persisted or exposed to untrusted keys), so
    /// 4-lane word mixing avoids SipHash-1-3 overhead across 33 MB 4K frames.
    pub fn of_rgba(width: u32, height: u32, rgba: &[u8]) -> Self {
        const P1: u64 = 0x9e37_79b1_85eb_ca87;
        const P2: u64 = 0xc2b2_ae3d_27d4_eb4f;
        const P3: u64 = 0x1656_67b1_9e37_79f9;
        const P4: u64 = 0x85eb_ca77_c2b2_ae63;

        let mut s0 = u64::from(width)
            .wrapping_mul(P1)
            .wrapping_add(u64::from(height).wrapping_mul(P2));
        let mut s1 = (rgba.len() as u64).wrapping_mul(P3) ^ P4;
        let mut s2 = s0.rotate_left(17) ^ P2;
        let mut s3 = s1.rotate_left(29) ^ P1;

        let (blocks, tail) = rgba.as_chunks::<32>();
        for block in blocks {
            let w0 = u64::from_le_bytes(block[0..8].try_into().unwrap());
            let w1 = u64::from_le_bytes(block[8..16].try_into().unwrap());
            let w2 = u64::from_le_bytes(block[16..24].try_into().unwrap());
            let w3 = u64::from_le_bytes(block[24..32].try_into().unwrap());
            s0 = (s0 ^ w0.wrapping_mul(P2)).rotate_left(31).wrapping_mul(P1);
            s1 = (s1 ^ w1.wrapping_mul(P3)).rotate_left(31).wrapping_mul(P2);
            s2 = (s2 ^ w2.wrapping_mul(P4)).rotate_left(31).wrapping_mul(P3);
            s3 = (s3 ^ w3.wrapping_mul(P1)).rotate_left(31).wrapping_mul(P4);
        }

        let mut acc = s0
            .rotate_left(1)
            .wrapping_add(s1.rotate_left(7))
            .wrapping_add(s2.rotate_left(12))
            .wrapping_add(s3.rotate_left(18));

        let (words, rem) = tail.as_chunks::<8>();
        for word in words {
            let w = u64::from_le_bytes(*word);
            acc = (acc ^ w.wrapping_mul(P2)).rotate_left(27).wrapping_mul(P1);
        }
        for &byte in rem {
            acc = (acc ^ u64::from(byte)).wrapping_mul(P3).rotate_left(11);
        }
        acc ^= acc >> 33;
        acc = acc.wrapping_mul(P2);
        acc ^= acc >> 29;
        acc = acc.wrapping_mul(P3);
        acc ^= acc >> 32;

        Self {
            width,
            height,
            checksum: acc,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClipboardVerification {
    pub revision: i64,
    pub fingerprint: ClipboardFingerprint,
}

#[derive(Default)]
pub struct ClipboardOwnership {
    revision: Option<i64>,
    artifact_id: Option<String>,
    fingerprint: Option<ClipboardFingerprint>,
    last_verification: Option<Instant>,
}

impl ClipboardOwnership {
    pub fn record(
        &mut self,
        revision: i64,
        artifact_id: String,
        fingerprint: ClipboardFingerprint,
    ) {
        self.revision = Some(revision);
        self.artifact_id = Some(artifact_id);
        self.fingerprint = Some(fingerprint);
        self.last_verification = None;
    }

    /// The owning artifact while the clipboard is still at the recorded
    /// revision; any other revision forgets ownership.
    pub fn current_artifact(&mut self, revision: i64) -> Option<String> {
        if self.revision != Some(revision) {
            self.clear();
        }
        self.artifact_id.clone()
    }

    /// A throttled request to compare the clipboard with the recorded pixels.
    pub fn verification(
        &mut self,
        now: Instant,
        minimum_interval: Duration,
    ) -> Option<ClipboardVerification> {
        if self
            .last_verification
            .is_some_and(|last| now.saturating_duration_since(last) < minimum_interval)
        {
            return None;
        }
        let verification = ClipboardVerification {
            revision: self.revision?,
            fingerprint: self.fingerprint?,
        };
        self.last_verification = Some(now);
        Some(verification)
    }

    /// Forget a verified-stale copy unless a newer copy has been recorded.
    pub fn clear_if_revision(&mut self, revision: i64) -> bool {
        if self.revision != Some(revision) {
            return false;
        }
        self.clear();
        true
    }

    pub fn clear_if_artifact(&mut self, artifact_id: &str) -> bool {
        if self.artifact_id.as_deref() != Some(artifact_id) {
            return false;
        }
        self.clear();
        true
    }

    fn clear(&mut self) {
        self.revision = None;
        self.artifact_id = None;
        self.fingerprint = None;
        self.last_verification = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FINGERPRINT: ClipboardFingerprint = ClipboardFingerprint {
        width: 2,
        height: 3,
        checksum: 41,
    };

    #[test]
    fn fingerprints_include_dimensions_and_pixels() {
        let original = ClipboardFingerprint::of_rgba(1, 1, &[1, 2, 3, 255]);
        assert_eq!(
            original,
            ClipboardFingerprint::of_rgba(1, 1, &[1, 2, 3, 255])
        );
        assert_ne!(
            original,
            ClipboardFingerprint::of_rgba(2, 1, &[1, 2, 3, 255])
        );
        assert_ne!(
            original,
            ClipboardFingerprint::of_rgba(1, 1, &[1, 2, 4, 255])
        );
    }

    #[test]
    fn ownership_tracks_one_artifact_until_the_clipboard_changes() {
        let mut ownership = ClipboardOwnership::default();
        ownership.record(41, "first".to_owned(), FINGERPRINT);
        assert_eq!(ownership.current_artifact(41).as_deref(), Some("first"));

        ownership.record(42, "second".to_owned(), FINGERPRINT);
        assert_eq!(ownership.current_artifact(42).as_deref(), Some("second"));
        assert!(ownership.current_artifact(43).is_none());
        assert!(ownership.current_artifact(42).is_none());
    }

    #[test]
    fn ownership_clears_only_the_replaced_artifact() {
        let mut ownership = ClipboardOwnership::default();
        ownership.record(41, "first".to_owned(), FINGERPRINT);
        assert!(!ownership.clear_if_artifact("second"));
        assert_eq!(ownership.current_artifact(41).as_deref(), Some("first"));
        assert!(ownership.clear_if_artifact("first"));
        assert!(ownership.current_artifact(41).is_none());
    }

    #[test]
    fn verification_is_throttled_and_cannot_clear_a_newer_copy() {
        let mut ownership = ClipboardOwnership::default();
        let now = Instant::now();
        ownership.record(41, "first".to_owned(), FINGERPRINT);
        assert_eq!(
            ownership.verification(now, Duration::from_secs(1)),
            Some(ClipboardVerification {
                revision: 41,
                fingerprint: FINGERPRINT,
            })
        );
        assert!(
            ownership
                .verification(now + Duration::from_millis(500), Duration::from_secs(1))
                .is_none()
        );

        ownership.record(42, "second".to_owned(), FINGERPRINT);
        assert!(!ownership.clear_if_revision(41));
        assert_eq!(ownership.current_artifact(42).as_deref(), Some("second"));
        assert!(ownership.clear_if_revision(42));
        assert!(ownership.current_artifact(42).is_none());
    }
}
