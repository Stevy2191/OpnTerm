// SPDX-License-Identifier: GPL-3.0-or-later
//! Saving files to an SFTP backup destination (#21) from the page: the
//! destination's host through the relay, as a run reaches it, then
//! [`opnterm_core::destinations::save`] for each file. Folder and SMB
//! destinations are saved by the apps; the page downloads instead.

use std::rc::Rc;

use opnterm_core::destinations::{Destination, Place, Saved, save};
use opnterm_core::output_name::NameVars;
use opnterm_ssh::sftp::SftpDest;

use crate::browser::unix_ms;
use crate::connect::ConnectPlan;
use crate::script::sftp;
use crate::session::{self, Ask, Net};

/// One file to save: its name variables (`{file}` set) and bytes.
pub struct DestFile {
    pub vars: NameVars,
    pub bytes: Vec<u8>,
}

/// Saves `files` to `dest`, whose host `plan` reaches: each file's result,
/// in order, or why the host could not be reached.
pub async fn save_files(
    net: &Net,
    plan: &ConnectPlan,
    ask: Rc<dyn Ask>,
    dest: &Destination,
    files: &[DestFile],
) -> Result<Vec<Result<Saved, String>>, String> {
    let Place::Sftp { path, .. } = &dest.place else {
        return Err("This destination is saved to by the apps.".into());
    };
    if plan.protocol != opnterm_core::model::Protocol::Ssh {
        return Err("SFTP destinations need an SSH host.".into());
    }
    let conn = session::connect_ssh(net, plan, ask).await?;
    let name = plan.target.name.clone();
    let out = match sftp(&conn, &name).await {
        Err(e) => Err(e),
        Ok(remote) => {
            let mut fs = SftpDest::new(&remote, path);
            let mut out = Vec::new();
            for f in files {
                let now = u64::try_from(unix_ms() / 1000).unwrap_or(0);
                out.push(save(&mut fs, dest, &f.vars, &f.bytes, now).await);
            }
            Ok(out)
        }
    };
    conn.close().await;
    out
}
