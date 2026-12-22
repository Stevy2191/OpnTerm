// SPDX-License-Identifier: GPL-3.0-or-later
//! The Nmap page's tab.

use super::*;
use opnterm_ui::NmapView;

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
                let view = cx.new(|cx| NmapView::new(data, modals, cx));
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
