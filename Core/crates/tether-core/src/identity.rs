//! Which build of Tether an app or helper belongs to, and the names and folders that follow from
//! its bundle identifier. The release is `dev.tether.Tether`; a Debug build is
//! `dev.tether.Tether.debug` and shares nothing with it: its own socket, folders, Keychain
//! services, quit request and log subsystem. The Swift side is `TetherIdentity` in TetherCore;
//! both derive every value the same way.

use std::path::{Path, PathBuf};

/// The release app's bundle identifier.
pub const RELEASE_BUNDLE_IDENTIFIER: &str = "dev.tether.Tether";
/// The product name, which the release's own folders carry.
pub const PRODUCT_NAME: &str = "Tether";
/// Names the build a helper outside any app bundle starts and reaches by default
/// (`TETHER_BUNDLE_ID=dev.tether.Tether.debug`). Unset: the release.
pub const BUNDLE_IDENTIFIER_KEY: &str = "TETHER_BUNDLE_ID";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AppIdentity {
    bundle_identifier: String,
}

impl AppIdentity {
    pub fn release() -> Self {
        Self {
            bundle_identifier: RELEASE_BUNDLE_IDENTIFIER.to_owned(),
        }
    }

    /// One of Tether's own identifiers (`dev.tether.Tether` or `dev.tether.Tether.<variant>`);
    /// anything else is the release.
    pub fn resolving(bundle_identifier: Option<&str>) -> Self {
        match bundle_identifier {
            Some(id) if is_tether(id) => Self {
                bundle_identifier: id.to_owned(),
            },
            _ => Self::release(),
        }
    }

    /// The build a helper at `executable` works with: `$TETHER_BUNDLE_ID` when set, else the app
    /// bundle the helper is inside (its `Info.plist`), else the release.
    pub fn for_helper(executable: &Path, environment: impl Fn(&str) -> Option<String>) -> Self {
        if let Some(id) = environment(BUNDLE_IDENTIFIER_KEY).filter(|v| !v.is_empty()) {
            return Self::resolving(Some(&id));
        }
        Self::resolving(enclosing_bundle_identifier(executable).as_deref())
    }

    pub fn bundle_identifier(&self) -> &str {
        &self.bundle_identifier
    }

    /// `debug` for `dev.tether.Tether.debug`; `None` for the release.
    pub fn variant(&self) -> Option<&str> {
        self.bundle_identifier
            .strip_prefix(RELEASE_BUNDLE_IDENTIFIER)
            .and_then(|rest| rest.strip_prefix('.'))
    }

    /// The command installed on PATH and the MCP server registered with agents.
    pub fn command_name(&self) -> &'static str {
        if self.variant() == Some("nightly") {
            "tether-nightly"
        } else {
            "tether"
        }
    }

    /// The product name followed by the variant, if any.
    pub fn display_name(&self) -> String {
        match self.variant() {
            None => PRODUCT_NAME.to_owned(),
            Some(variant) => {
                let mut chars = variant.chars();
                let first = chars.next().map(|c| c.to_uppercase().collect::<String>());
                format!(
                    "{PRODUCT_NAME} {}{}",
                    first.unwrap_or_default(),
                    chars.as_str()
                )
            }
        }
    }

    /// `~/Library/Application Support/Tether` for the release: the socket and the record of
    /// temporary simulators.
    pub fn support_folder(&self, home: &Path) -> PathBuf {
        home.join("Library/Application Support")
            .join(self.display_name())
    }

    /// `~/Library/Application Support/Tether/mcp.sock` for the release.
    pub fn socket_path(&self, home: &Path) -> PathBuf {
        self.support_folder(home).join("mcp.sock")
    }

    /// `~/Library/Application Support/dev.tether.Tether` for the release: the build history.
    pub fn bundle_support_folder(&self, home: &Path) -> PathBuf {
        home.join("Library/Application Support")
            .join(&self.bundle_identifier)
    }

    /// `~/Library/Application Support/dev.tether.Tether/Reviews` for the release.
    pub fn reviews_folder(&self, home: &Path) -> PathBuf {
        self.bundle_support_folder(home).join("Reviews")
    }

    /// `~/Library/Caches/dev.tether.Tether` for the release: builds and files kept for agents.
    pub fn caches_folder(&self, home: &Path) -> PathBuf {
        home.join("Library/Caches").join(&self.bundle_identifier)
    }

    /// `Library/Logs/Tether/Headless.log` for the release, inside the home folder.
    pub fn headless_log_path(&self) -> String {
        format!("Library/Logs/{}/Headless.log", self.display_name())
    }

    /// The distributed notification the app quits on (`dev.tether.Tether.quitRequest`).
    pub fn quit_request(&self) -> String {
        format!("{}.quitRequest", self.bundle_identifier)
    }
}

