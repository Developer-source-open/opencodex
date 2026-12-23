use crate::models::{Item, Settings, Thread, Project};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

pub struct Store {
    pub data_dir: PathBuf,
    pub settings: Settings,
    pub projects: Vec<Project>,
    pub threads: HashMap<String, Thread>,
}

impl Store {
    pub fn load(data_dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(&data_dir);
        let _ = fs::create_dir_all(data_dir.join("threads"));

        let settings: Settings = read_json(&data_dir.join("settings.json")).unwrap_or_default();
        let projects: Vec<Project> = read_json(&data_dir.join("projects.json")).unwrap_or_default();

        let mut threads = HashMap::new();
        if let Ok(entries) = fs::read_dir(data_dir.join("threads")) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                if let Some(mut thread) = read_json::<Thread>(&path) {
                    sanitize_thread(&mut thread);
                    threads.insert(thread.id.clone(), thread);
                }
            }
        }

        Self {
            data_dir,
            settings,
            projects,
            threads,
        }
    }

    pub fn save_settings(&self) {
        let _ = write_json(&self.data_dir.join("settings.json"), &self.settings, true);
    }

    pub fn save_projects(&self) {
        let _ = write_json(&self.data_dir.join("projects.json"), &self.projects, false);
    }

    pub fn save_thread(&self, thread: &Thread) {
        let path = self.data_dir.join("threads").join(format!("{}.json", thread.id));
        let _ = write_json(&path, thread, false);
    }

    pub fn delete_thread_file(&self, id: &str) {
        let path = self.data_dir.join("threads").join(format!("{id}.json"));
        let _ = fs::remove_file(path);
    }
}

fn sanitize_thread(thread: &mut Thread) {
    for item in &mut thread.items {
        if let Item::Assistant { streaming, .. } = item {
            *streaming = false;
        }
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = fs::read(path).ok()?;
    match serde_json::from_slice(&bytes) {
        Ok(value) => Some(value),
        Err(error) => {
            eprintln!("warning: could not parse {}: {error}", path.display());
            None
        }
    }
}

fn write_json<T: serde::Serialize>(path: &Path, value: &T, private: bool) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, &bytes)?;
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = private;
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn home_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf())
}

pub fn default_data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("OPENCODEX_DATA_DIR") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    directories::ProjectDirs::from("dev", "OpenCodex", "OpenCodex")
        .map(|dirs| dirs.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(".opencodex"))
}
