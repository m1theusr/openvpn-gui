//! Persistence and import of VPN profiles.

use anyhow::{Context, Result, bail};
use std::fs;
use std::path::{Component, Path, PathBuf};

use super::model::{Profile, ProfileInfo};
use super::ovpn::OvpnConfig;
use crate::config;
use crate::format;

const MAX_CONFIG_SIZE: u64 = 2 * 1024 * 1024;

/// Everything the import screen needs to show before committing an import.
#[derive(Debug, Clone)]
pub struct ImportPreview {
    pub source: PathBuf,
    pub suggested_name: String,
    pub info: ProfileInfo,
    pub missing_files: Vec<String>,
    pub unsupported_files: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ImportOptions {
    pub name: String,
    pub use_auth: Option<bool>,
    pub username: Option<String>,
}

#[derive(Debug, Default)]
pub struct ProfileStore {
    profiles: Vec<Profile>,
}

impl ProfileStore {
    fn index_path() -> PathBuf {
        config::config_dir().join("profiles.json")
    }

    pub fn load() -> Self {
        let path = Self::index_path();
        let mut profiles: Vec<Profile> = match fs::read_to_string(&path) {
            Ok(data) => serde_json::from_str(&data).unwrap_or_else(|e| {
                log::error!("Corrupt {}: {e}", path.display());
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };

        let mut migrated = false;
        for p in &mut profiles {
            if p.id.is_empty() {
                p.id = glib::uuid_string_random().to_string();
                migrated = true;
            }
            if p.imported == 0 {
                p.imported = fs::metadata(&p.config_path)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or_else(format::now_unix);
                migrated = true;
            }
            if p.legacy_imported_at.is_some() && p.use_auth.is_none() && p.username.is_some() {
                // ≤ 0.4 always sent credentials when a username was stored.
                p.use_auth = Some(true);
                migrated = true;
            }
            // Imported configs embed private keys: keep them private.
            config::set_mode(Path::new(&p.config_path), 0o600);
            p.refresh_info();
        }

        let store = Self { profiles };
        if migrated {
            store.save();
        }
        store
    }

    pub fn save(&self) {
        let path = Self::index_path();
        match serde_json::to_string_pretty(&self.profiles) {
            Ok(data) => {
                if let Err(e) = fs::write(&path, data) {
                    log::error!("Failed to save profiles: {e}");
                }
                config::set_mode(&path, 0o600);
            }
            Err(e) => log::error!("Failed to serialize profiles: {e}"),
        }
    }

    pub fn all(&self) -> &[Profile] {
        &self.profiles
    }

    pub fn get(&self, id: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Profile> {
        self.profiles.iter_mut().find(|p| p.id == id)
    }

    /// Whether `path` was already imported (by source path or by name).
    pub fn is_imported(&self, path: &Path) -> bool {
        let src = path.to_string_lossy();
        let stem = path.file_stem().map(|s| s.to_string_lossy().to_string());
        self.profiles.iter().any(|p| {
            p.source_path.as_deref() == Some(src.as_ref())
                || stem.as_deref() == Some(p.name.as_str())
        })
    }

    fn unique_name(&self, base: &str) -> String {
        let base = base.trim();
        let base = if base.is_empty() { "VPN Profile" } else { base };
        if !self.profiles.iter().any(|p| p.name == base) {
            return base.to_string();
        }
        (2..)
            .map(|i| format!("{base} ({i})"))
            .find(|n| !self.profiles.iter().any(|p| &p.name == n))
            .unwrap()
    }

    /// Read and validate a config file without importing it.
    pub fn preview(&self, source: &Path) -> Result<ImportPreview> {
        let meta =
            fs::metadata(source).with_context(|| format!("Cannot read {}", source.display()))?;
        if !meta.is_file() {
            bail!("Not a file");
        }
        if meta.len() > MAX_CONFIG_SIZE {
            bail!("File is too large to be an OpenVPN profile");
        }
        let bytes = fs::read(source)?;
        let text = String::from_utf8_lossy(&bytes);
        let cfg = OvpnConfig::parse(&text);
        if !cfg.looks_valid() {
            bail!("This file is not an OpenVPN client profile (no “remote” server found)");
        }

        let base = source.parent().unwrap_or(Path::new("/"));
        let mut missing_files = Vec::new();
        let mut unsupported_files = Vec::new();
        for (rel, abs) in cfg.resolve_files(base) {
            if Path::new(&rel)
                .components()
                .any(|c| matches!(c, Component::ParentDir))
            {
                unsupported_files.push(rel);
            } else if !abs.is_file() {
                missing_files.push(rel);
            }
        }

        let stem = source
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();

        Ok(ImportPreview {
            source: source.to_path_buf(),
            suggested_name: self.unique_name(&stem),
            info: ProfileInfo::from_config(&cfg),
            missing_files,
            unsupported_files,
        })
    }

    /// Copy the config (and the files it references) into a private
    /// per-profile directory and register the profile.
    pub fn import(&mut self, preview: &ImportPreview, opts: ImportOptions) -> Result<Profile> {
        let id = glib::uuid_string_random().to_string();
        let dir = config::profiles_dir().join(&id);
        config::ensure_private_dir(&dir);

        let result = (|| -> Result<PathBuf> {
            let file_name = preview
                .source
                .file_name()
                .map(|f| f.to_os_string())
                .unwrap_or_else(|| "profile.ovpn".into());
            let dest = dir.join(&file_name);
            fs::copy(&preview.source, &dest).context("Failed to copy profile")?;
            config::set_mode(&dest, 0o600);

            let text = fs::read_to_string(&dest).unwrap_or_default();
            let cfg = OvpnConfig::parse(&text);
            let base = preview.source.parent().unwrap_or(Path::new("/"));
            for (rel, abs) in cfg.resolve_files(base) {
                let relp = Path::new(&rel);
                if relp.is_absolute()
                    || relp
                        .components()
                        .any(|c| !matches!(c, Component::Normal(_)))
                    || !abs.is_file()
                {
                    continue;
                }
                let target = dir.join(relp);
                if let Some(parent) = target.parent() {
                    config::ensure_private_dir(parent);
                }
                fs::copy(&abs, &target).with_context(|| format!("Failed to copy {rel}"))?;
                config::set_mode(&target, 0o600);
            }
            Ok(dest)
        })();

        let dest = match result {
            Ok(d) => d,
            Err(e) => {
                fs::remove_dir_all(&dir).ok();
                return Err(e);
            }
        };

        let mut profile = Profile {
            id,
            name: self.unique_name(&opts.name),
            config_path: dest.to_string_lossy().into_owned(),
            source_path: Some(preview.source.to_string_lossy().into_owned()),
            imported: format::now_unix(),
            last_connected: None,
            use_auth: opts.use_auth,
            username: opts.username.filter(|u| !u.trim().is_empty()),
            save_password: false,
            password: None,
            legacy_imported_at: None,
            info: ProfileInfo::default(),
        };
        profile.refresh_info();
        self.profiles.push(profile.clone());
        self.save();
        Ok(profile)
    }

    pub fn rename(&mut self, id: &str, name: &str) -> Option<String> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        let taken = self.profiles.iter().any(|p| p.id != id && p.name == name);
        let final_name = if taken {
            self.unique_name(name)
        } else {
            name.to_string()
        };
        let p = self.get_mut(id)?;
        p.name = final_name.clone();
        self.save();
        Some(final_name)
    }

    pub fn update(&mut self, id: &str, f: impl FnOnce(&mut Profile)) {
        if let Some(p) = self.get_mut(id) {
            f(p);
            self.save();
        }
    }

    /// Remove a profile and the private copy of its files.
    pub fn remove(&mut self, id: &str) -> Option<Profile> {
        let idx = self.profiles.iter().position(|p| p.id == id)?;
        let profile = self.profiles.remove(idx);
        self.save();

        let profiles_root = config::profiles_dir();
        let wd = profile.working_dir();
        if wd.starts_with(&profiles_root) && wd != profiles_root {
            fs::remove_dir_all(&wd).ok();
        } else if wd.starts_with(config::config_dir()) {
            // Legacy layout: ~/.config/openvpn-gui/configs/<name>.ovpn
            fs::remove_file(profile.config_file()).ok();
        }
        Some(profile)
    }
}
