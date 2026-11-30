// SPDX-License-Identifier: GPL-3.0-or-later
//! The highlighting profiles on this Mac: the built-ins plus the user's own
//! files in `<data>/highlight/`, and which one a tab uses.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use opnterm_core::model::DeviceProfile;
use opnterm_highlight::{Profile, ProfileError, builtin_profiles, detect, parse_profile, to_toml};

/// `<data dir>/highlight`.
pub fn data_highlight_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("highlight")
}

/// Built-in and user profiles. A user profile with a built-in's id
/// overrides it.
#[derive(Debug, Clone)]
pub struct ProfileLibrary {
    pub builtins: Vec<Profile>,
    pub user: Vec<Profile>,
    /// Files that could not be read, with the reason. They are left alone.
    pub problems: Vec<(PathBuf, String)>,
    dir: PathBuf,
    paths: HashMap<String, PathBuf>,
}

impl ProfileLibrary {
    /// Only the built-ins (no folder is read or written).
    pub fn builtin_only() -> ProfileLibrary {
        ProfileLibrary {
            builtins: builtin_profiles().to_vec(),
            user: Vec::new(),
            problems: Vec::new(),
            dir: PathBuf::new(),
            paths: HashMap::new(),
        }
    }

    /// Reads every `*.toml` in `dir`. Invalid or newer files are reported in
    /// `problems` and never changed.
    pub fn load(dir: &Path) -> ProfileLibrary {
        let mut lib = ProfileLibrary::builtin_only();
        lib.dir = dir.to_path_buf();
        let Ok(rd) = std::fs::read_dir(dir) else {
            return lib;
        };
        let mut files: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "toml"))
            .collect();
        files.sort();
        for path in files {
            let parsed = std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|t| parse_profile(&t).map_err(|e| e.to_string()));
            match parsed {
                Ok(p) if lib.paths.contains_key(&p.id) => lib.problems.push((
                    path,
                    format!("Another file already uses the id \"{}\"", p.id),
                )),
                Ok(p) => {
                    lib.paths.insert(p.id.clone(), path);
                    lib.user.push(p);
                }
                Err(e) => lib.problems.push((path, e)),
            }
        }
        lib
    }

    pub fn is_builtin(&self, id: &str) -> bool {
        self.builtins.iter().any(|p| p.id == id)
    }

    pub fn is_user(&self, id: &str) -> bool {
        self.user.iter().any(|p| p.id == id)
    }

    /// True when a user file replaces the built-in with this id.
    pub fn is_override(&self, id: &str) -> bool {
        self.is_builtin(id) && self.is_user(id)
    }

    /// Every profile in use, sorted by name.
    pub fn all(&self) -> Vec<&Profile> {
        let mut out: Vec<&Profile> = self
            .builtins
            .iter()
            .map(|b| self.user.iter().find(|u| u.id == b.id).unwrap_or(b))
            .chain(self.user.iter().filter(|u| !self.is_builtin(&u.id)))
            .collect();
        out.sort_by_key(|p| p.name.to_lowercase());
        out
    }

    /// Profiles in detection order: the built-ins (or their overrides) first,
    /// then the user's own.
    pub fn detection_order(&self) -> Vec<Profile> {
        self.builtins
            .iter()
            .map(|b| self.user.iter().find(|u| u.id == b.id).unwrap_or(b))
            .chain(self.user.iter().filter(|u| !self.is_builtin(&u.id)))
            .cloned()
            .collect()
    }

    pub fn get(&self, id: &str) -> Option<&Profile> {
        self.user
            .iter()
            .find(|p| p.id == id)
            .or_else(|| self.builtins.iter().find(|p| p.id == id))
    }

    /// Finds a profile by id, then by name; hosts saved before profiles
    /// had ids store the display name ("Juniper Junos").
    pub fn resolve(&self, key: &str) -> Option<&Profile> {
        if let Some(p) = self.get(key) {
            return Some(p);
        }
        let key = if key.eq_ignore_ascii_case("Juniper Junos") {
            "Junos"
        } else {
            key
        };
        self.all()
            .into_iter()
            .find(|p| p.name.eq_ignore_ascii_case(key))
    }

    fn path_for(&self, id: &str) -> PathBuf {
        self.paths
            .get(id)
            .cloned()
            .unwrap_or_else(|| self.dir.join(format!("{id}.toml")))
    }

    /// Saves a user profile as `<id>.toml` (atomically, readable by the user
    /// only). Saving a built-in's id makes an override.
    pub fn save(&mut self, p: Profile) -> std::io::Result<()> {
        crate::paths::ensure_private_dir(&self.dir)?;
        let path = self.path_for(&p.id);
        write_private(&path, to_toml(&p).as_bytes())?;
        self.paths.insert(p.id.clone(), path);
        match self.user.iter_mut().find(|u| u.id == p.id) {
            Some(u) => *u = p,
            None => self.user.push(p),
        }
        Ok(())
    }

    /// Deletes a user profile. Deleting an override brings the built-in back.
    pub fn delete(&mut self, id: &str) -> std::io::Result<()> {
        if !self.is_user(id) {
            return Ok(());
        }
        let path = self.path_for(id);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        self.paths.remove(id);
        self.user.retain(|u| u.id != id);
        Ok(())
    }

    /// Reads a profile file and saves it into the library.
    pub fn import(&mut self, path: &Path) -> Result<Profile, ProfileError> {
        let text = std::fs::read_to_string(path).map_err(|e| ProfileError::Toml(e.to_string()))?;
        let p = parse_profile(&text)?;
        self.save(p.clone())
            .map_err(|e| ProfileError::Toml(e.to_string()))?;
        Ok(p)
    }

    /// Writes a profile (built-in or user) to `path`.
    pub fn export(&self, id: &str, path: &Path) -> std::io::Result<()> {
        let p = self
            .get(id)
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no such profile"))?;
        std::fs::write(path, to_toml(p))
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("toml.tmp");
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// Which profile a tab highlights with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileChoice {
    /// No highlighting (auto-detect found nothing yet).
    None,
    /// Set on the host or folder.
    Set(String),
    /// Auto-detected from the session's first lines.
    Detected(String),
    /// Set to a profile that no longer exists; treated as `None`.
    MissingSet(String),
}

