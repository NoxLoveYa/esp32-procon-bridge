//! `settings.json` in the app config folder (`%APPDATA%\dev.proconbridge.app\`): Rust owns it, the bridge starts
//! from it with no page open. Loaded leniently (a damaged file never keeps the app from starting), written
//! atomically (temp file, then rename), so a crash or a power loss leaves the old file or the new one, never half.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use bridge_core::Settings;

pub struct SettingsStore {
    path: PathBuf,
    /// Saves come from commands and from the bridge's event thread: one at a time, so the temp file is never shared.
    write: Mutex<()>,
}

impl SettingsStore {
    pub fn new(path: PathBuf) -> SettingsStore {
        SettingsStore {
            path,
            write: Mutex::new(()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The saved settings and one warning per fix. No file (first run) gives the defaults without a warning.
    /// A file that is not JSON is kept as `settings.json.bad` (once) before the defaults replace it.
    pub fn load(&self) -> (Settings, Vec<String>) {
        let text = match fs::read_to_string(&self.path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return (Settings::default(), Vec::new())
            }
            Err(e) => {
                return (
                    Settings::default(),
                    vec![format!(
                        "cannot read {}: {e}; using the defaults",
                        self.path.display()
                    )],
                )
            }
        };
        // Windows PowerShell and Notepad write a byte order mark.
        let text = text.trim_start_matches('\u{feff}');
        let (settings, mut warnings) = Settings::from_json_lenient(text);
        if serde_json::from_str::<serde_json::Value>(text).is_err() {
            let bad = self.path.with_extension("json.bad");
            match fs::copy(&self.path, &bad) {
                Ok(_) => warnings.push(format!("the damaged file was kept as {}", bad.display())),
                Err(e) => warnings.push(format!("could not keep the damaged file: {e}")),
            }
        }
        (settings, warnings)
    }

    pub fn save(&self, settings: &Settings) -> io::Result<()> {
        let _one_at_a_time = self.write.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        let mut file = fs::File::create(&tmp)?;
        file.write_all(settings.to_json().as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        drop(file);
        // `rename` replaces an existing file on Windows (MoveFileExW with MOVEFILE_REPLACE_EXISTING).
        fs::rename(&tmp, &self.path).inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A scratch folder that removes itself.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Scratch {
            static N: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "procon-bridge-settings-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }

        fn store(&self) -> SettingsStore {
            SettingsStore::new(self.0.join("sub").join("settings.json"))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_first_run_has_no_file_and_no_warning() {
        let tmp = Scratch::new();
        let (s, warnings) = tmp.store().load();
        assert_eq!(s.to_json(), Settings::default().to_json());
        assert!(warnings.is_empty());
    }

    #[test]
    fn saved_settings_come_back_the_same() {
        let tmp = Scratch::new();
        let store = tmp.store();
        let mut s = Settings::default();
        s.mapping.deadzone = 0.15;
        s.mapping.trigger_threshold = 77;
        s.set_esp("gap", 8).unwrap();
        s.app.close_to_tray = false;
        store.save(&s).unwrap();
        let (back, warnings) = store.load();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(back.to_json(), s.to_json());
    }

    #[test]
    fn a_save_replaces_the_file_and_leaves_no_temp_file() {
        let tmp = Scratch::new();
        let store = tmp.store();
        let mut s = Settings::default();
        store.save(&s).unwrap();
        s.mapping.trigger_threshold = 5;
        store.save(&s).unwrap();
        let names: Vec<_> = fs::read_dir(store.path().parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["settings.json"]);
        assert_eq!(store.load().0.mapping.trigger_threshold, 5);
    }

    #[test]
    fn a_damaged_file_gives_the_defaults_and_is_kept() {
        let tmp = Scratch::new();
        let store = tmp.store();
        fs::create_dir_all(store.path().parent().unwrap()).unwrap();
        fs::write(store.path(), "{ not json").unwrap();
        let (s, warnings) = store.load();
        assert_eq!(s.to_json(), Settings::default().to_json());
        assert!(
            warnings.iter().any(|w| w.contains("not valid JSON")),
            "{warnings:?}"
        );
        assert!(
            warnings.iter().any(|w| w.contains("kept as")),
            "{warnings:?}"
        );
        assert_eq!(
            fs::read_to_string(store.path().with_extension("json.bad")).unwrap(),
            "{ not json"
        );
    }

    #[test]
    fn bad_values_are_fixed_one_by_one_and_a_byte_order_mark_is_ignored() {
        let tmp = Scratch::new();
        let store = tmp.store();
        fs::create_dir_all(store.path().parent().unwrap()).unwrap();
        fs::write(
            store.path(),
            "\u{feff}{\"mapping\":{\"deadzone\":5.0,\"trigger_threshold\":40},\"esp\":{\"gap\":999,\"nonsense\":1},\"extra\":true}",
        )
        .unwrap();
        let (s, warnings) = store.load();
        assert_eq!(
            s.mapping.deadzone, 0.0,
            "a deadzone outside 0..0.9 goes back to 0"
        );
        assert_eq!(s.mapping.trigger_threshold, 40, "the good value stays");
        assert!(
            s.esp.is_empty(),
            "out-of-range and unknown ESP32 keys are dropped"
        );
        assert!(warnings.len() >= 2, "one warning per fix: {warnings:?}");
        assert!(
            !store.path().with_extension("json.bad").exists(),
            "valid JSON is not backed up"
        );
    }
}
