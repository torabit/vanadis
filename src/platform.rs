//! The platform vocabulary, and the machine vanadis is running on.
//!
//! `docs/config.md` decides the vocabulary: four disjoint names, with `wsl` not nested under
//! `linux` since nesting would need a resolution order the four names exist to avoid. WSL is
//! detected by reading `/proc/sys/kernel/osrelease` for `microsoft`, not `$WSL_DISTRO_NAME`,
//! which is absent inside a systemd unit or a cron job.

use std::fmt;

/// One of the four machines a target's `platforms` key can name.
///
/// The names are matched case-sensitively and the vocabulary is closed: see the module docs
/// for why `wsl` sits beside `linux` rather than under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Platform {
    /// macOS.
    MacOs,
    /// Linux, outside WSL.
    Linux,
    /// Linux under Windows Subsystem for Linux, either version.
    Wsl,
    /// Windows.
    Windows,
}

impl Platform {
    /// Parses `text` as a platform name, returning `None` when it is outside the vocabulary.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "macos" => Some(Self::MacOs),
            "linux" => Some(Self::Linux),
            "wsl" => Some(Self::Wsl),
            "windows" => Some(Self::Windows),
            _ => None,
        }
    }

    /// The platform's name, as `platforms` spells it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MacOs => "macos",
            Self::Linux => "linux",
            Self::Wsl => "wsl",
            Self::Windows => "windows",
        }
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The machine vanadis is running on.
///
/// Holds the platform the machine resolved to, when `os` is in the vocabulary, alongside the
/// raw operating system name so a machine outside the vocabulary can still be named in an
/// error message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    platform: Option<Platform>,
    os: String,
}

impl Host {
    /// Detects the machine vanadis is actually running on.
    #[must_use]
    pub fn detect() -> Self {
        Self::reading(
            std::env::consts::OS,
            std::fs::read_to_string("/proc/sys/kernel/osrelease")
                .ok()
                .as_deref(),
        )
    }

    /// Resolves a machine from an `std::env::consts::OS` value and, when relevant, the kernel
    /// release that distinguishes WSL from plain Linux.
    ///
    /// This is the whole detection rule, kept separate from [`Host::detect`] so a test can
    /// supply both inputs directly instead of mocking the environment and the filesystem.
    #[must_use]
    pub fn reading(os: &str, osrelease: Option<&str>) -> Self {
        let platform = Platform::parse(os).map(|platform| {
            let is_wsl = platform == Platform::Linux
                && osrelease
                    .is_some_and(|release| release.to_ascii_lowercase().contains("microsoft"));
            if is_wsl { Platform::Wsl } else { platform }
        });
        Self {
            platform,
            os: os.to_owned(),
        }
    }

    /// The platform this machine resolved to, or `None` when `os` is outside the vocabulary.
    #[must_use]
    pub fn platform(&self) -> Option<Platform> {
        self.platform
    }

    /// The raw operating system name this machine was read from.
    #[must_use]
    pub fn os(&self) -> &str {
        &self.os
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_four_names() {
        for name in ["macos", "linux", "wsl", "windows"] {
            assert_eq!(Platform::parse(name).unwrap().as_str(), name);
        }
    }

    #[test]
    fn rejects_a_name_outside_the_vocabulary() {
        assert!(Platform::parse("MacOS").is_none());
        assert!(Platform::parse("freebsd").is_none());
        assert!(Platform::parse("").is_none());
    }

    #[test]
    fn a_microsoft_kernel_release_is_wsl() {
        // WSL 2, then WSL 1: `docs/config.md` names both.
        for release in ["6.6.87.2-microsoft-standard-WSL2", "4.4.0-19041-Microsoft"] {
            let host = Host::reading("linux", Some(release));
            assert_eq!(host.platform(), Some(Platform::Wsl));
        }
    }

    #[test]
    fn anything_else_is_the_os_itself() {
        // A plain release, an unreadable one, and the two platforms that never read it at all.
        assert_eq!(
            Host::reading("linux", Some("6.12.0-generic")).platform(),
            Some(Platform::Linux)
        );
        assert_eq!(
            Host::reading("linux", None).platform(),
            Some(Platform::Linux)
        );
        assert_eq!(
            Host::reading("macos", None).platform(),
            Some(Platform::MacOs)
        );
        assert_eq!(
            Host::reading("windows", None).platform(),
            Some(Platform::Windows)
        );
    }

    #[test]
    fn an_os_outside_the_vocabulary_has_no_platform_and_keeps_its_name() {
        let host = Host::reading("freebsd", None);
        assert_eq!(host.platform(), None);
        assert_eq!(host.os(), "freebsd");
    }
}
