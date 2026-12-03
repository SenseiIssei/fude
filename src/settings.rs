//! Small key=value settings file in %APPDATA%\Fude. Unknown or broken lines are ignored.

use std::collections::HashMap;
use std::path::PathBuf;

pub fn dir(env: &str) -> PathBuf {
    let base = std::env::var_os(env).map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("Fude")
}

pub fn settings_path() -> PathBuf {
    dir("APPDATA").join("settings.txt")
}

pub fn recovery_path() -> PathBuf {
    dir("LOCALAPPDATA").join("recovery.fude")
}

#[derive(Default)]
pub struct Settings {
    map: HashMap<String, String>,
}

impl Settings {
    pub fn load() -> Self {
        let mut map = HashMap::new();
        if let Ok(text) = std::fs::read_to_string(settings_path()) {
            for line in text.lines() {
                if let Some((k, v)) = line.split_once('=') {
                    map.insert(k.trim().to_string(), v.trim().to_string());
                }
            }
        }
        Self { map }
    }

    pub fn save(&self) {
        let p = settings_path();
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let mut keys: Vec<_> = self.map.keys().collect();
        keys.sort();
        let text: String = keys.into_iter().map(|k| format!("{k}={}\n", self.map[k])).collect();
        let _ = std::fs::write(p, text);
    }

    pub fn set(&mut self, k: &str, v: impl ToString) {
        self.map.insert(k.into(), v.to_string());
    }

    pub fn f32(&self, k: &str, d: f32) -> f32 {
        self.map.get(k).and_then(|v| v.parse().ok()).filter(|v: &f32| v.is_finite()).unwrap_or(d)
    }

    pub fn usize(&self, k: &str, d: usize) -> usize {
        self.map.get(k).and_then(|v| v.parse().ok()).unwrap_or(d)
    }

    pub fn floats(&self, k: &str) -> Vec<f32> {
        self.map
            .get(k)
            .map(|v| v.split(',').filter_map(|s| s.trim().parse().ok()).collect())
            .unwrap_or_default()
    }

    pub fn set_floats(&mut self, k: &str, v: &[f32]) {
        let s: Vec<String> = v.iter().map(|f| format!("{f:.4}")).collect();
        self.set(k, s.join(","));
    }
}