fn is_tether(id: &str) -> bool {
    id == RELEASE_BUNDLE_IDENTIFIER
        || id
            .strip_prefix(RELEASE_BUNDLE_IDENTIFIER)
            .is_some_and(|rest| rest.len() > 1 && rest.starts_with('.'))
}

/// `CFBundleIdentifier` of the `.app` that contains `executable`, following links (the `tether`
/// on the PATH links to the one inside the app).
pub fn enclosing_bundle_identifier(executable: &Path) -> Option<String> {
    enclosing_bundle_value(executable, "CFBundleIdentifier")
}

/// Report the version of the enclosing app even when multiple channels share a helper binary.
pub fn nightly_bundle_version(executable: &Path) -> Option<String> {
    let version = enclosing_bundle_value(executable, "CFBundleShortVersionString")?;
    let build = enclosing_bundle_value(executable, "CFBundleVersion")?;
    Some(format!("{version}-nightly.{build}"))
}

fn enclosing_bundle_value(executable: &Path, key: &str) -> Option<String> {
    let resolved = std::fs::canonicalize(executable).unwrap_or_else(|_| executable.to_path_buf());
    let bundle = resolved
        .ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))?;
    let info = plist::Value::from_file(bundle.join("Contents/Info.plist")).ok()?;
    info.as_dictionary()?
        .get(key)?
        .as_string()
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |key| {
            pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    #[test]
    fn release_values_are_fixed() {
        let release = AppIdentity::release();
        let home = Path::new("/Users/a");
        assert_eq!(release.bundle_identifier(), "dev.tether.Tether");
        assert_eq!(release.display_name(), "Tether");
        assert_eq!(
            release.socket_path(home),
            PathBuf::from("/Users/a/Library/Application Support/Tether/mcp.sock")
        );
        assert_eq!(
            release.bundle_support_folder(home),
            PathBuf::from("/Users/a/Library/Application Support/dev.tether.Tether")
        );
        assert_eq!(
            release.caches_folder(home),
            PathBuf::from("/Users/a/Library/Caches/dev.tether.Tether")
        );
        assert_eq!(
            release.headless_log_path(),
            "Library/Logs/Tether/Headless.log"
        );
        assert_eq!(release.quit_request(), "dev.tether.Tether.quitRequest");
    }

    #[test]
    fn debug_values_differ() {
        let debug = AppIdentity::resolving(Some("dev.tether.Tether.debug"));
        let home = Path::new("/Users/a");
        assert_eq!(debug.variant(), Some("debug"));
        assert_eq!(debug.display_name(), "Tether Debug");
        assert_eq!(
            debug.socket_path(home),
            PathBuf::from("/Users/a/Library/Application Support/Tether Debug/mcp.sock")
        );
        assert_eq!(
            debug.caches_folder(home),
            PathBuf::from("/Users/a/Library/Caches/dev.tether.Tether.debug")
        );
        assert_eq!(
            debug.headless_log_path(),
            "Library/Logs/Tether Debug/Headless.log"
        );
        assert_eq!(debug.quit_request(), "dev.tether.Tether.debug.quitRequest");
    }

    #[test]
    fn other_identifiers_are_the_release() {
        for other in [
            None,
            Some("com.example.App"),
            Some("dev.tether.TetherTests"),
            Some("dev.tether.Tether."),
        ] {
            assert_eq!(AppIdentity::resolving(other), AppIdentity::release());
        }
    }

    #[test]
    fn a_helper_follows_the_environment_then_its_bundle() {
        let outside = Path::new("/usr/local/bin/tether");
        assert_eq!(
            AppIdentity::for_helper(outside, env(&[])),
            AppIdentity::release()
        );
        assert_eq!(
            AppIdentity::for_helper(outside, env(&[(BUNDLE_IDENTIFIER_KEY, "")])),
            AppIdentity::release()
        );
        assert_eq!(
            AppIdentity::for_helper(
                outside,
                env(&[(BUNDLE_IDENTIFIER_KEY, "dev.tether.Tether.debug")])
            )
            .bundle_identifier(),
            "dev.tether.Tether.debug"
        );

        let folder = std::env::temp_dir().join(format!("tether-identity-{}", std::process::id()));
        let helpers = folder.join("Tether.app/Contents/Helpers");
        std::fs::create_dir_all(&helpers).unwrap();
        let mut info = plist::Dictionary::new();
        info.insert(
            "CFBundleIdentifier".into(),
            plist::Value::String("dev.tether.Tether.debug".into()),
        );
        plist::Value::Dictionary(info)
            .to_file_binary(folder.join("Tether.app/Contents/Info.plist"))
            .unwrap();
        let tool = helpers.join("tether");
        std::fs::write(&tool, "").unwrap();
        let identity = AppIdentity::for_helper(&tool, env(&[]));
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(identity.bundle_identifier(), "dev.tether.Tether.debug");
    }
}
