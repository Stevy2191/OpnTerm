# Release notes: shared workspaces

Text for the top of the GitHub Release. The list of changes under it is made by the
release workflow.

---

## Read this before you update

**Update the server and every app together.** Old apps stop syncing with a new server, and
new apps with an old one, until both are updated. Nothing on your devices is lost meanwhile.
The server changes its database when it starts; it can't go back to the older version
without a backup from before.

## Shared workspaces

- **Share a workspace** with other people on your server: open its menu, **Members...**, and
  invite someone as **Owner**, **Editor** or **User**. They accept once, on any device. Members
  see its saved logins, so share it with people you would give the passwords to.
- **Share one host** without its login: **Share host...** in its menu. The other person finds it
  under **Shared with me** and uses its terminals, files, containers and services through the
  server.
- Tunnels, schedules and checks of a shared workspace run once for everyone and go on when
  the person who made them leaves.
- **Removing someone** ends their access and their sessions at once, and the app lists the
  logins to change.

More in [Hosting a server](https://github.com/Stevy2191/OpnTerm/blob/main/docs/SERVER.md#shared-workspaces)
and the [security model](https://github.com/Stevy2191/OpnTerm/blob/main/docs/SECURITY-MODEL.md#shared-workspaces).
