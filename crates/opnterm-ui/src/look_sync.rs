// SPDX-License-Identifier: GPL-3.0-or-later
//! The account's look and imported skins, synced (#112).
//!
//! After an account's first sync round on this computer, its look wins:
//! it is applied here, unless Settings > Appearance > "Keep this look on
//! this computer" is on. If the account has none yet, this computer's look
//! becomes the account's. From then on a change here is saved for every
//! unlocked account, and a look from another device is applied when a
//! round brings it.
//!
//! Imported skins sync as their `skin.toml` and `strings.toml` only: a skin
//! another device imported is written to the skins folder here without its
//! fonts and pictures, and this computer's skins are offered to the
//! account. They sync whether or not the look does.

use std::collections::HashSet;
use std::path::Path;

use gpui::{App, Entity, Global};
use opnterm_core::ids::AccountId;
use opnterm_core::look::{Look, SyncedSkin};
use opnterm_state::AppData;

use crate::settings::{AppSettings, UserSkins, load_user_fonts};

#[derive(Default)]
struct LookSync {
    /// Accounts whose first round here is done: their look is known.
    seen: HashSet<AccountId>,
    /// The look last applied or saved.
    last: Option<Look>,
}

impl Global for LookSync {}

/// After a round of account `a`: on its first, the account's look is
/// applied (or this computer's saved for it); later, a look another device
/// saved is applied. Skins the account has and this computer lacks are
/// written here, and this computer's skins are offered to the account.
pub fn after_round(data: &Entity<AppData>, a: AccountId, cx: &mut App) {
    let first = cx.default_global::<LookSync>().seen.insert(a);
    let synced = data.read(cx).account_look(a).ok().flatten();
    let settings = AppSettings::get(cx);
    match synced {
        Some(look) => {
            if !settings.own_look && settings.look() != look {
                AppSettings::update(cx, |s| s.set_look(&look));
            }
            // What this computer now shows; not to be sent back.
            cx.default_global::<LookSync>().last = Some(AppSettings::get(cx).look());
        }
        None if first && !settings.own_look => {
            let look = settings.look();
            let _ = data.update(cx, |d, _| d.save_account_look(a, &look));
            cx.default_global::<LookSync>().last = Some(look);
        }
        None => {}
    }
    receive_skins(data, a, cx);
    if first {
        offer_skins(data, a, cx);
    }
}

/// Called about every second: a look changed here is saved for every
/// account whose look is known.
pub fn tick(data: &Entity<AppData>, cx: &mut App) {
    let settings = AppSettings::get(cx);
    if settings.own_look {
        return;
    }
    let look = settings.look();
    let state = cx.default_global::<LookSync>();
    if state.last.as_ref() == Some(&look) || state.seen.is_empty() {
        return;
    }
    state.last = Some(look.clone());
    let accounts: Vec<AccountId> = state.seen.iter().copied().collect();
    data.update(cx, |d, _| {
        for a in accounts {
            if d.is_account_unlocked(a) {
                let _ = d.save_account_look(a, &look);
            }
        }
    });
}

/// An account was locked or removed: its look is read again after its
/// next first round.
pub fn forget(a: AccountId, cx: &mut App) {
    cx.default_global::<LookSync>().seen.remove(&a);
}

/// A skin imported here: offered to every unlocked account.
pub fn skin_imported(data: &Entity<AppData>, id: &str, cx: &mut App) {
    let Some(skin) = read_skin(cx, id) else {
        return;
    };
    data.update(cx, |d, _| {
        let accounts: Vec<AccountId> = d.accounts().iter().map(|r| r.id).collect();
        for a in accounts {
            if d.is_account_unlocked(a) {
                let _ = d.save_account_skin(a, &skin);
            }
        }
    });
}

/// A skin deleted here: no longer synced (other devices keep their copy).
pub fn skin_deleted(data: &Entity<AppData>, id: &str, cx: &mut App) {
    data.update(cx, |d, _| {
        let accounts: Vec<AccountId> = d.accounts().iter().map(|r| r.id).collect();
        for a in accounts {
            if d.is_account_unlocked(a) {
                let _ = d.delete_account_skin(a, id);
            }
        }
    });
}

/// A skin's text files from the skins folder, with what the web page
/// needs to show it.
fn read_skin(cx: &App, id: &str) -> Option<SyncedSkin> {
    let dir = UserSkins::get(cx).dir.clone()?.join(id);
    let skin_toml = std::fs::read_to_string(dir.join("skin.toml")).ok()?;
    let strings_toml = std::fs::read_to_string(dir.join("strings.toml")).ok();
    opnterm_skin::synced_skin(id, skin_toml, strings_toml)
}

fn offer_skins(data: &Entity<AppData>, a: AccountId, cx: &mut App) {
    let ids: Vec<String> = UserSkins::get(cx)
        .skins
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    let skins: Vec<SyncedSkin> = ids.iter().filter_map(|id| read_skin(cx, id)).collect();
    data.update(cx, |d, _| {
        for s in &skins {
            let _ = d.save_account_skin(a, s);
        }
    });
}

/// Writes the account's skins this computer lacks into the skins folder.
fn receive_skins(data: &Entity<AppData>, a: AccountId, cx: &mut App) {
    let Ok(synced) = data.read(cx).account_skins(a) else {
        return;
    };
    let users = UserSkins::get(cx);
    let Some(dir) = users.dir.clone() else { return };
    let mut wrote = false;
    for s in synced {
        if !safe_id(&s.id) || dir.join(&s.id).exists() {
            continue;
        }
        // Only a skin this version can read is written.
        if opnterm_skin::parse_skin(&s.skin_toml, s.strings_toml.as_deref()).is_err() {
            continue;
        }
        if write_skin(&dir.join(&s.id), &s).is_ok() {
            wrote = true;
        }
    }
    if wrote {
        cx.set_global(UserSkins::load(dir));
        load_user_fonts(cx);
        crate::settings::apply_appearance(cx);
    }
}

fn write_skin(dir: &Path, s: &SyncedSkin) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("skin.toml"), &s.skin_toml)?;
    if let Some(t) = &s.strings_toml {
        std::fs::write(dir.join("strings.toml"), t)?;
    }
    Ok(())
}

/// A folder name another device may send: no paths, no hidden names.
fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('.')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

#[cfg(test)]
mod tests {
    use super::safe_id;

    #[test]
    fn only_plain_folder_names_are_written() {
        assert!(safe_id("cursed-copy"));
        assert!(safe_id("my_skin.2"));
        assert!(!safe_id("../etc"));
        assert!(!safe_id("a/b"));
        assert!(!safe_id(".hidden"));
        assert!(!safe_id(""));
    }
}
