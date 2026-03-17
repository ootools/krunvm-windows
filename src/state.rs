use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::model::{AppConfig, VmRecord};

pub struct StateStore {
    root: PathBuf,
}

impl StateStore {
    pub fn new(root: Option<PathBuf>) -> Result<Self> {
        let root = root.unwrap_or_else(default_state_root);
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn save(&self, record: &VmRecord) -> Result<()> {
        self.ensure_layout()?;
        let path = self.record_path(&record.spec.name);
        let temp_path = path.with_extension("json.tmp");
        let contents = serde_json::to_vec_pretty(record)?;
        fs::write(&temp_path, contents)
            .with_context(|| format!("failed to write {}", temp_path.display()))?;
        fs::rename(&temp_path, &path)
            .with_context(|| format!("failed to replace {}", path.display()))?;
        Ok(())
    }

    pub fn load(&self, name: &str) -> Result<VmRecord> {
        let path = self.record_path(name);
        let contents =
            fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?;
        serde_json::from_slice(&contents)
            .with_context(|| format!("failed to parse {}", path.display()))
    }

    pub fn delete(&self, name: &str) -> Result<()> {
        let path = self.record_path(name);
        if path.exists() {
            fs::remove_file(&path)
                .with_context(|| format!("failed to remove {}", path.display()))?;
        }

        let bundle_dir = self.bundle_dir(name);
        if bundle_dir.exists() {
            fs::remove_dir_all(&bundle_dir)
                .with_context(|| format!("failed to remove {}", bundle_dir.display()))?;
        }

        Ok(())
    }

    pub fn rename(&self, old_name: &str, new_name: &str, record: &VmRecord) -> Result<()> {
        self.ensure_layout()?;
        let old_path = self.record_path(old_name);
        let new_path = self.record_path(new_name);

        if old_name != new_name && new_path.exists() {
            anyhow::bail!("vm '{new_name}' already exists");
        }

        let contents = serde_json::to_vec_pretty(record)?;
        let temp_path = new_path.with_extension("json.tmp");
        fs::write(&temp_path, contents)
            .with_context(|| format!("failed to write {}", temp_path.display()))?;
        fs::rename(&temp_path, &new_path)
            .with_context(|| format!("failed to replace {}", new_path.display()))?;

        if old_name != new_name && old_path.exists() {
            fs::remove_file(&old_path)
                .with_context(|| format!("failed to remove {}", old_path.display()))?;
        }

        let old_bundle_dir = self.bundle_dir(old_name);
        let new_bundle_dir = self.bundle_dir(new_name);
        if old_name != new_name && old_bundle_dir.exists() {
            if new_bundle_dir.exists() {
                fs::remove_dir_all(&new_bundle_dir)
                    .with_context(|| format!("failed to remove {}", new_bundle_dir.display()))?;
            }
            fs::rename(&old_bundle_dir, &new_bundle_dir).with_context(|| {
                format!(
                    "failed to rename bundle {} to {}",
                    old_bundle_dir.display(),
                    new_bundle_dir.display()
                )
            })?;
        }

        Ok(())
    }

    pub fn load_config(&self) -> Result<AppConfig> {
        let path = self.config_path();
        if !path.exists() {
            return Ok(AppConfig::default());
        }

        let contents =
            fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?;
        serde_json::from_slice(&contents)
            .with_context(|| format!("failed to parse {}", path.display()))
    }

    pub fn save_config(&self, config: &AppConfig) -> Result<()> {
        self.ensure_layout()?;
        let path = self.config_path();
        let temp_path = path.with_extension("json.tmp");
        let contents = serde_json::to_vec_pretty(config)?;
        fs::write(&temp_path, contents)
            .with_context(|| format!("failed to write {}", temp_path.display()))?;
        fs::rename(&temp_path, &path)
            .with_context(|| format!("failed to replace {}", path.display()))?;
        Ok(())
    }

    pub fn list(&self) -> Result<Vec<VmRecord>> {
        let mut records = Vec::new();
        let vm_dir = self.root.join("vms");
        if !vm_dir.exists() {
            return Ok(records);
        }

        for entry in fs::read_dir(vm_dir)? {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                let contents = fs::read(entry.path())?;
                let record: VmRecord = serde_json::from_slice(&contents).with_context(|| {
                    format!("failed to parse VM record {}", entry.path().display())
                })?;
                records.push(record);
            }
        }
        records.sort_by(|left, right| left.spec.name.cmp(&right.spec.name));
        Ok(records)
    }

    pub fn exists(&self, name: &str) -> bool {
        self.record_path(name).exists()
    }

    pub fn bundle_dir(&self, name: &str) -> PathBuf {
        self.root.join("bundles").join(name)
    }

    fn record_path(&self, name: &str) -> PathBuf {
        self.root.join("vms").join(format!("{name}.json"))
    }

    fn config_path(&self) -> PathBuf {
        self.root.join("config.json")
    }

    fn ensure_layout(&self) -> Result<()> {
        fs::create_dir_all(self.root.join("vms"))
            .with_context(|| format!("failed to create {}", self.root.join("vms").display()))?;
        fs::create_dir_all(self.root.join("bundles"))
            .with_context(|| format!("failed to create {}", self.root.join("bundles").display()))?;
        Ok(())
    }
}

fn default_state_root() -> PathBuf {
    if let Ok(path) = env::var("KRUNVM_HOME") {
        return PathBuf::from(path);
    }

    if let Ok(local_app_data) = env::var("LOCALAPPDATA") {
        return PathBuf::from(local_app_data).join("krunvm-windows");
    }

    env::current_dir()
        .map(|path| path.join(".krunvm-windows"))
        .unwrap_or_else(|_| PathBuf::from(".krunvm-windows"))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::StateStore;
    use crate::model::{AppConfig, PullPolicy, VmRecord, VmSpec};

    #[test]
    fn config_round_trip_works() {
        let root = unique_test_dir("config");
        let store = StateStore::new(Some(root.clone())).unwrap();
        let config = AppConfig {
            default_cpus: 6,
            default_memory_mib: 8192,
        };

        store.save_config(&config).unwrap();
        let loaded = store.load_config().unwrap();
        assert_eq!(loaded.default_cpus, 6);
        assert_eq!(loaded.default_memory_mib, 8192);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rename_moves_vm_record() {
        let root = unique_test_dir("rename");
        let store = StateStore::new(Some(root.clone())).unwrap();
        let mut record = VmRecord::new(VmSpec {
            name: String::from("old"),
            image: String::from("example"),
            cpus: 2,
            memory_mib: 2048,
            env: Vec::new(),
            volumes: Vec::new(),
            ports: Vec::new(),
            workdir: None,
            entrypoint: Some(String::from("cmd.exe")),
            command: vec![String::from("/c"), String::from("ver")],
            pull_policy: PullPolicy::Never,
        });
        store.save(&record).unwrap();
        record.spec.name = String::from("new");

        store.rename("old", "new", &record).unwrap();
        assert!(store.exists("new"));
        assert!(!store.exists("old"));

        let _ = fs::remove_dir_all(root);
    }

    fn unique_test_dir(suffix: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "krunvm-windows-{suffix}-{}",
            crate::model::now_timestamp()
        ))
    }
}
