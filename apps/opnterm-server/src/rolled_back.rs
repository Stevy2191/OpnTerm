// SPDX-License-Identifier: AGPL-3.0-or-later
//! `<data>/rolled-back`: this server's data was put back to an older state,
//! by a rollback on the host (`opnterm-server rollback`, or the web page) or
//! by a restored backup. The apps are told with every pull, so a device whose
//! copy is newer asks before it follows.

use opnterm_proto::RolledBack;
use std::path::Path;

pub(crate) const FILE: &str = "rolled-back";

pub(crate) async fn read(data_dir: &Path) -> Option<RolledBack> {
    let b = tokio::fs::read(data_dir.join(FILE)).await.ok()?;
    serde_json::from_slice(&b).ok()
}

/// Notes that the data in `data_dir` was just put back.
pub(crate) fn write(data_dir: &Path) -> Result<(), String> {
    let note = RolledBack {
        id: uuid::Uuid::new_v4().simple().to_string(),
        at: crate::now(),
    };
    let path = data_dir.join(FILE);
    let b = serde_json::to_vec(&note).map_err(|e| e.to_string())?;
    std::fs::write(&path, b).map_err(|e| format!("cannot write {}: {e}", path.display()))
}
