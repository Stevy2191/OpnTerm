// SPDX-License-Identifier: AGPL-3.0-or-later
//! The server as the hub (#131): the workspaces accounts handed over, each
//! with a key of its own that the server can open.

pub mod api;
pub mod keys;
// Tunnels, checks and schedules use the rest of it in the next steps.
#[allow(dead_code)]
pub mod open;
