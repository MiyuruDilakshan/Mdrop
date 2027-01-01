//! User settings: defaults, validation, and safe storage.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Longest name that fits in one DNS label, which is how AirDrop announces it.
const MAX_NAME_BYTES: usize = 63;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub device_name: String,
    pub save_dir: PathBuf,
    pub ask_before_receive: bool,
    pub start_with_windows: bool,
    pub notifications: bool,
    /// Set with the switch on the Home page, not on the Settings page.
    pub airdrop_on: bool,
    pub theme: Theme,
}

/// The messages are shown to the user as they are.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SettingsError {
    #[error("Enter a name for this PC.")]
    EmptyName,
    #[error("This name is too long. Use a shorter one.")]
    NameTooLong,
    #[error("{} isn't available. Connect the drive or choose another folder.", .0.display())]
    SaveDirUnavailable(PathBuf),
}

impl Settings {
    pub fn defaults(pc_name: &str, downloads: &Path) -> Self {
        Self {
            device_name: pc_name.to_owned(),
            save_dir: downloads.join("Mdrop"),
            ask_before_receive: true,
            start_with_windows: true,
            notifications: true,
            airdrop_on: false,
            theme: Theme::System,
        }
    }

    /// Reads settings, filling gaps from `defaults`. A file that can't be
    /// understood is kept beside the original as `<name>.bad`.
    pub fn load(path: &Path, defaults: Self) -> Self {
        let Ok(bytes) = fs::read(path) else {
            return defaults;
        };
        parse_over(&bytes, &defaults).unwrap_or_else(|| {
            let _ = fs::rename(path, with_suffix(path, ".bad"));
            defaults
        })
    }

    /// Replaces the file in one step, so a crash can't leave half a file.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let temporary = with_suffix(path, ".tmp");
        fs::write(&temporary, serde_json::to_vec_pretty(self)?)?;
        fs::rename(&temporary, path)
    }

    pub fn validate(&self) -> Result<(), SettingsError> {
        self.check_name()?;
        self.check_save_dir()
    }

    /// Checks only what differs from `current`, so an unplugged drive doesn't
    /// stop the user from changing something else.
    pub fn validate_change(&self, current: &Self) -> Result<(), SettingsError> {
        if self.device_name != current.device_name {
            self.check_name()?;
        }
        if self.save_dir != current.save_dir {
            self.check_save_dir()?;
        }
        Ok(())
    }

    fn check_name(&self) -> Result<(), SettingsError> {
        if self.device_name.trim().is_empty() {
            return Err(SettingsError::EmptyName);
        }
        if self.device_name.len() > MAX_NAME_BYTES {
            return Err(SettingsError::NameTooLong);
        }
        Ok(())
    }

    pub fn check_save_dir(&self) -> Result<(), SettingsError> {
        // The folder itself may not exist yet, but something above it must.
        let nearest = self.save_dir.ancestors().find(|dir| dir.exists());
        if !self.save_dir.is_absolute() || !nearest.is_some_and(Path::is_dir) {
            return Err(SettingsError::SaveDirUnavailable(self.save_dir.clone()));
        }
        Ok(())
    }
}

fn parse_over(bytes: &[u8], defaults: &Settings) -> Option<Settings> {
    let Value::Object(stored) = serde_json::from_slice(bytes).ok()? else {
        return None;
    };
    let mut merged = serde_json::to_value(defaults).ok()?;
    merged.as_object_mut()?.extend(stored);
    serde_json::from_value(merged).ok()
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn defaults() -> Settings {
        Settings::defaults("MY-PC", Path::new(r"C:\Users\me\Downloads"))
    }

    #[test]
    fn defaults_match_spec() {
        let s = defaults();
        assert_eq!(s.device_name, "MY-PC");
        assert!(s.save_dir.ends_with(r"Downloads\Mdrop"));
        assert!(s.ask_before_receive && s.start_with_windows && s.notifications);
        assert_eq!(s.theme, Theme::System);
    }

    #[test]
    fn round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("new").join("settings.json");
        let mut s = defaults();
        s.device_name = "මගේ PC".into();
        s.theme = Theme::Light;
        s.ask_before_receive = false;
        s.save(&file).unwrap();
        assert_eq!(Settings::load(&file, defaults()), s);
        s.theme = Theme::Dark;
        s.save(&file).unwrap();
        assert_eq!(Settings::load(&file, defaults()), s);
    }

    #[test]
    fn missing_fields_use_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        fs::write(&file, r#"{"theme":"dark"}"#).unwrap();
        let expected = Settings { theme: Theme::Dark, ..defaults() };
        assert_eq!(Settings::load(&file, defaults()), expected);
    }

    #[test]
    fn damaged_file_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        fs::write(&file, "{oops").unwrap();
        assert_eq!(Settings::load(&file, defaults()), defaults());
        let kept = fs::read_to_string(dir.path().join("settings.json.bad")).unwrap();
        assert_eq!(kept, "{oops");
    }

    #[test]
    fn rejects_bad_names() {
        let named = |n: String| Settings { device_name: n, ..defaults() }.validate();
        assert_eq!(named("  ".into()), Err(SettingsError::EmptyName));
        assert_eq!(named("a".repeat(64)), Err(SettingsError::NameTooLong));
    }

    #[test]
    fn reports_missing_drive() {
        let free = ('D'..='Z')
            .map(|c| PathBuf::from(format!(r"{c}:\")))
            .find(|p| !p.exists())
            .expect("an unused drive letter");
        let s = Settings { save_dir: free.join("Mdrop"), ..defaults() };
        assert_eq!(s.validate(), Err(SettingsError::SaveDirUnavailable(free.join("Mdrop"))));
        assert_eq!(s.save_dir, free.join("Mdrop"));
    }

    fn missing_drive() -> PathBuf {
        ('D'..='Z').map(|c| PathBuf::from(format!(r"{c}:\"))).find(|p| !p.exists()).unwrap()
    }

    #[test]
    fn unplugged_drive_allows_other_changes() {
        let current = Settings { save_dir: missing_drive().join("Mdrop"), ..defaults() };
        let next = Settings { theme: Theme::Dark, device_name: "Desk".into(), ..current.clone() };
        assert_eq!(next.validate_change(&current), Ok(()));
    }

    #[test]
    fn changed_fields_are_checked() {
        let current = defaults();
        let folder = Settings { save_dir: missing_drive().join("New"), ..defaults() };
        assert!(matches!(folder.validate_change(&current), Err(SettingsError::SaveDirUnavailable(_))));
        let name = Settings { device_name: " ".into(), ..defaults() };
        assert_eq!(name.validate_change(&current), Err(SettingsError::EmptyName));
    }

    #[test]
    fn airdrop_is_off_until_turned_on_and_then_remembered() {
        assert!(!defaults().airdrop_on);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        Settings { airdrop_on: true, ..defaults() }.save(&file).unwrap();
        assert!(Settings::load(&file, defaults()).airdrop_on);
    }
}
