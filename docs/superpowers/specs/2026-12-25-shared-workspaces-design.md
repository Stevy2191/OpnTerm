<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Shared workspaces (#131, piece 2)

Approved by Sean, 2026-12-25. A server workspace can have members with roles, and one host
can be shared without sharing its workspace. It builds on piece 1
(`2026-12-20-server-hub-design.md`).

**It works when** Sean shares a workspace with a friend, the friend sees its hosts on desktop,
phone and web within a minute, and both can connect. Changes by either reach the other. After
Sean removes the friend, the server gives them nothing more.

## Decided

1. A single shared host hides its login: the server connects for the other person. It works
   only while the server is up, and only for hosts the server can connect to itself.
2. People accept an invitation once before a workspace appears.
3. Any account can share its own workspaces. There is no admin switch.
4. Members can see a shared workspace's credentials; admins are not automatically members.

## What people see

### Sharing a workspace

- A workspace's menu gets **Members**. An Owner types a user name or email, picks a role and
  sends the invitation. There is no list of accounts to browse.
- Before the first invitation: "Members can see everything in this workspace, including its N
  saved logins."
- The other person gets the invitation in all three apps and as a notice: **Accept**,
  **Decline**.
- You always keep one workspace that is not shared. Local workspaces can't be shared.

### Roles

| | Owner | Editor | User |
|---|---|---|---|
| Connect, use Files, run snippets and scripts | Yes | Yes | Yes |
| See saved logins | Yes | Yes | Yes |
| Run an existing schedule now | Yes | Yes | Yes |
| Add, change and delete hosts, logins, snippets, scripts | Yes | Yes | No |
| Make and change tunnels and schedules | Yes | Yes | No |
| Trust a new host key for everyone | Yes | Yes | Only for that session |
| Invite, remove and change roles | Yes | No | No |
| Delete the workspace | Yes | No | No |

Several Owners are allowed, and there is always at least one.

### Sharing one host

- A server workspace host's menu gets **Share host…** (Owners). The other person accepts once
  and finds it under **Shared with me**, with its name, address, status and metrics.
- They open terminals, Files, Docker and Services on it through the server. They can't edit it
  or see its login, notes, folder or jump hosts.
- It follows the original. Deleting the host removes the share.
- If the server can't connect to a host by itself, **Share host…** says why and is off.

## How it works

### Storage and sync

- A shared workspace has its own store (`shared_workspaces`, `shared_items`,
  `workspace_members`) with its own revisions, tied to no account. Private ones stay as they
  are.
- Sharing moves the items across in one transaction. Nothing is sealed again: an item is bound
  to its id, version and workspace, not to the account. The account keeps only its key item.
  A workspace whose other members left stays in the shared store.
- Each device pulls its account as now, plus one stream per shared workspace
  (`/v1/workspaces/{id}/items`). The server checks membership on every request.
- Changes merge as between two devices. The server records who last changed each item.
- Each shared workspace has the quota an account has.

### Keys

- The server hands a new member the workspace's key, sealed to their identity key (the X25519
  pair Approvals uses). The app keeps it sealed with the account key, as for its own
  workspaces.
- Each push names its key's fingerprint, so changing keys can be added later.

### What the server runs

- Tunnels, schedules and metrics of a shared workspace belong to the workspace: they run once,
  and go on when the person who made them leaves.
- Sessions stay private to who opened them. Run history stays private to each person.
- Notices go to Owners and Editors; each person can turn them off per workspace.
- Approvals: server-wide rules apply to everyone and to the workspace's own work; personal
  rules hold only what that person does.
- A single shared host is a row: this person may use this host of this workspace. The server
  resolves the host each time. An unknown host key can't be trusted by the other person.

## Removing people

- The server refuses them from that moment and ends their sessions on its hosts.
- Their apps delete the local copy only when the server names the workspace as gone, never on
  an error or a missing entry. Unsynced changes are lost, and the app says so.
- The Owner is told to change the passwords, with the list of logins.
- The workspace key is not changed.

## Edge cases

- No Owner can sign in any more: an admin can name a member as Owner. It is logged, every
  member gets a notice, and the admin sees neither the name nor the contents.
- A role is lowered while someone is offline: their changes are refused at the next sync and
  kept as conflict notices.
- Two accounts of one server on the same computer, both members: the workspace shows once,
  under the account with the higher role.
- The server loses its sessions key: an Owner's or Editor's app hands the same key over again.
- Old apps: the API version goes up to 3 with the apps' part. Server and apps update together.
- An invitation to an unknown name gets the same answer as one to a known name, and is listed
  the same. Invitations are rate limited.

## Not included

Groups, roles per folder, people on another server, public links, terminal sharing (piece 3),
jobs across many hosts (piece 4), API keys (piece 5).

## Build order

1. Server: the store, members, invitations, roles, the key, the log.
2. Shared sync code: a stream per shared workspace; joining, leaving, being removed.
3. Apps: Members, invitations and role limits on desktop, web and phone.
4. Server work per workspace: tunnels, schedules, metrics, notices, approvals.
5. Sharing one host.
6. Docs and release notes.
