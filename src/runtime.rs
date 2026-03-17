use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Result;
use serde::Serialize;

#[derive(Debug, Clone)]
pub struct ResolvedRuntime {
    pub ctr_path: PathBuf,
    pub containerd_path: Option<PathBuf>,
    pub runhcs_path: Option<PathBuf>,
    pub shim_path: Option<PathBuf>,
    pub bundled_bin_dir: Option<PathBuf>,
    pub source: RuntimeSource,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeSource {
    Bundled,
    Explicit,
    Path,
}

impl std::fmt::Display for RuntimeSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bundled => f.write_str("bundled"),
            Self::Explicit => f.write_str("explicit"),
            Self::Path => f.write_str("path"),
        }
    }
}

impl ResolvedRuntime {
    pub fn resolve(ctr_hint: &str, runtime_root: Option<PathBuf>) -> Result<Self> {
        let bundled_bin_dir = find_bundled_bin_dir(runtime_root);
        let ctr_hint_path = PathBuf::from(ctr_hint);
        let explicit = is_explicit_path(&ctr_hint_path);

        let (ctr_path, source) = if explicit {
            (ctr_hint_path, RuntimeSource::Explicit)
        } else if let Some(bin_dir) = &bundled_bin_dir {
            (bin_dir.join(exe_name("ctr")), RuntimeSource::Bundled)
        } else {
            (PathBuf::from(ctr_hint), RuntimeSource::Path)
        };

        let containerd_path = match source {
            RuntimeSource::Bundled => bundled_bin_dir
                .as_ref()
                .map(|bin_dir| bin_dir.join(exe_name("containerd"))),
            _ => resolve_from_path("containerd"),
        };
        let runhcs_path = match source {
            RuntimeSource::Bundled => bundled_bin_dir
                .as_ref()
                .map(|bin_dir| bin_dir.join(exe_name("runhcs"))),
            _ => resolve_from_path("runhcs"),
        };
        let shim_path = match source {
            RuntimeSource::Bundled => bundled_bin_dir
                .as_ref()
                .map(|bin_dir| bin_dir.join(exe_name("containerd-shim-runhcs-v1"))),
            _ => resolve_from_path("containerd-shim-runhcs-v1"),
        };

        Ok(Self {
            ctr_path,
            containerd_path,
            runhcs_path,
            shim_path,
            bundled_bin_dir,
            source,
        })
    }
}

fn find_bundled_bin_dir(runtime_root: Option<PathBuf>) -> Option<PathBuf> {
    let mut candidates = Vec::new();

    if let Some(root) = runtime_root {
        candidates.push(root.clone());
        candidates.push(root.join("bin"));
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            candidates.push(parent.to_path_buf());
            candidates.push(parent.join("bin"));
            candidates.push(parent.join("runtime"));
            candidates.push(parent.join("runtime").join("bin"));
        }
    }

    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("bin"));
        candidates.push(cwd.join("runtime"));
        candidates.push(cwd.join("runtime").join("bin"));
    }

    candidates
        .into_iter()
        .find(|candidate| looks_like_runtime_bin_dir(candidate))
}

fn looks_like_runtime_bin_dir(path: &Path) -> bool {
    path.join(exe_name("ctr")).exists() && path.join(exe_name("containerd")).exists()
}

fn is_explicit_path(path: &Path) -> bool {
    path.components().count() > 1 || path.is_absolute()
}

fn resolve_from_path(command: &str) -> Option<PathBuf> {
    let output = Command::new("where").arg(exe_name(command)).output().ok()?;
    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout.lines().next().map(PathBuf::from)
}

fn exe_name(base: &str) -> String {
    format!("{base}.exe")
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::{ResolvedRuntime, RuntimeSource};

    #[test]
    fn resolves_bundled_runtime_from_runtime_bin_dir() {
        let root = unique_test_dir();
        let bin = root.join("runtime").join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("ctr.exe"), []).unwrap();
        fs::write(bin.join("containerd.exe"), []).unwrap();
        fs::write(bin.join("runhcs.exe"), []).unwrap();
        fs::write(bin.join("containerd-shim-runhcs-v1.exe"), []).unwrap();

        let resolved = ResolvedRuntime::resolve("ctr", Some(root.join("runtime"))).unwrap();
        assert!(matches!(resolved.source, RuntimeSource::Bundled));
        assert_eq!(resolved.ctr_path, bin.join("ctr.exe"));

        let _ = fs::remove_dir_all(root);
    }

    fn unique_test_dir() -> PathBuf {
        std::env::temp_dir().join(format!("krunvm-runtime-{}", crate::model::now_timestamp()))
    }
}
