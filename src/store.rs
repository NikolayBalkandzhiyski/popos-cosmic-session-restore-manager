use crate::model::Configuration;
use serde::{Serialize, de::DeserializeOwned};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const NAME: &str = "cosmic-ext-applet-session-manager";

pub struct Store {
    pub config_dir: PathBuf,
    pub state_dir: PathBuf,
    pub trash_dir: PathBuf,
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(fallback))
}

fn private_dir(dir: &Path) -> std::io::Result<()> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

/// Writes through a temporary file, readable only by the user.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        private_dir(dir)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&tmp, path)
}

pub fn new_id() -> String {
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{nanos:x}-{:x}-{n:x}", std::process::id())
}

impl Store {
    pub fn user() -> Self {
        Self {
            config_dir: xdg("XDG_CONFIG_HOME", ".config").join(NAME),
            state_dir: xdg("XDG_STATE_HOME", ".local/state").join(NAME),
            trash_dir: xdg("XDG_DATA_HOME", ".local/share").join("Trash"),
        }
    }

    fn path(&self, id: &str) -> PathBuf {
        self.config_dir.join("configurations").join(format!("{id}.json"))
    }

    /// Configurations sorted by name, and the files that could not be read.
    pub fn list(&self) -> (Vec<Configuration>, Vec<String>) {
        let (mut good, mut bad) = (Vec::new(), Vec::new());
        let Ok(dir) = fs::read_dir(self.config_dir.join("configurations")) else {
            return (good, bad);
        };
        for path in dir.flatten().map(|e| e.path()) {
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            match self.read::<Configuration>(&path) {
                // The file name is the identity, so a copied file stays separate.
                Some(mut c) if c.version == 1 => {
                    c.id = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                    good.push(c);
                }
                _ => bad.push(path.file_name().unwrap_or_default().to_string_lossy().into_owned()),
            }
        }
        good.sort_by_key(|c| c.name.to_lowercase());
        bad.sort();
        (good, bad)
    }

    pub fn save(&self, config: &Configuration) -> std::io::Result<()> {
        self.write(&self.path(&config.id), config)
    }

    /// Moves the configuration to the Trash.
    pub fn delete(&self, id: &str) -> std::io::Result<()> {
        let files = self.trash_dir.join("files");
        let info = self.trash_dir.join("info");
        private_dir(&files)?;
        private_dir(&info)?;
        let from = self.path(id);
        let name = format!("{NAME}-{}-{}.json", id, new_id());
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let escaped: String = from
            .to_string_lossy()
            .bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' => {
                    (b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect();
        let trashinfo = info.join(format!("{name}.trashinfo"));
        fs::write(
            &trashinfo,
            format!("[Trash Info]\nPath={escaped}\nDeletionDate={}\n", iso_utc(secs)),
        )?;
        // Copy and remove, because the Trash may be on another file system.
        let moved = fs::rename(&from, files.join(&name))
            .or_else(|_| fs::copy(&from, files.join(&name)).and_then(|_| fs::remove_file(&from)));
        if moved.is_err() {
            let _ = fs::remove_file(trashinfo);
        }
        moved
    }

    pub fn state_path(&self, file: &str) -> PathBuf {
        self.state_dir.join(file)
    }

    /// `None` if the file is missing or unreadable. Unreadable files are left alone.
    pub fn read<T: DeserializeOwned>(&self, path: &Path) -> Option<T> {
        serde_json::from_slice(&fs::read(path).ok()?).ok()
    }

    pub fn write<T: Serialize>(&self, path: &Path, value: &T) -> std::io::Result<()> {
        write_atomic(path, &serde_json::to_vec_pretty(value)?)
    }
}

fn iso_utc(secs: u64) -> String {
    let (days, rest) = (secs / 86400, secs % 86400);
    // Civil date from days since 1970-01-01.
    let z = days as i64 + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::model::{NameError, validate_name};

    pub fn temp_store() -> Store {
        let root = std::env::temp_dir().join(format!("session-manager-test-{}", new_id()));
        Store {
            config_dir: root.join("config"),
            state_dir: root.join("state"),
            trash_dir: root.join("trash"),
        }
    }

    fn config(id: &str, name: &str) -> Configuration {
        Configuration { version: 1, id: id.into(), name: name.into(), saved_at: 1, windows: vec![] }
    }

    #[test]
    fn names_are_trimmed_unique_and_bounded() {
        assert_eq!(validate_name("  Work ", []), Ok("Work".into()));
        assert_eq!(validate_name("   ", []), Err(NameError::Empty));
        assert_eq!(validate_name(&"x".repeat(61), []), Err(NameError::TooLong));
        assert!(validate_name(&"x".repeat(60), []).is_ok());
        assert_eq!(validate_name("WORK", ["work"]), Err(NameError::Taken));
    }

    #[test]
    fn broken_file_is_skipped_and_kept() {
        let store = temp_store();
        store.save(&config("a", "Work")).unwrap();
        let broken = store.config_dir.join("configurations/b.json");
        fs::write(&broken, "{oops").unwrap();
        let (good, bad) = store.list();
        assert_eq!((good.len(), bad), (1, vec!["b.json".to_string()]));
        assert!(broken.exists());
    }

    #[test]
    fn files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let store = temp_store();
        store.save(&config("a", "Work")).unwrap();
        let mode = fs::metadata(store.path("a")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn rename_keeps_file_name_and_delete_goes_to_trash() {
        let store = temp_store();
        store.save(&config("a", "Work")).unwrap();
        store.save(&config("a", "Home")).unwrap();
        assert_eq!(store.list().0, vec![config("a", "Home")]);
        store.delete("a").unwrap();
        assert!(store.list().0.is_empty());
        assert_eq!(fs::read_dir(store.trash_dir.join("files")).unwrap().count(), 1);
        assert_eq!(fs::read_dir(store.trash_dir.join("info")).unwrap().count(), 1);
    }

    #[test]
    fn trash_date_is_iso() {
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00");
        assert_eq!(iso_utc(1_798_000_000), "2026-12-23T04:26:40");
    }
}
