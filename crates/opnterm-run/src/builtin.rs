// SPDX-License-Identifier: GPL-3.0-or-later
//! Scripts OpnTerm brings itself.

use opnterm_core::ids::WorkspaceId;
pub use opnterm_core::scripts::SAVE_CONFIG_ID;
use opnterm_core::scripts::{Script, ScriptKind, new_script};

/// Saves a switch's config to a file of the run (#161). It never prints
/// the config: configs hold password hashes and communities.
pub fn save_config_script(workspace: WorkspaceId) -> Script {
    let mut s = new_script(workspace, "Save config", ScriptKind::Rhai);
    s.id = SAVE_CONFIG_ID;
    s.body = "enable();\nwrite_file(host.name + \".cfg\", config());\n".into();
    s
}
