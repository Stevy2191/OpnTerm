// SPDX-License-Identifier: GPL-3.0-or-later
//! The Nmap page's tab.

use std::path::Path;

use super::*;
use opnterm_core::nmap::{LOCAL_FOLDERS, ShellKind, find_local};
use opnterm_ui::NmapView;

/// How this computer's nmap is written: by name, or on Windows with its
/// folder when it is not on the PATH (its installer may leave it out).
fn local_program() -> String {
    let path = std::env::var_os("PATH");
    if !cfg!(windows) || find_local(path.as_deref(), &[]).is_some() {
        return "nmap".into();
    }
    let extra: Vec<&Path> = LOCAL_FOLDERS.iter().map(Path::new).collect();
    find_local(None, &extra)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "nmap".into())
}

impl Shell {
    /// Shows the Nmap tab (one per window), with `target` filled in when
    /// given.
    pub(super) fn open_nmap(&mut self, target: Option<String>, cx: &mut Context<Self>) {
        let mut opened = None;
        self.update(cx, |w| opened = Some(w.open_nmap()));
        let Some((tab, _)) = opened else { return };
        let view = match self.content.nmap.get(&tab) {
            Some(v) => v.clone(),
            None => {
                let (data, modals) = (self.data.clone(), self.modals.clone());
                let shell = resolve_shell(std::env::var("SHELL").ok().as_deref());
                let kind = ShellKind::of(&shell);
                let view = cx.new(|cx| NmapView::new(data, modals, kind, local_program(), cx));
                Rc::make_mut(&mut self.content)
                    .nmap
                    .insert(tab, view.clone());
                view
            }
        };
        if let Some(target) = target {
            view.update(cx, |v, cx| v.set_target(target, cx));
        }
        cx.notify();
    }
}