impl ProfileChoice {
    /// The id of the profile to highlight with.
    pub fn id(&self) -> Option<&str> {
        match self {
            ProfileChoice::Set(id) | ProfileChoice::Detected(id) => Some(id),
            _ => None,
        }
    }

    /// The status-bar label: "Cisco IOS · auto-detected", "Cisco IOS",
    /// "Old switch (missing)".
    pub fn label(&self, lib: &ProfileLibrary) -> Option<String> {
        let name = |id: &str| {
            lib.get(id)
                .map_or_else(|| id.to_string(), |p| p.name.clone())
        };
        match self {
            ProfileChoice::None => None,
            ProfileChoice::Set(id) => Some(name(id)),
            ProfileChoice::Detected(id) => Some(format!("{} \u{b7} auto-detected", name(id))),
            ProfileChoice::MissingSet(n) => Some(format!("{n} (missing)")),
        }
    }
}

/// Picks the profile for a tab from its setting and, for auto-detect, the
/// session's first output lines.
pub fn choose_profile(
    setting: &DeviceProfile,
    lib: &ProfileLibrary,
    first_lines: &[&str],
) -> ProfileChoice {
    match setting {
        DeviceProfile::Named(key) => match lib.resolve(key) {
            Some(p) => ProfileChoice::Set(p.id.clone()),
            None => ProfileChoice::MissingSet(key.clone()),
        },
        DeviceProfile::Auto => match detect(&lib.detection_order(), first_lines) {
            Some(p) => ProfileChoice::Detected(p.id.clone()),
            None => ProfileChoice::None,
        },
    }
}

/// The host editor's device-type label.
pub fn device_label_in(lib: &ProfileLibrary, d: &DeviceProfile) -> String {
    match d {
        DeviceProfile::Auto => "Auto-detect".into(),
        DeviceProfile::Named(key) => lib
            .resolve(key)
            .map_or_else(|| format!("{key} (missing)"), |p| p.name.clone()),
    }
}

/// Auto-detect followed by every profile (by id).
pub fn device_choices_in(lib: &ProfileLibrary) -> Vec<DeviceProfile> {
    std::iter::once(DeviceProfile::Auto)
        .chain(
            lib.all()
                .into_iter()
                .map(|p| DeviceProfile::Named(p.id.clone())),
        )
        .collect()
}
