# Features

Everything OpnTerm does today, and how to use it. Back to the [README](../README.md).

**Terminal**
- Local shell tab (your login shell), tabs and split panes
- **Tabs in a split**: each pane shows its own tabs in its header, so every tab is always in
  sight; drag one onto another pane to move it, or right-click it for its menu. The tab row
  at the top names the split (`web-01 · 2 panes`), and from a page it takes you back to it.
  With one pane the tabs are in the top row.
- **Many tabs**: names stay readable. When they do not fit, the row scrolls (with
  the wheel) and **+3 ▾** lists every tab by its full name. Drag a tab onto another to put
  it there. A second terminal of a host is numbered: `web-01 (2)`.
- **A tab's right-click menu**: **Rename** (or double-click the tab), a color, open
  the same host again, **Reconnect**, move to a new pane, close the others or those to the
  right, and **Reopen closed tab** (⇧⌘T; Ctrl+Shift+Z on Linux and Windows), which connects
  again and keeps the tab's name and color. On the desktop names and colors come back with
  **Where I left off** (Settings > General); on the web page, with **Open again** after a
  refresh.
- **+** in the tab row lists the hosts opened last (on the desktop also a shell on this
  computer and a serial console), then every host; type to search or to connect to an address. ⌘T
  (Ctrl+Shift+T) still opens a shell here at once.
- **Panes** (desktop): drag the gap between two panes to resize them, and double-click it to
  make them equal; a layout button puts every size back. A pane has a smallest size, and Split
  only shows where there is room. The button in a pane's header makes it **fill the window**
  and puts the split back. Settings, the Dashboard and the other pages fill the window over a
  split; close the page or go back to a terminal and the split is as it was. To keep a page
  beside a terminal, drag its tab onto a pane.
- **Shared keyboard**: a pane split off a shared one shares too. The line over the panes says
  so when the pane you are in is left out, with **Share this pane**. Files or another tool in
  a shared pane does not end it: sharing waits until its terminal shows again.
- **Accents and other scripts** (desktop): letters composed from several keys (`é`, `ñ`,
  Chinese, Japanese) and text that other programs type for you go into terminals and text
  fields as they are
- **Splitting asks what goes in the new pane** (desktop): the same host again (press
  Enter), a shell on this computer, an open tab, or any host or `user@host` you type. Esc
  closes the pane. Skip the question with **Open in split: right / below** in a host's
  menu, by dragging a host from the list onto the edge of a pane, or with ⌘Enter
  (Ctrl+Enter on Linux and Windows) in **Go to**. On the web page the **Split** buttons in the tab row ask the
  same; Split right and down in a tab's menu open the same host at once.
- Scrollback (10,000 lines by default), search, selection, copy and paste with a
  confirmation for multi-line pastes (desktop; can be turned off in Settings > Terminal),
  zoom, clickable URLs
- Optional copy on select and right-click paste (Settings > Terminal); otherwise a
  right-click opens a menu with Copy, Paste and Open files here
- Dragging a selection past the top or bottom edge scrolls the terminal (faster the
  further you go), so long output can be selected without the scroll wheel
- **Go to** (⌘K; Ctrl+Shift+K on Linux; on the web page Ctrl+K, or Ctrl+Shift+K inside
  a terminal): one box over open tabs, every workspace's hosts, snippets, the pages
  and a few actions. Type to narrow it, Up and Down to move, Enter to open; a
  snippet with no questions runs in the tab shown.
- **Quick connect:** type an address in the host search (`user@host:port`,
  `nas.lan`, `telnet://switch:23`) and press Enter, or click **Connect to ...**, to
  open a terminal without saving a host first. The password is asked for, with the
  user filled in. **Save Tab as Host** (File menu; **Save as host...** in the tab's
  menu on the web page) keeps it.
- **Save a login where you type it.** When a host has no saved login, the sign-in
  question asks what to do with the one you type: **This host**, **All of** its folder
  (every host in the folder then uses it) or **Don't save**. It is saved only once it
  has signed in, so a mistyped password never is. In a server workspace that is all the
  server needs to check the host and run its scripts, whichever app you added it from.
- The **Server** tab (View > Server; the **Server** button on the web page) shows
  what runs on the OpnTerm server for you as three cards: **Running
  sessions** ("4 of 20 allowed", with a bar that turns amber one below the limit
  and red at it), **Tunnels** and **Scheduled snippets**. Click a card for its
  list under it (remembered): a table of running sessions (Host, Where, Started,
  Status) with Attach, End and End all detached; a table of the hosts with
  tunnels (Host, Address, Status, Tunnels) with a filter and Add tunnel; and the scheduled snippets. **End** removes the row at
  once and offers **Undo** for 5 seconds; the lists also refresh by themselves.
- **On Android**, the **Sessions** tab switches between **This phone** and **On the
  server** (the running sessions of one signed-in account, with the same bar, End,
  Attach and End all detached). A host's page shows its tunnels on the
  server, and **Snippets** has **Scheduled on the server**.
- **One workspace at a time** (#101, desktop): the sidebar shows only the open workspace,
  with a picker at the top (⇧⌘A) listing every workspace by account; the choice is
  remembered. New host and New folder go into it, search still finds hosts in every
  workspace and switches to the one you open, and tabs from other workspaces keep
  running.
- **Keep the Hosts panel open** (desktop): the pin at the top of the Hosts panel keeps it
  open beside your tabs, which move over to make room, instead of over them. The Hosts
  icon and ⌘B (Ctrl+Shift+B) then close it and bring it back, and it opens the way you
  left it next time. Unpinned, it closes by itself when you go back to a terminal.
- **One workspace at a time on a phone** (#99): on Android, Hosts and Snippets have a
  workspace button in the title that lists every workspace, grouped under This phone
  and each server; picking one shows only it (remembered, and the first workspace if
  nothing was picked),
  and new hosts and snippets go into it. The web page on a phone has the same button at
  the top of its drawer. Filtering or searching still looks across every workspace.
- **Workspaces on the web page** (#96): **Add workspace...** (under the workspaces in the
  sidebar, and in a workspace's menu) makes a new workspace of the account; Workspace
  settings has **Rename...** and **Delete workspace...**, which says how many hosts, folders
  and snippets go with it. All three sync to the apps and phones like any other change.
- **Shared workspaces** (every app): a server workspace can have other people of the same
  server in it. **Members...** in its menu invites someone by user name or email as
  **Owner** (also invites and removes people), **Editor** (also changes hosts, logins,
  snippets, tunnels and schedules) or **User** (connects and runs things, changes
  nothing). They accept once and it appears on all their devices. Members see everything
  in it, saved logins included; the app says how many before the first invitation.
- **Share one host** (every app): **Share host...** in the menu of a server workspace's
  host lets someone use only that host. They find it under **Shared with me** and open its
  terminals, files, containers and services through the server, without getting its login,
  notes or jump hosts. It works for hosts the server can connect to by itself. More in
  [Hosting a server](SERVER.md#shared-workspaces).
- **Unlock with my computer login** (desktop, macOS; Settings > Security, off by default):
  your workspaces, server accounts included, unlock when you log in to or unlock the
  computer, and lock when the computer locks or sleeps. Turning it on asks for the master
  password once and keeps it in the login keychain on this computer only, for every
  workspace it opens; it also turns the idle timer from its 15-minute default to Never, so
  the computer's own lock is the lock (a delay you chose stays). A workspace with another
  master password is listed with its own switch, and is added the next time you unlock it
  with its password. Each workspace's switch can leave it out. Turning the setting off, or
  changing a master password, removes the saved password. Anyone using your unlocked
  computer can open the workspaces without the master password. If it can't unlock, the
  usual password prompt opens. After an update it asks for the master password once: macOS
  lets only the version that saved the password read it, and OpnTerm saves it again then
  instead of showing macOS's "wants to use your confidential information" question.
- **On Android**, **Settings** > **Servers** > **Link a server** signs the phone in to your
  OpnTerm server (address, email or user name, password, two-factor code). Its
  workspaces appear as sections of the host list and sync both ways: on unlock, after
  each change, every minute and with **Sync now**. A new host chooses its workspace.
  The vault's unlock, fingerprint included, opens a server account that has the same
  password; another one shows **Unlock** on the Servers screen. **Sign out** keeps the
  hosts on the phone offline; **Remove from phone** deletes them here only.
  To skip typing the address, open Settings > Account and security > **Link a phone**
  on the server's web page and tap **Scan QR code** on the phone (or scan it with the
  camera app): the address and your sign-in name are filled in. The code holds no
  password or token.
  On Android 14 and later, **Sign in with a passkey** (after the password) uses a
  passkey you added on the server's web page in place of the two-factor code, from
  the phone's passkey manager (Google Password Manager, Bitwarden, 1Password and
  others). The password still opens the vault. It needs the server on HTTPS with a
  name (as for passkeys in the browser); the server publishes
  `/.well-known/assetlinks.json` so Android lets the OpnTerm app use them. Builds of
  the app signed with another key aren't listed there.
  Snippets sync the same way: the Snippets screen and a terminal's </> panel list
  them by workspace, and a new snippet chooses its workspace.
- The Android app's bottom bar has **Home**, **Hosts**, **Sessions**, **Tools**
  and **Settings** (Servers, lock, paste images, updates). Home has **Quick connect** (type `user@host:port`, or
  `telnet://switch`, to connect without saving the host), the open sessions, the hosts
  you pinned (long-press a host, **Pin to top**; pins stay on the phone) and what
  needs a look: an update, the networks that are up, servers that are locked or
  offline.
- With the phone on its side and the keyboard up, the session bar and the status line
  make way, so the terminal keeps its room above the keys. They come back when the
  keyboard goes.
- The phone's **Tools** has two sections. **On a host**: Files, Docker, Services,
  **Host Metrics** and **Tunnels**,
  each opening on a host picked from a **Pick a host** sheet (search by name or
  address). The sheet lists the hosts in the account and workspace shown that have the
  tool turned on in the host editor, marks those with a session open, and connects
  first when needed. **Saved**: Snippets, Scripts, Approvals, Run history, Backup
  destinations and Networks. **From your server** (with a linked server): **Alerts**,
  the monitored hosts that need attention (host, what is wrong, since when), with a
  count, a Refresh button, and a tap to open the host's Metrics. **Host Metrics** shows
  one host's CPU and load, memory and swap, disks, network interfaces, OS, uptime and
  logins, read every 5 seconds while open over the host's own connection (from the
  phone or through the server, as the host is set), with CPU and memory graphs of the
  last day when the host's server monitors it, else of the reads since it opened.
  Hosts with Metrics turned off in their editor are not listed. **Tunnels** runs a
  host's saved port forwards from the phone on a connection of their own, with no
  terminal, like the desktop's tunnels: each forward with its state (listening,
  connections, why it failed), and **Start**, **Stop** and **Restart** (tries again now
  while waiting to reconnect). Tunnels running on the phone, for any host, are listed
  at the top. A tunnel signs in by itself and asks nothing, so the host's password or
  key must be saved and its host key trusted (connect once first); remote forwards and
  ones open to other devices are confirmed before they start. It reconnects when the
  connection drops, keeps the app running in the background (the notification counts
  tunnels, and **Disconnect all** stops them too), and is one Run history entry,
  Running until it stops. The phone's **Snippets** screen
  has **Sort** (saved order or name), **Folders** (all, no folder, or one folder; shown
  once a snippet is in a folder) and **New** in its top bar, and with none saved,
  **Create snippet**. Each row shows its folder, and search matches folder names.
- Several servers on one phone (work and home, say): link each from **Settings** > **Servers**. Each
  account's workspaces are sections of the host list, named with the server once there
  are two. The switcher at the top of Home shows **All**, **This phone** or one server, as
  the desktop's sidebar does; Hosts and Snippets have the workspace in their title. Open
  sessions keep running whatever is shown, and a new host or snippet goes to the shown
  workspace. After linking a server, Hosts shows its workspace; an empty workspace says so
  and offers the ones that have hosts.
- **Hosts on Android** (#103): the top bar has the bell (the servers' alerts), Search,
  **Quick connect** (host, port, user, password or key; **Save to my hosts** keeps it,
  otherwise nothing is saved), **+** and **⋮**: **Select hosts** (connect, edit
  several together, move to a folder or workspace, pin or delete them), **Reorder hosts** (arrows on each
  row, in your own order), **Customize list** (address, username, port, tags, feature
  pills, status dot), **Credentials** (saved passwords and keys, with the hosts that use
  them) and **Refresh**. Under it, a filter field with **Filter** (tags, protocol,
  status, pinned) and **Sort** (name, address, last connected, my
  order). Folders show as a tree with their colour and icon and, when the server
  monitors their hosts, online/total (`2/3`); a host's row shows its feature pills and
  the server's status dot. The host editor is full screen: the basics first (name,
  address, sign in, sudo password), then **More settings**, and **Test connection**
  (connects and signs in, asking nothing: a host key not trusted yet says so). The
  pencil on a folder's row opens the same editor for the folder.
- **Search** (the magnifier on Home) finds open sessions, hosts (by name, address, user
  or folder) and snippets (by name or commands) in what the switcher shows: a session
  shows, a host connects, a snippet opens Snippets on it.
- Home shows a status card for each signed-in server (0.4.9 or later): its version and
  uptime, the database check, the hosts it monitors for you (up and down), and failed
  sign-ins (a wrong password or two-factor code) in the last 24 hours. An admin sees
  every account's failed sign-ins; anyone else sees their own account's. The bell lists
  every alert of the monitored hosts, most urgent first.
- **Move to workspace...** and **Copy from Local** leave a host that is already in the
  target (same name and address) as it is, rather than adding a second copy marked
  "(imported)". Importing a file still asks what to do with such hosts.
- **Move to workspace...** on a host's or folder's menu moves it (a folder with
  everything in it) into another unlocked workspace, with its credentials and host
  keys, then deletes it here, so each host lives in one place. A credential it
  inherited from a folder that stays goes with it. A jump host and the hosts that
  connect through it move together. A server workspace's settings offer **Move**
  next to **Copy** from a Local workspace.
- A new host that is a machine you already have in another workspace (same address,
  port, user and route) says where it is before saving, with **Add anyway** (and
  **Open it** on the web page). Import SSH config marks such hosts "also in ..." and
  leaves them unticked. The comparison runs on this device; nothing about your
  hosts is sent anywhere for it.
- Mouse support for programs that ask for it (tmux, vim, htop, mc): clicks, drags and
  the wheel go to the program. Hold Shift to select text with OpnTerm instead. Programs
  may copy to the clipboard (OSC 52) but can never read it. On the web page, if the
  browser refuses such a copy (no user gesture, or not https), a **Copy** note keeps the
  text for you to click; Option-drag also selects on a Mac. Paste is **Ctrl+V**,
  Ctrl+Shift+V or Shift+Insert on Linux and Windows (Cmd+V on a Mac), so Ctrl+V no longer
  sends a literal ^V to the program there (on a Mac it still does); Linux desktop too.
- Optional plain-text session logs in `~/OpnTerm Logs/`
- **Fill sudo password** (per host or folder, SSH): when sudo asks for a password, the
  terminal offers the host's **Sudo password** if it has one (set in the host editor,
  for hosts that sign in with a key), else the password it signs in with. Press Enter
  to fill it, or Esc (or just start typing) to enter it yourself. Off by default; works
  inside tmux too. With the shared keyboard on, Enter fills every pane that asks, each
  with its own host's password. On the phone it shows as **Fill the sudo password** over the
  terminal. A session the server runs offers only the host's own sudo password.
- **A host's About** (desktop, web page and phone, synced): **tags** (type one and
  press Enter), a **colour** and an **icon** from a fixed set, **notes**, and **Listed
  under** another host (virtual machines under their hypervisor, say). The host list
  shows the icon (or a dot of the colour), tags after the address, and hosts listed
  under another one right under it. A folder can have a colour and an icon too.
  Searching the list matches tags; `#prod` or `tag:prod` matches tags only. Clicking a
  tag on a row searches for it.
- **Features** (in About): Terminal, Files, tmux, Tunnels, Services, Docker and Metrics,
  worked out from the host (SSH has Files and Metrics; Start in tmux turns tmux on; port
  forwards turn Tunnels on) until you set one. Services and Docker are off until you
  turn them on. On the phone each shows as a pill on the host's row that opens it
  (Metrics has none: it is in Tools), and Tools lists only the hosts with the tool on.
- **Snippets for some hosts** (#103): a snippet's **For hosts** limits it to the
  terminals of those hosts (empty: every host), on the desktop, the web page and the
  phone. On the phone, a host's editor lists its snippets and makes a new one for it.
- **Files open in** (a host's About; Files on the phone): the folder Files shows first
  on that host, e.g. `/var/log` or `~/logs`. Empty: the home folder. On the phone, Back
  returns to the folder before and leaves Files from the first one (the up arrow goes to
  the parent), and **⋮** > **Show hidden files** lists names starting with a dot.
- **Jump hosts:** after the first (Connect through), more can follow in order (up to
  three in all), each connecting through the one before.
- **One editor for hosts and folders** (desktop, web page and Android): the basics come
  first (name, address, sign in, sudo password); everything else is under **More
  settings**, with a search. A setting shows the value in force and where it comes from
  ("From folder Lab"), and one button puts back the folder's.
- **A folder's settings reach its hosts.** Save a sudo password, a login, a jump host or
  any other setting on the folder and every host in it uses it, unless the host has its
  own. The editor says how many hosts inside have their own, and **Use the folder's there
  too** makes them follow.
- **Several hosts at once:** pick hosts with Ctrl-click (⌘-click on a Mac), Shift-click or
  the tick boxes (Android: **⋮** > **Select hosts**) and choose **Edit**. The editor opens
  empty, and only what you change is saved, to every one of them.
- Five built-in skins: Default Dark and Default Light (or follow macOS) in the logo's
  iron, copper and patina, Classic (the original cyan look), Copper Circuit (gold
  traces, solder-pad lights and connector tabs on copper brown, an ammeter for traffic)
  and Cursed (blood drips, blackletter, a heartbeat status bar), plus font settings.
  Skins can be shared as `.opnskin` files (see [Customizing](CUSTOMIZING.md#make-a-skin))

**Colour themes and the look** (desktop, web page and phone)
- Ten colour themes besides the skins: Dracula, Catppuccin Mocha and Latte, Nord,
  Solarized Dark and Light, Tokyo Night, One Dark, Gruvbox Dark and Light. They recolour
  the interface and the terminal (its background, text, cursor, selection and 16 ANSI
  colours) with the default layout. Settings > Appearance shows each with a strip of
  its colours; their authors and licences are under About.
- **Match system** picks one skin or theme for light mode and one for dark mode.
- **Accent colour:** the theme's own, one of 12 swatches or any hex colour. Text on it
  turns black or white to stay readable.
- **Terminal theme:** the terminal can use another theme than the interface, and a host
  can have its own in its About (e.g. red for production).
- The look follows your account: with a server linked, the theme, the pair, the accent
  and the terminal theme are the same on every device; a change on one reaches the others
  with the next sync. "Keep this look on this computer" (in this browser, on this phone)
  opts a device out. After the first sync on a device, the account's look wins; an account
  without one takes that device's.
- Imported skins sync too, as their colours and words (`skin.toml` and `strings.toml`,
  without fonts or pictures), so the web page and the phone can show them. Deleting one
  stops syncing it; other devices keep their copy. On the phone and the web page skins
  bring their colours; their layouts are for the desktop.

**Highlighting**
- Output is coloured by device type: interfaces, up/down, IP and MAC addresses, VLANs,
  log messages, prompts, errors. Built-in profiles for Cisco IOS, Junos, Linux, macOS and
  Windows; a local shell tab on a Mac uses macOS when its prompt is not recognised.
- The profile is set per host or folder (Device type), or auto-detected from the first
  lines of the session; the status bar shows it ("Cisco IOS · auto-detected")
- Only text the device left uncoloured is changed, so `ls --color` and coloured prompts
  stay as they are, and full-screen programs (vim, htop, less) are never recoloured.
  Copied text, search and session logs are unchanged.
- Settings > Appearance & highlighting has an editor with a live preview: rules,
  patterns, colours, bold/italic/underline, whole-line rules, new profiles, import and
  export (see [Customizing](CUSTOMIZING.md#highlighting-profiles))

**Undoing an update** (from 0.7.2)
- **Desktop:** at the first start of another version, OpnTerm first copies its data
  (hosts, settings, highlighting profiles, skins) to `before-update/` in its data folder;
  the newest 3 copies stay. **Settings > General > Go back to X.Y.Z** installs that
  release again, checked against its signature like an update, and puts the copy back.
  The data from before going back is kept in `before-going-back/`. Updates are then no
  longer installed by themselves. The first version you can go back to is 0.7.2.
- **Server:** see [Upgrade, back up and restore](SERVER.md#upgrade-back-up-and-restore).
  The apps ask before they follow a server that was put back, and keep a copy first.
- **Android** has no way back: the system refuses an older version over a newer one.

**Network discovery**
- Each device gets a type and, when the scan can tell, the system it runs. A **Virtual
  machine** runs on another machine, whatever its system (Linux, Windows); a
  **Hypervisor** (Proxmox, VMware ESXi) is what runs them. Change a type that is wrong in
  the device's details.

**Nmap** (desktop)
- The **Nmap** icon in the bar on the left, or **Scan with nmap** in the right-click menu
  of a device in Discovery or in a host's menu, which fills in the target.
- **You install nmap yourself.** OpnTerm does not include it. When it is missing where a
  scan would run, nothing is run and the page shows the command that installs it there.
- **Run from** this computer or any SSH host of the open workspace. **Run** opens a new
  terminal and types the command, so you see nmap's own output. On a host that is a plain
  login shell, never its tmux or a session already running.
- **Library:** ten ready-made scans (one UDP or TCP port, the top 100 ports, all TCP
  ports, common UDP services, which devices are up, what system it is, TLS certificate and
  ciphers, SMBv1, the path). Picking one keeps the target.
- **Options** in plain words with their flags; **More options...** has the rest, and
  **Extra flags** takes any other. Choices that clash say so, and Run waits.
- **The command** can be edited by hand. It is then used as it stands until **Back to
  options**.
- **Save to library** keeps a scan without its target, on this computer only (not synced).
  Right-click it to rename or delete it.
- Some scans, all UDP ones among them, need admin rights: OpnTerm writes `sudo` in front,
  and sudo asks for your password in the terminal. On Windows they need Npcap, and OpnTerm
  may have to be started as administrator.
- **Reading the answer** explains open, closed, filtered and open|filtered.
- Only scan networks and devices you look after, or are allowed to.

**Host stats**
- An SSH terminal shows its host's CPU, memory and root disk ("CPU 12%  MEM 41%  Disk / 62%"):
  in the status bar on the desktop and the web page, under the host's name on the phone.
  A Mac shows only the disk (its Data volume, where the files are).
- Read every 3 seconds, only for the terminal in front, with one light read-only command on
  the terminal's own connection (no second sign-in), or through the server for a session the
  server runs. These reads don't count as using a server session, so it still ends when idle.
- A host without a Unix shell (a switch or router) shows none; after three failed reads in a
  row the terminal stops asking until it reconnects. Turn it off in Settings (Host stats).

**Dashboard**
- The Dashboard tab (View > Dashboard, ⌘0; Ctrl+Shift+0 on Linux) shows how your
  hosts are doing: hosts online, what needs attention (down, CPU at 90 % or more for 5 minutes,
  memory or a disk at 90 % or more, an unhealthy, restarting or failed container, a
  sign-in or host key problem),
  recent activity on this computer, and a host list with CPU, memory, disk, Docker and
  uptime. Disk is all of the host's filesystems together (for example "51 % of 100
  GiB"); Fullest disk is the single fullest one and where it is mounted ("57 % /var"),
  which is the one that warns when it passes 90 %. Filter it (⌘F), show only hosts that need attention, group by folder, sort,
  or switch to compact rows. Grouped, each group's header counts its hosts online, down
  and needing attention; Collapse all, Expand all and Start collapsed fold the groups
  (the web page groups by folder too). Double-click a host for a terminal; right-click for
  files, copying the address, editing it or turning its metrics off.
  The same machine in two workspaces (same address, port, user and route) is one
  row in All workspaces, marked "also in ...", counted once, and checked over one
  connection; each workspace on its own still lists its copy.
  A narrow window drops columns; the header's **+N** names them and each host's
  tooltip shows their values.
- On the server's web page the Dashboard is two cards (hosts, with how many are online
  and not checked, and how many need attention) and then a card per host (or a table
  that scrolls sideways, the host column pinned). A host that needs attention says why
  on its own card, and its dot in the sidebar turns orange. Hosts the server can't
  check yet say why; one with no saved login has a button to save it.
- Every host gets a quick up/down check (30 s by default). SSH hosts also run one
  read-only command every 60 s that reads CPU, memory, disks and Docker containers;
  it never uses sudo and changes nothing. Turn this off per host or folder (host
  editor > Advanced > Collect metrics), and set the intervals and how many hosts are
  checked at once in Settings > Dashboard.
- Background checks never ask anything: a host whose saved sign-in fails, or whose
  host key is unknown or changed, shows "Sign in needed" or "Host key changed", and
  OpnTerm stops trying it until its credentials change, so a wrong saved password
  can't lock the account.
- Metrics need a Linux host with a shell over SSH. A Mac or BSD host is shown as up/down
  only for now, and says so. Switches and routers whose SSH opens a
  vendor command line (or that refuse to run a command, time out, or need legacy SSH
  algorithms) are detected automatically after one sign-in and shown as up/down only:
  "Online" or "Down", no metrics, never in Needs attention. Hover the badge or name to
  see why. OpnTerm signs in to such a host again only every 30 minutes (also across
  restarts) or when its connection settings change. To skip even that one sign-in,
  turn Collect metrics off on their folder (host editor > Advanced).
- Status and metrics stay on this computer; nothing is sent to a server or synced.
  Offline, the Dashboard shows the last known values with their age.
- Settings > General > On start, open: Dashboard (the default), Local shell,
  **Where I left off** or Nothing. Where I left off brings back the tabs of the last
  time with their names, colors, order and splits (#147). Nothing connects by itself:
  each terminal waits with **Connect** and **Connect all**. A host's tools (Files,
  tmux, Docker) come back as its terminal; editors and quick connections do not. The
  list is encrypted with the vault and stays on this computer.

**Host metrics**
- Each SSH host that collects metrics has a metrics button (three bars) next to its
  terminal and files buttons in the sidebar (they show when you point at a host or
  select it, so names get the full width otherwise); "Open metrics" is also in the host's
  right-click menu and the Dashboard's row menu. It opens a Metrics tab for that host
  (one per host per window).
- The page shows: CPU (busy %, cores, load, the user/system/iowait/steal split and a
  bar per core), memory (used of total, available, cache, swap and the full
  breakdown), disk (pick a filesystem, `/` by default, with its use, total throughput
  and each physical disk's model, SSD/HDD, size, busy %, read/write and latency),
  network interfaces (address, up/down, receive and send rates), uptime, system
  information (hostname, OS, kernel, architecture, CPU model, virtualization) and the
  recent SSH logins, newest first, with who is still logged in. On a host with Docker,
  its containers: how many are up, then each with its state, the ones that need
  attention (unhealthy, restarting, exited with an error) first. Missing values show "—";
  a source the host does not let a normal user read says so.
- While the tab is in front, the figures refresh every 5 seconds over the same SSH
  connection the Dashboard keeps (no extra sign-in, nothing installed, no sudo).
  Hidden, closed, or with the window minimized, it stops; locking stops it too. The
  Refresh button reads at once. A failed read (a timeout, the host unreachable) is
  retried with a growing pause; a host that needs a sign-in is not tried again until
  its sign-in settings change or you unlock again.
- Each graph has LIVE (the last 10 minutes) and 1H / 6H / 24H / 7D. History is
  recorded on this computer while OpnTerm runs (from the Dashboard's checks and open
  Metrics tabs) and kept 7 days, thinned out with age. CPU in the history is the
  average over the whole time between two readings. Time the app was closed shows
  as a gap, unless the host is in a server workspace and the server monitors it
  (see [Monitoring](SERVER.md)): then the server's samples fill the holes, with CPU,
  memory and disk (no network or disk throughput). Where this computer has history,
  its own is shown.
- Offline or unreachable, the page shows the last stored figures with their age and
  the stored history. A host that gives no metrics (a switch, a refused command) or
  needs a sign-in shows why instead, and is not signed in to again.
- Metrics, history and logins stay on this computer: never synced, sent or logged.
  The server's samples are fetched for the page and kept in memory only.
- A host of a server workspace that this computer can't
  reach, such as a private address while you're away from home: when the server
  checked it in the last 10 minutes and found it up, the Dashboard and Metrics show the
  server's status and figures instead of Down, the row's tooltip says they come from
  the server, and no Down is logged. This needs the server to monitor the host
  (Collect metrics on, and monitoring on at the server).

**Command history** (#105, desktop and web page)
- Each saved host keeps a list of the commands typed in its terminals, newest first:
  the **History** tab beside Snippets (on the desktop also **History...** in the
  terminal's right-click menu). Search, **Clear**, Enter or double-click to run one
  again, **Type** to put it on the prompt to edit first; right-click for Run, Type,
  **Add to snippets** (the editor opens filled in), Copy and Delete. Select several
  with Shift or ⌘/Ctrl-click to make one snippet of them or delete them.
- A line is kept only once the host has echoed it, so nothing typed with echo off (a
  password prompt) is kept; neither are lines at a prompt asking for a password,
  passphrase or code, lines starting with a space, or anything typed in full-screen
  programs. Running a command again moves it to the top; at most 1000 per host.
- Kept on each device, encrypted in the vault, never synced. Settings > Terminal:
  **Keep command history** (on by default; off clears it) and **Clear all history**.

**Snippets**
- The Commands panel on the right (**Commands** in the tab row, ⌥⌘S, Ctrl+Alt+S on the
  web page, or View > Commands Panel) has three lists, **Snippets**, **Scripts** and **History**, and one
  search box over all three; while you search, each shows how many it found. Escape
  clears the search, then closes the panel.
- Right-click a snippet for **Pin to the top** (kept on this device), Edit and
  Delete. A script's **Run here…** opens Run a script with this
  terminal's host ticked.
- It stays out of the way (#123): with split panes it is closed until you open it, and
  the pin button in its header lets it float over the terminal instead of taking room
  from it; it then closes when you click outside it.
- Snippets are the commands you send often. With more than one
  terminal open, send to this pane, to the panes the **Shared keyboard** button is sharing
  with (**Shared (n)**, picked for you while the shared keyboard is on), or to all tabs; sending to
  several tabs asks first, and disconnected tabs are skipped and reported
  ("Sent to 2 of 3 tabs (1 disconnected)")
- `{name}` in a snippet asks for a value before sending (`int {port}`). Other braces,
  such as JSON, Junos `{ … }` blocks and `${VAR}`, are sent as written, and `{{port}}`
  sends the text `{port}`
- A snippet can be shown for one device type only; snippets are stored in the
  encrypted vault and included in whole-workspace exports
- **Folders** (#109): the snippet editor's **Folder** field (pick a folder in use or
  type a new name; empty: none). The panel lists snippets in no folder first, then a
  heading per folder with its count that closes and opens with a click. Folders are
  part of the snippet, so they sync and are the same on the desktop, the web page
  and the phone; a folder exists while a snippet is in it, and names match whatever
  their case
- **Send and save output** (#17), in a snippet's menu: sends it and saves what it
  prints to a file, one per tab when sent to several (a config backup of every switch
  at once). Choose the folder and a file name pattern with `{host}`, `{folder}` (the
  host's folders in OpnTerm), `{date}` and `{time}`; a `/` in the pattern makes
  folders, and an existing file is never replaced (`-2` is added). The folder and
  pattern are remembered per snippet on this computer. The output ends when the
  prompt comes back and the tab is quiet; Cisco IOS and Junos turn paging off first
  and answer `--More--`. **Save output by default** in the snippet's editor makes
  saving its main button. The web page saves each output as a download. **Save to**
  can pick a backup destination instead (#21, below)

**SSH**
- Password, private key, keyboard-interactive, and SSH agent sign-in
  (including the Bitwarden SSH agent)
- Known hosts with a clear warning if a server's key changes
- Legacy device support, off by default and switchable per host or per folder (see
  [legacy SSH support](legacy-ssh-support.md)): `diffie-hellman-group14-sha1`,
  `diffie-hellman-group1-sha1`, `ssh-rsa` (SHA-1), `ssh-dss`, `aes128-cbc`,
  `aes256-cbc`, `3des-cbc`, `hmac-sha1`
- **Port forwarding**: set forwards per host (host editor > Forwarding). A **local**
  forward (like `ssh -L`) makes a port on your computer reach a host and port as the
  server sees them, for example `localhost:5433` to `db.internal:5432`; a **SOCKS**
  forward (like `ssh -D`) is a SOCKS5 proxy, so a browser set to `localhost:1080`
  browses from the server's network, with names looked up by the server; a **remote**
  forward (like `ssh -R`) opens a port on the server whose connections come back to
  a host and port as your computer sees them, for example port 8080 on the server to
  `localhost:3000` here. Forwards start when the host's terminal tab connects and stop
  when it closes (closing asks first), riding the tab's own connection with no second
  sign-in. Local and SOCKS forwards listen on this computer only, and remote forwards
  on the server only, unless you allow other computers for a local or remote forward
  (a remote one also needs `GatewayPorts clientspecified` on the server). Remote
  forwards and forwards that allow other computers open your network to others, so
  each one asks once on this computer before it first starts (and again if it
  changes). The tab
  shows a mark while they run, and the status bar shows how many are running (click
  it for each forward's state and connections) and why one could not start, for
  example "port 8080 is already in use". A second tab to the same host leaves them
  to the first tab.
- **Tunnels**: run a host's forwards without a terminal tab (right-click the host >
  Start tunnels), or tick "Start as a tunnel when OpnTerm opens" in its Forwarding
  tab. A tunnel signs in on its own connection and reconnects by itself when that
  drops, waiting 1, 2, 5, 10, then 30 seconds between tries (at once when the
  computer wakes). It never asks anything when it reconnects: if signing in again
  would need a password or a host key check, or the server refuses, it stops and
  says why. The sidebar marks the host, and the status bar counts the tunnels
  whichever tab is open; click the count to stop, retry or restart them. Quitting
  with forwards or tunnels running asks first.
- **Jump hosts**: reach a host through another saved SSH host (a bastion, like
  `ProxyJump`): host editor > Advanced > Connect through. Set it on a folder and every
  host inside goes through it (a bastion inside that folder connects directly). A jump
  host can itself go through another, up to 3 hosts. Each host on the way signs in
  with its own credential and host key check, and any question names the host it is
  for. Terminal tabs, files, tmux sessions, port forwards, tunnels and "Test
  connection" all go through it, and so do Telnet hosts, so older switches behind an
  SSH bastion work. The status bar shows "SSH via bastion", and an error says which
  host on the way failed.
- **Proxy commands**: reach a host through a command run on your computer whose input
  and output carry the connection (like `ProxyCommand`), for example
  `cloudflared access ssh --hostname %h`: host editor > Advanced > Proxy command, or on
  a folder for every host inside. `%h` is the address, `%p` the port and `%r` the user
  name. A command runs only after you approve it on this computer, once, and again if
  it changes. A host that connects through a jump host does not use its own command;
  the first jump host uses its own. The status bar shows "SSH via proxy command".

**tmux**
- **Start in tmux**: turn it on for a host or a whole folder (host editor > Terminal, or
  folder settings) and every SSH tab attaches to its own tmux session on the server, or
  makes one (`opnterm-<host>`, then `opnterm-<host>-2` for a second tab). Programs keep
  running if the connection drops or you close the tab, and Reconnect, or opening the
  host again, brings you back to the same session, even if you renamed it in tmux.
- A server without tmux gets the normal shell and a one-line note. Highlighting keeps
  working inside tmux, and tmux's mouse mode is on for these sessions: the wheel
  scrolls tmux's history, clicks pick panes, and a drag selects and copies to the
  clipboard. Hold Shift to select with OpnTerm instead.

- **tmux sessions**: an SSH host's tmux button (two panes, next to **>_** and the folder
  when you point at the host), right-click and tmux sessions, or Shell > tmux Sessions
  opens a tab that lists every session, window and pane on the server, with a
  live preview of the selected pane. Create, rename, split and kill sessions, windows
  and panes, and **Attach** opens a terminal tab in that session at the window and pane
  you picked.
  For a host that runs on the server, the list and its commands
  run there too, so a host only the server can reach works; if the server can't run
  it, OpnTerm connects itself and says why (the server must be 0.4.10 or later).
- On Android, a host's **Start in tmux** switch (host editor) and **tmux sessions** on
  its long-press menu work as on the web page: the list of the host's sessions with
  Connect, Rename and End and New session, shown first when sessions are running.
  For a host that runs on the server, the list runs there too, as on the desktop.
- On the server's web page, an SSH host's tmux button (⧉, next to **>_** and the
  folder; or tmux sessions on its menu) opens a tab listing the host's tmux sessions,
  with **Connect**, **Rename** and **End** for each and **New session**. With Start in
  tmux on, opening a host that already runs tmux sessions shows that list first: pick
  a session to attach to it, or start a new one. GNU screen isn't supported yet.

- **Paste images** (Settings > Terminal; on by default): paste an image (a screenshot,
  a copied image) into an SSH terminal, or drop image files on it, and OpnTerm copies it
  to the host over SFTP, in `~/.cache/opnterm/paste` (or the folder you set), and types
  its path at the cursor, for tools such as Claude Code that take an image path. Several
  images: all their paths, separated by spaces. It goes the way the terminal does
  (directly, through the server or a WireGuard network), and images pasted more than a
  week ago are deleted at the next paste. Text pastes as before. PNG, JPEG, GIF and
  WebP; Telnet tabs say it needs SSH. On the web page it works with Ctrl+V, the menu's
  Paste and drag and drop; on Android with Paste on the long-press menu, the **Image**
  key (the clipboard's image, else one picked from the phone) and Share > OpnTerm
  (pick the host). The phone's switch is Paste images in Settings.

**Services** (systemd, #107)
- Turn on **Services** in an SSH host's About (Features). The host then gets a Services
  button (◎, next to **>_** and the folder), a Services item on its right-click menu,
  and Shell > Services opens it for the active tab's host. The web page has the same
  button and menu item; on the phone it is a pill on the host's row, an item on its
  long-press menu, and **Tools > Services**.
- The list shows every service with its state and whether it starts at boot: failed
  ones first, then by name, with **All**, **Running**, **Failed** and **Enabled** and a
  search. The star pins a service to the top for that host (pins sync with the host).
- **Start**, **Stop**, **Restart**, **Reload**, **Enable at boot** and **Disable at
  boot**; Stop and Disable ask first. They run as root: directly when you sign in as
  root, otherwise through sudo with the host's **Sudo password** (About), given to sudo
  on its input and never on a command line. Without one, it says the password is needed
  (or works when the user may use sudo without one).
- **Status**: state, boot setting, active since, main PID, memory, CPU time, restarts
  and the unit file's path. **Logs**: the last 100 to 1000 lines of `journalctl -u`,
  **Follow live** (new lines every 2 seconds), a time range (`2026-12-08 10:00`, `-1h`,
  `today`) and a search. When the user may not read the whole system journal, the log
  is read through sudo with the host's sudo password. **Unit file** shows `systemctl
  cat`, read only.
- It runs over SSH with nothing installed on the host, from the device, or from the
  server for a host of a server workspace (the sudo password then passes through the
  server, which does not keep it). A host without systemd says so.

**Docker** (#106)
- Turn on **Docker** in an SSH host's About (Features). The host then gets a Docker
  button (▦), a Docker item on its right-click menu, and Shell > Docker opens it for
  the active tab's host. The web page has the same button and menu item; on the phone
  it is a pill on the host's row, an item on its long-press menu, and **Tools > Docker**.
- **Containers**: name, image, state (running, healthy, unhealthy, restarting, paused,
  exited with its code), uptime, ports, CPU and memory, grouped by Compose project,
  with **All**, **Running**, **Stopped** and **Problems** and a search. Unhealthy,
  restarting, dead and failed containers are marked.
- A container's **Start**, **Stop**, **Restart**, **Pause**, **Unpause** and
  **Remove** (asks first). A project's **Up**, **Down** (asks first), **Restart** and
  **Pull**, run with `docker compose` in the project's folder with its files.
- **Logs**: the last 100 to 1000 lines, **Follow live** (new lines every 2 seconds),
  **Timestamps** on or off, a search, and **Download** (Share on the phone). **Stats**:
  CPU, memory, network and block I/O and processes, every 2 seconds. **Inspect**:
  image, command, restart policy and restarts, environment (values hidden until
  clicked), mounts, networks and labels. **Shell** opens a terminal tab running
  `docker exec -it` with bash, or sh when the container has no bash.
- **Images**, **Volumes** and **Networks**: each with its size (images and volumes)
  and the containers that use it; unused ones are marked, and **Prune unused** removes
  them (asks first).
- It runs over SSH with the `docker` command, from the device, or from the server
  for a host of a server workspace. A user who may not use Docker is told so; with the
  host's **Sudo password** saved, it runs `docker` through sudo instead (the password
  is given to sudo on its input; in Shell, sudo asks for it in the terminal). A host
  without Docker says so.

**Script library** (#18)
- Keep your own `.sh`, `.ps1`, `.py` and `.rhai` scripts in a workspace. On the
  desktop, View > Scripts, the command palette or **Open Scripts page** in the
  Commands panel opens the Scripts tab; on the web page, the palette or **Script
  library…** under the snippets; on the phone, **Tools > Scripts**.
- **Import…** takes one or more files (or drop them on the tab or the page), **New**
  starts from a short template. Each script has a name, a description, a kind (Shell,
  Bash, PowerShell, Python or Rhai, found from the file's extension, else its `#!`
  line) and **Show for** (a device type, as for snippets).
- The editor colours comments, strings, keywords, variables, numbers and parameters.
  **Save**, **Revert**, **Duplicate**, **Export…** and **Delete** (asks first).
- **Parameters** are listed: `# @param name What it is` lines at the top of the file
  (`// @param` in Rhai), and `{name}` in shell and PowerShell scripts (not `${VAR}`).
  `# @description` fills in the description on import.
- **Export** gives back the file as it was imported, byte for byte: UTF-8, UTF-8 with
  a byte order mark, or UTF-16, and its own line ends (an edited CRLF file is saved
  with CRLF).
- Scripts are kept encrypted in the workspace's vault, sync with server workspaces,
  and go in workspace exports and backups. A script may be up to 128 KiB. Host
  scripts run with the rights of the user OpnTerm signs in as.

**Running scripts on hosts** (#19)
- **Run on…** in the Scripts tab (the Scripts page, the phone's script editor), or
  **Run script…** in a host's or folder's menu on the desktop: pick the script, check
  the hosts (by folder; a folder's box checks all its hosts), fill in its parameters
  and choose how many hosts run at once (4 by default, up to 32). **Run** starts it and
  shows it in **Runs** (View > Runs on the desktop, the palette on the web page,
  **Tools > Run history** on the phone).
- **Host scripts** (Shell, Bash, PowerShell, Python) run on SSH hosts: the script is
  copied over SFTP to a hidden file in the home folder, run with its interpreter
  (`sh`, `bash`, `pwsh` or `powershell`, `python3`) and removed when it ends.
  Parameters are passed as environment variables, `{name}` in the text is filled in,
  and PowerShell gets them as `-name value`. **Run with sudo** runs it as root with
  the host's saved sudo password, or one typed for the hosts without one (sent to sudo
  on its input, never on the command line). Windows hosts (OpenSSH) run PowerShell and
  Python scripts.
- **Device scripts** (Rhai) run on SSH and Telnet hosts, switches and routers
  included: `send("show running-config")` types a command into a terminal session and
  returns its output once the prompt is back (pages are turned, a changed prompt such
  as `(config)#` is followed); `write_file(name, text)` saves a file; `print` adds to
  the log; `host.name`, `host.address` and `params.<name>` are there. `enable()` goes
  to the switch's privileged mode with the host's saved sudo password, and `config()`
  returns its whole config by its device type, without pages and lines that change
  each time (#161). Rhai here has
  functions (`fn`) but no closures, `import` or clock, and its integers are 64-bit.
  The files go in
  `~/OpnTerm Runs/<script> <date>/` on the desktop, are offered as downloads on the
  web page (while it is open) and kept on the phone until the run is deleted.
- Each host's output shows as it comes, with its state (Queued, Running, Done,
  Failed, Cancelled), exit status and time. **Cancel** stops every host: queued hosts
  don't start; on a running host the script's processes are stopped and its file
  removed. **Run again…** opens the form with the same script and hosts.
- Runs sign in with saved credentials only and refuse a host key not trusted yet
  (connect once to trust it); the web page asks as for a terminal.
- The last 100 runs and their output (64 KiB a host) are kept on the device that ran
  them: `run-history.json` in the data folder on the desktop and the phone, sealed
  with the account key in the browser. Runs on hosts of a server workspace also go to
  the account's run history (#108, below).

**Save switch configs** (#161)
- **Save config** in a switch's menu, or **Save configs…** in a folder's for every
  switch in it and in the folders inside, reads each one's running config and saves it
  where you chose (desktop and web page). It runs like any script, so **Runs** shows
  each switch's result, and **Run again** saves them again. The first time, it leads
  you to the setting below.
- **Save configs to** in a host's or a folder's settings, under Terminal: a backup
  destination, a folder in it and a file name, such as `Switch Configs/ATS` and
  `{host} {date}.cfg` (`{host}`, `{folder}`, `{date}`, `{time}`; the example under it
  shows the result). Set on a folder, it works for every switch in it.
- A switch that needs an **enable password** uses the host's or the folder's **Sudo
  password**.
- A config that is the same as the last one saved is not saved again: the run says
  "Unchanged since" and when. Times and counters that change on every read are left
  out of the file.
- Works for **Cisco IOS** and **UniFi EdgeSwitch**. A folder saves the hosts whose
  **Device type** is set to one of those, on the host or on a folder; on a single host
  it works with Auto-detect too. A config that comes back incomplete, or as an error,
  is never saved.
- The config and the passwords are not shown in the run and not kept in its history.
  The files themselves are plain text and hold password hashes and community names, so
  keep them somewhere private.
- The web page saves to SFTP destinations; for a share or a folder on a computer it
  offers each config as a download.

**Backup destinations** (#21)
- A place that **Send and save output** and **Runs** save files to (on the phone,
  Runs): an **SMB share**
  (a NAS or a Windows share, signed in with a saved credential or as a guest), a
  folder on a host over **SFTP** (one of your SSH hosts, signed in as it is), or a
  **folder on this computer or phone**. Set them up in Settings > **Backup
  destinations** (desktop and web page) or **Tools > Backup destinations** (phone);
  **Test** connects without writing anything. Pasting `smb://nas/share/folder` fills
  in the server, share and folder.
- SMB and SFTP destinations are kept in the workspace's vault and sync to its other
  devices; a folder destination stays on the device it was made on.
- The file name is a pattern, `{job}/{host}/{date}_{time}-{file}` by default: `{job}`
  is the snippet or script, `{file}` the file's name (`output.txt` for a snippet's or
  a host script's output), and `{host}`, `{folder}`, `{date}`, `{time}` as above. A
  `/` makes folders, which are created as needed.
- **Keeps**: every copy, the last N (of each job and host), or N days; older copies
  made by the destination are removed after a save. **Only save when it changed**
  skips a copy that is the same as the newest one, so a nightly config backup only
  grows when the config does.
- A file is written under a temporary name and renamed when complete, so a copy that
  is cut short never replaces a good one; a full disk, a wrong password or a missing
  share is reported in a plain sentence.
- In **Runs**, a device script's files, or a host script's output when it exits 0,
  go to the destination instead of this device (**Save files to**, **Save each
  host's output to**). A host fails if its files could not be saved.
- The web page saves only to SFTP destinations, through your server like a terminal:
  a browser cannot reach an SMB share or a folder. It lists and edits SMB ones, and
  for those it offers downloads instead.
- SMB connects straight to the server (your LAN, or the computer's own VPN), not yet
  through OpnTerm's WireGuard networks or jump hosts.

**Run history** (#108)
- **Run history** (where **Runs** was) lists what was done on your hosts, newest
  first: scripts, snippets (typed into terminals, or sent with **Send and save
  output**), Docker and Services actions, port forwards and host tunnels (one entry,
  Running until they stop) and the server's tunnels for a host. Each entry has its
  hosts, how each ended, how long it took, its output and the device it ran on.
- Runs on hosts of a server workspace go to that account's history, so every device
  signed in to the account sees them. Each entry is encrypted on the device with the
  account's key before it is sent: the server stores sealed entries with only a start
  time and a size, and can't tell what ran, where, or on which device. Runs on hosts of
  a Local workspace stay on the device.
- Scheduled snippets (server sessions) show among them, as the server keeps them
  (7 days, 20 runs a schedule); their output is in the schedule's run list.
- Filter by host, device and kind, show **Failed only**, and search titles, hosts,
  errors and output. Filters and search run on the device over the runs it has
  loaded (the screen says how many); **Load more** reads older ones from the server.
- **Run again**: a script opens the Run form with the same script and hosts; a
  snippet is sent to its hosts again (its values asked first); a Docker or Services
  action, a tunnel or a server tunnel change asks first, then does the same again; a
  scheduled run runs its schedule now. Port forwards started on a computer run again
  only from a computer, and the web page can't start port forwards. It is greyed out, with the reason, when the
  script, snippet or hosts no longer exist. Passwords are never kept in an entry.
- **Delete** removes one entry, **Clear run history** (it asks first) all of them,
  here and on the server, so the account's other devices drop them too.
- The server keeps an account's runs for 90 days, which an admin can change from 1
  to 365 (the server's web page, Admin; **Manage server…** opens it from the desktop);
  lowering it deletes older runs at once. An account keeps at most 50 MB and 20 000
  runs on the server, the oldest going first, and an entry at most 256 KiB (long
  output is cut from the start). The desktop and the phone keep the last 500 runs (20 MB) for offline use;
  the web page keeps what it loaded while it is open. Runs made while offline are
  sent when the server is back; a server older than 0.5.0 keeps none, and the runs
  stay on the device.

**Notifications and push with ntfy** (#111)
- The server tells you about: hosts it monitors itself needing attention and
  getting back to normal, a scheduled snippet that failed, a new sign-in to your
  account (with the device's name), two-factor turned on or off (or reset by an
  admin), passkeys and vault unlocks added or removed, and a changed master password.
  Approval requests and results (#110) come the same way.
- **Web page:** a bell in the sidebar with the unread count opens **Notifications**;
  a notice opens its host, Run history or your account. **Desktop:** new notices show
  as system notifications while the app runs (Settings > General, **Show
  notifications from the server**, on by default). **Phone:** Settings >
  **Notifications** lists them, and they show as notifications while the app runs.
  Each device keeps the last 200; the server keeps them 30 days.
- **Push with ntfy** (off by default) sends them to your phone when OpnTerm is closed,
  through [ntfy](https://ntfy.sh) or your own ntfy server, with no Google services.
  An admin turns it on in Admin > **Push notifications** on the server's web page:
  the ntfy server (`https://ntfy.sh` by default) and, for a protected one, an access
  token or a user name and password (kept encrypted, never shown again). **Send
  test** checks it.
- Each person sets their own in Settings > **Notifications** (web page and phone) or
  under **Notifications on your phone** in the server workspace's settings (desktop):
  - **Topic:** a long random one is made for you, since anyone who knows a topic can
    read it; **Make a new topic** replaces it, **Copy** copies it.
  - **Subscribe in the ntfy app** (phone) opens the ntfy app on your topic; elsewhere,
    subscribe to the address shown.
  - Which kinds are pushed (all but "Hosts back to normal" at first), and **Only say
    that something needs attention**, which pushes just "Something needs your
    attention in OpnTerm" (for a public ntfy server).
  - **Send test notification** says whether it got through, and if not, why.
- **Receive in OpnTerm (UnifiedPush)** on the phone: with the ntfy app installed as
  the distributor, notifications arrive in OpnTerm itself and a tap opens the right
  screen. The ntfy app's default server must be the one your OpnTerm server uses.
- A push carries a short title and the host's address (your devices show their own
  name for the host), never output, commands or passwords. Each is sent once; if ntfy
  is down it is not sent again, but it stays in the list.

**Approvals** (#110)
- **Rules** hold actions until someone says yes, for example restarting a service on
  a host tagged `prod`. They need a server account. A rule says:
  - **What it holds:** running a snippet or script, Docker actions, Service actions,
    starting a tunnel, scheduled snippets, opening a terminal, opening Files; all of
    those, or only the risky ones (stop, restart, remove, disable and the like).
  - **Which hosts:** all of them, or hosts with a tag. Personal rules can also name a
    folder or a workspace.
  - **Who it applies to:** everyone, or chosen people.
  - **Who may approve:** the admins and/or chosen people, how many approvals are
    needed, whether the person who asked may approve their own, and whether an
    approval must come from **another device** (run from the computer, approve on the
    phone).
  - **How long a request waits** before it expires (up to a week).
- **Server rules** are set by admins and apply to everyone they name. Anyone can add
  **personal rules** for themselves, approved by themselves from another device or by
  the admins. Rules can be turned off and put in order. Changes are listed in Admin >
  Activity > **Approval rules** on the web page.
- **Where:** the Server page on the desktop (with a count on the Server tab), the
  server page on the web page (with a count on the Server button), and Tools >
  **Approvals** on the phone, with a **Waiting for approval** card on Home. Rules are
  edited on the desktop and the web page; the phone lists them and can turn your own
  off or delete them.
- **Asking:** an action a rule holds doesn't run. The app shows **Waiting for
  approval** with Cancel, and runs it once when it is approved (then says how it
  went). Denied or expired requests say why, and nothing runs. Sending to several
  hosts waits until every held host is approved.
- **Approving:** each request shows what exactly would run (the action, the host, a
  snippet's or script's full text), who asked, from which device and when, which rule
  held it, the approvals so far and when it expires. **Approve** or **Deny**, with an
  optional reason. Approvers get a notification (with push, see above); on the phone
  it has Approve and Deny buttons, which ask to unlock first.
- An approval is good for as long as the rule's wait; unused, it expires.
- **Keys:** requests are sealed to each approver's key. Approvals > **Keys** shows your
  own key's fingerprint and those of the people who approve your requests; compare
  them with their owners and mark them **Compared**. Each device keeps the first key it
  sees for each person, and if the server later shows another one, nothing is sent
  until you compare and **Trust the new key**.
- **On the server:** scheduled snippets, server tunnels and server sessions
  are held by the server itself. A scheduled run waits for approval each time;
  if the snippet or its host is changed after it was approved, it doesn't run.
- Every request shows in **Run history**, with who approved or denied it and from
  which device.
- Empty state: "Nothing is waiting. Actions a rule holds for approval show up here."

**Telnet**
- Plain Telnet for switches, routers and other gear that still needs it

**SSH keys on Android**
- In a host's editor, **SSH key** instead of Password: **Make a key** (Ed25519) and
  **Copy public key** to add it to the host's `~/.ssh/authorized_keys`, or bring your own
  with **Import file** or **Paste** (OpenSSH, PEM or PKCS#8, with its passphrase). The
  key is kept in your vault with the host, and syncs like its password. Editing the host
  keeps its key (one made on the desktop or the web too) unless you choose Password.
- **Hosts of a server workspace** go through the server (desktop, web page and
  Android): the session runs on the server, which keeps it
  going while the phone sleeps or changes network, and connecting again (Reconnect)
  attaches to it. **When the shell exits** and **When the connection drops** work as for
  any other host. When the server can't
  run it (it is out of reach, or a password is asked every time), the phone connects itself
  and says why.
- **Closing a tab that runs on the server** (desktop, web page and Android): Settings >
  Terminal > **When I close a server tab** is **End the session** (the default),
  **Keep it running** (to attach to again; it counts toward your sessions on the
  server) or **Ask each time** (with **Don't ask again**). Quitting the app (Android:
  **Disconnect all**), closing the web page or signing out there does the same, except
  that Ask keeps them then. A session that runs tmux (Start in tmux) keeps running and
  the app says so, with **End it**. A tab's right-click menu (Android: the terminal's
  menu) has **Close and end session** and **Close, keep running**.
- **Opening a host that has a session on the server nobody is attached to** (desktop,
  web page and Android) offers it first: "Media Server has a session running since
  14:02", **Attach** or **Start a new one**, so kept sessions don't pile up.
- **At the session limit** (desktop, web page and Android), a tab for a host that runs on
  the server doesn't connect from the device instead: its banner says "You have 5 of 5
  sessions running on the server" and lists them (host, Detached or how many devices are
  attached, when it started) with **End** for each and **End all detached**; ending
  connects the tab. **Connect from this device** connects without the server this once.
  Files and the tmux list still connect from the device at the limit.
- **Jump host** in a host's editor on Android: connect through another SSH host of the
  same workspace (which can have its own jump host), as on the desktop.

**Files (SFTP)**
- Every SSH host in the sidebar has a **>_** button (terminal) and a folder button
  (files). The Files tab is a file manager for the server: a folder tree, Back /
  Forward / Up, a clickable path (or type one), search, sort by name, size or date,
  a grid of icons or a list (links show where they point), and a right-click menu.
  Select several items by dragging a box around them, with ⌘-click or Shift-click
  (Ctrl-click on Linux and Windows), or with Ctrl+A, then right-click to act on all of
  them. Drag
  files or folders from Finder onto the server pane, or onto a folder in it, to upload
  them. Upload and download files or whole folders with progress, new folder or file,
  rename, delete (with a confirmation), hidden files. Upload picks files with the
  Mac's open panel (on Linux and Windows, whose panels cannot offer both, **Upload**
  picks files and **Upload folder** picks folders) and Download saves to Downloads; tick **Show this Mac** for a
  side-by-side view with your Mac's folders (remembered).
- **Compress and Extract** on the server side, on the desktop, the web page and the
  phone (right-click, or long-press on the phone): **Compress...** packs the selected
  items into a .zip or .tar.gz; on an archive,
  **Extract here** or **Extract to "<name>"** unpacks .zip, .tar, .tar.gz, .tar.bz2,
  .tar.xz, .gz, and .7z or .rar when the host has 7z or unrar. They use the host's own
  tools (tar, gzip, zip, unzip, 7z, unrar) and never overwrite: an existing archive or
  folder is refused, and extracting keeps files already there. A missing tool is
  named. Server-session hosts work too.
- **On Android**, **Files** is on the terminal's menu, and under **Tools** (pick a host;
  it connects first when no session is open). It signs in like the terminal (a password asked every time comes up
  here too). Tap a folder to open it and a file to save it on the phone; long-press for
  Rename and Delete; **Upload** copies a file from the phone into the folder shown, and
  **New folder** makes one. Copies show their progress and can be cancelled.
- **Edit files in OpnTerm** (desktop and web page): double-click a server file, or select it and press
  **Edit**, to open it in an editor tab. The tab moves, splits and sits beside a terminal
  like any other. It has line numbers, colours for scripts and config files, undo and
  redo, find (⌘F, ⌘G; Ctrl on Windows and Linux) and an indent that follows the file; ⌘S
  saves. The file keeps its owner, permissions, encoding and line ends. If someone
  changed it on the host since you opened it, OpnTerm asks before replacing their change.
  Closing the tab, quitting or restarting for an update asks first when changes are not
  saved. A file only root may read or change is opened and saved with sudo, using the
  host's saved sudo password (About), or none if sudo asks for none. Files over 5 MB,
  files that are not text and lines over 20,000 characters are not edited here: OpnTerm
  offers to open them in another app (desktop) or download them. On the web page,
  refreshing or leaving also asks first, and the files that were open are offered again.
- **Open in another app** (desktop): right-click a server file to open it in its app on your
  computer instead. Every save uploads it back to the server, with the same question when
  someone else changed it. The copy lives in a private temporary folder and is removed
  when you stop editing or close the tab.
- **Open files here**: in an SSH terminal, right-click (or ⇧⌘O) to open the Files
  tab at the folder the shell is in, for example after `cd /opt/stacks/app`. It reads
  the folder from the shell's OSC 7 report, the window title (set by Ubuntu's and
  Debian's default prompt), or the prompt itself.

**Organising hosts**
- Sidebar with folders and folders inside folders, drag and drop reordering, and A-Z
  sorting. Drag its right edge to make it wider (hover a host for its full name), or
  hide it with ⌘B (Ctrl+Shift+B on Linux) or the button in the title bar. Create a folder with the **+** next to the workspace name, by right-clicking
  the sidebar (or a folder, to nest one inside it), or from the Folder list in the host
  editor. A click anywhere on a folder opens or closes it
- **Host defaults** (Settings > Host defaults): set once what every host in the workspace
  starts with, or pick a **device type** (Cisco IOS, Linux, Windows and so on) to give the
  hosts of that type their own: sign-in, terminal, connection, monitoring and more. A host
  gets them through its **Device type**, whether it was there already or is added later;
  an auto-detected type does not count. The nearest value wins: the host's own, its
  folder's, its device type's, then every host's.
- **New host** (desktop): ⌘N, or Ctrl+Shift+H on Linux and Windows. An address typed or
  pasted as `user@host:port` or `ssh://…` fills in the user and port too, and a host without
  a name takes its address. **Save and connect** (⌘↩) opens it right away, ⌘S saves, and
  closing with unsaved changes asks first. A credential made from **Credentials…** in the
  editor is chosen for the host
- In the host list, F2 renames and Delete deletes the selected host or folder (it asks
  first). With several hosts selected, right-click to edit, move or delete them together
- Saved credentials, and folder defaults that hosts inherit (credential, terminal
  options, legacy SSH). The host editor shows where each value comes from.
- Import and export of hosts, folders and whole workspaces as `.opnterm` files, and a
  full backup of the app (`.opnbackup`) to restore on a new computer
- **Scan network**: find devices on a subnet (picked from your Mac's networks, or
  typed as `192.168.1.0/24` or `10.0.9.10-50`) and add the ones you tick as hosts.
  It works in two steps: first every address is pinged and tried on a few ports (SSH, web,
  RDP and some others) to see what is there; then only the devices that answer are tried on
  the rest of the ports and asked for their web page and, for Windows computers, their
  name, domain and version (no login is tried). On Windows, ping needs no administrator
  rights (it uses `IcmpSendEcho2`). Remote Desktop open on its own does not make a
  device a Windows PC. It also looks up names,
  suggests SSH or Telnet, and marks devices you already have. Right-click a folder,
  or Shell > Scan Network for Hosts. "Ports to check" picks the TCP ports tried
  (Everything useful, or your own list; hover one to see its ports; 1-65535 is every port, for a few addresses). Tick devices and "Add N hosts" puts them in a folder, each once. Each scan
  starts with an empty table unless "Keep earlier results" is on, and Clear empties
  it without forgetting remembered networks or your names, types and notes.
  MAC addresses and manufacturers come from this computer's neighbour table on its own
  subnets. Across a router (#54) they come from the device's own SNMP, a router's ARP
  table read over SNMP (routers found by the scan, and this computer's gateway), NetBIOS
  (Windows PCs, Samba), a UPnP `<macAddress>`, a UPnP `<serialNumber>` that is a MAC, or one
  a device announces over Bonjour (a HomeKit `id=` last: it is often not the real address),
  in that order of trust; the details pane says which. The SNMP lookups need "Ask SNMP
  devices", and nothing more is sent without it.
- On macOS, Open in browser, terminal links and "View release" open the page where
  the browser already is, without bringing all its windows over OpnTerm. Settings >
  General > "Bring the browser to the front when opening links" restores the old
  behaviour.
- **Import SSH config**: add the hosts from your `~/.ssh/config` (right-click a folder,
  or Shell > Import SSH Config). It reads `HostName`, `Port`, `User` and
  `IdentityFile`, follows `Include`, and applies `Host *` defaults the way `ssh` does.
  A key without a passphrase is copied into the encrypted vault; a key with one is
  used through the SSH agent (load it with `ssh-add`); hosts with no key ask for the
  password. Hosts you already have start unticked. `Match` blocks are skipped.
  `ProxyJump` becomes "Connect through" when the jump host is in the same file or
  already saved; a line with several jump hosts is added as a direct connection with a
  note. `ProxyCommand` becomes the host's proxy command (asked about before it first
  runs). `LocalForward`, `DynamicForward` and `RemoteForward` become the host's
  forwards (never started by importing); ones OpnTerm cannot run, such as Unix sockets
  or a remote SOCKS forward, are listed in a note.

RDP and VNC show up in the host editor as "Coming in a later release".

## Serial consoles

For the console port of a switch, router or firewall, with a USB console cable, in the
desktop app on Mac, Windows and Linux. The web page and the phone list a serial host but
do not open it: the port is on your computer.

- **Plug in the cable** and a card asks what to do: open a console at 9600, change the
  settings and save it as a host, or ignore it. **Always open this adapter
  automatically** skips the card for that cable from then on. Settings > Terminal chooses
  between asking, opening and doing nothing for the others. A cable that was already
  plugged in when OpnTerm started gets no card.
- **Without the card:** Shell > **Open Serial Console…** (also in the command palette)
  lists the ports of this computer and lets you pick the speed.
- **Save it as a host** with the protocol **Serial**: any USB adapter, one exact adapter
  (it is found again on another USB port when the cable has a serial number of its own),
  or a port by name. Speed (9600 to 115200, or any other), data bits, parity, stop bits,
  flow control, what Enter sends and "Show what I type" are set there. A folder or Host
  defaults can set them for all hosts inside.
- **While it is open**, the bar over the terminal shows the port and the line, with **Send
  Break** (password recovery on Cisco devices), a speed to change without closing, and
  **Close port** to let another program use it. Unplug the cable and the tab stays; plug
  it back in and it opens again.
- **Pasting** goes out in small pieces with a short pause after each line, so a switch
  does not lose characters.
- **Not found?** Most cables (FTDI, Silicon Labs, WCH) work without anything to install.
  If the list stays empty, the cable may need its maker's driver; some Prolific PL2303
  cables do. **"This account may not use serial ports" on Linux:** add yourself to the group that owns the port,
  then sign out and in: `sudo usermod -aG dialout $USER` (Debian, Ubuntu, Fedora) or
  `sudo usermod -aG uucp $USER` (Arch).

## Networks

Reach the hosts at home or at work from anywhere, through the WireGuard server you
already run on that network (OPNsense, pfSense, UniFi, MikroTik, GL.iNet, a `wg-easy`
container, a Linux box with `wg-quick`). WireGuard runs inside OpnTerm itself: no
system VPN, no admin rights, nothing else to install, and only OpnTerm's own
connections go through the tunnel. Your browser, other apps and DNS are not affected,
and two networks with the same addresses (Home and Work both on 192.168.1.0/24) work
side by side. See [Set up a WireGuard network](WIREGUARD.md) for the router side.

- **Add a network** in Settings > Networks (on Android: **Tools** > **Networks**). **Import .conf**
  takes the file your router gives you, or its text pasted in; on Android you can also
  scan the router's QR code with the camera. OpnTerm shows the endpoint, what the
  network reaches and any lines it does not use (`PostUp`, `Table` and the like are
  listed, never run) before you add it. **Create new** takes the router's address and
  port, its public key, this device's address in the tunnel, what the network reaches
  and, optionally, its DNS servers.
- **Keys stay on the device.** A private key in an imported file is used on this
  device only. Without one, OpnTerm makes a key for this device and shows **Add this
  device to your router**: the device's public key, its address and the `[Peer]` block
  to paste on the router, with a Copy button and a QR code for router apps that scan.
  Networks sync to your other devices in a server workspace, but keys never do: the
  first time another device opens Settings > Networks it makes its own key and asks
  for the address the router gives it (each device needs its own).
- **Choose a network per host or folder**: host editor > Advanced > Network, or a
  folder's settings, and inherited like other settings. The workspace default is at
  the top of Settings > Networks. The editor says what the setting does for that host.
  With a jump host, the network carries the connection to the first jump host. A proxy
  command makes the connection itself, and for a session on the server, the server
  connects by itself, so the network is not used then (the editor says so).
- **Use this network: Only when away** (the default) tries the host directly first and
  goes through the network only when that fails, so at home nothing goes through
  WireGuard and away it happens by itself. The direct try counts only for SSH hosts
  whose host key is already saved, and only when the machine that answers has that
  key, checked before anything is signed in to. So a different machine at the same
  address on someone else's network is never used and never sees a password. Hosts
  never connected to, and Telnet hosts, always go through the network. The result is
  remembered until the computer's network changes. **Always** sends every connection
  through the network.
- **On demand:** a network starts with the first connection that needs it and stops
  after 5 minutes with nothing open through it. After a Wi-Fi change or waking from
  sleep it handshakes again by itself. Host names are looked up through the network's
  DNS servers when it has them, so `nas.lan` never goes to the local network's
  resolver.
- **Status:** each network shows whether it is up, its last handshake and its traffic,
  with Stop. **Test** checks this device's key, the handshake with the router and, if
  you pick one, a connection to a host through the network, and says which step
  failed (for example "No handshake ... check that this device's public key is on the
  router"). The status bar shows the networks that are up and their traffic ("Home
  (WG) ↓ 2.5 MB ↑ 900 bytes"; click it for Settings > Networks; on Android it is on
  Home), and the connection
  line says how a tab connected ("SSH via Home (WireGuard)" or "SSH direct").
- **Delete** a network and the hosts set to it connect directly until you choose
  another; this device's key is deleted, so remove its peer from your router too.
- SSH, Telnet, files, tmux, port forwards, tunnels and the Dashboard's checks all go
  through the network. The OpnTerm server is never on the WireGuard path: it only
  syncs the network's settings, never a key.

## Keyboard shortcuts

| Action | Shortcut |
|---|---|
| New local tab / close tab | ⌘T / ⌘W |
| New host | ⌘N |
| Previous / next tab | ⇧⌘[ / ⇧⌘] |
| Split right / split down | ⌘D / ⇧⌘D |
| Go to the pane on that side | ⌥⌘ + arrows |
| Pane fills the window, and back | ⇧⌘↩ |
| Shared keyboard on / off | ⌥⌘K |
| Go to tab 1 to 9 | ⌘1 to ⌘9 |
| Go to: hosts, tabs, snippets, pages (command palette) | ⌘K |
| Find in terminal | ⌘F |
| Open files here (SSH tab) | ⇧⌘O |
| Commands panel | ⌥⌘S |
| Show or hide the sidebar | ⌘B |
| Pick panes for a snippet | Shared keyboard button in the tab row |
| Copy / paste | ⌘C / ⌘V |
| Dashboard | ⌘0 |
| Zoom in / out / reset | ⌘= / ⌘- / ⌥⌘0 |
| Lock the vault | ⌘L |
| Settings | ⌘, (or the ⚙ button under the sidebar) |
| Quit | ⌘Q |

On Linux, app shortcuts use Ctrl+Shift (Ctrl+Shift+T new tab, Ctrl+Shift+K go to,
Ctrl+Shift+0 Dashboard, Ctrl+Shift+, settings) so plain Ctrl keys reach the terminal.
On Linux and Windows: Ctrl+Shift+arrows go to the pane on that side, Ctrl+Shift+Enter
makes a pane fill the window, Ctrl+Alt+K turns the shared keyboard on or off, and
Ctrl+Alt+1 to 9 goes to that tab.

## Bitwarden SSH agent

OpnTerm can sign in with keys held by the Bitwarden desktop app, so the private key
never leaves Bitwarden.

1. In Bitwarden desktop, open Settings, turn on **Enable SSH agent**, and add your SSH
   key to your vault.
2. In OpnTerm, open **Credentials**, create a credential, and choose the SSH agent
   sign-in type. Click **Detect Bitwarden agent** to fill in the socket path.
3. Use that credential on a host, or set it as a folder default so every host below
   inherits it.

OpnTerm looks for the agent socket in these places: your `SSH_AUTH_SOCK`,
`~/Library/Containers/com.bitwarden.desktop/Data/.bitwarden-ssh-agent.sock` (App Store
build), `~/.bitwarden-ssh-agent.sock`, and the 1Password agent socket. Depending on your Bitwarden settings it may ask
you to approve sign-ins.

## Import and export

- **Export a whole workspace**: right-click the workspace's header in the sidebar (or
  click its **+** button) and choose **Export workspace…**, or use
  Shell > Export Workspace… for the current workspace. The file holds every folder,
  host, credential, snippet and trusted host key of the workspace.
- **Export** a single folder or host from its context menu. The result is an
  `.opnterm` file with the folder tree, host settings, folder defaults and known host
  keys.
- **Import…** into a workspace from the same workspace menu (or Shell > Import
  Hosts…), or into a folder from the folder's menu. It also takes the files of
  [other apps](#hosts-from-other-apps).
- By default an export contains **no secrets**: credentials keep their name, username
  and type, and the importer marks them "needs secret".
- Tick **Include passwords and keys** to add secrets. The whole file is then encrypted
  with a passphrase you choose (at least 12 characters), using Argon2id and
  XChaCha20-Poly1305. Without the passphrase the file is unreadable.
- **Import** shows a preview of what will be added. If a host with the same name and
  address already exists, you choose to keep both, skip, or replace.
- Host keys in the file are **not trusted unless you tick** "Trust the host keys in
  this file" in the preview (only do that for a file from you or someone you trust).
  Otherwise OpnTerm shows each host's fingerprint the first time you connect. A saved
  key is never replaced by an import, and a key of a new type for a host you already
  trust is never imported.
- The file format is versioned and documented in [docs/export-format.md](export-format.md),
  so other tools can read and write it. Newer versions of OpnTerm always import older files.

### Hosts from other apps

**Import…**, in the desktop app and on the web page, also reads what PuTTY, Termix and
Remote Desktop Manager export, with folders, logins, notes and jump hosts. It says what it
left out before anything is added. Passwords and keys in the file go into your encrypted
credentials; delete the file afterwards, as anyone can read them in it.

- **PuTTY**: on Windows, run
  `reg export HKCU\Software\SimonTatham\PuTTY\Sessions putty.reg` and choose `putty.reg`.
  On Linux, choose a file in `~/.putty/sessions`. SSH, Telnet and serial sessions come over,
  with their port forwards (never started by importing). PuTTY saves no passwords. A key
  file (`.ppk` too) without a passphrase is copied into the vault when it is on this
  computer; one with a passphrase is used through the SSH agent. The web page can't read
  key files.
- **Termix**: Hosts > Import / Export > Export, the `.json` file. With credentials included
  the passwords, keys and sudo passwords come over; without them the credentials come over
  by name and are marked "needs secret". Termix's tunnels, SOCKS proxies and port knocking
  are left out.
- **Remote Desktop Manager**: File > Export, as `.rdm`, `.xml` or `.json` without a master
  key, or as `.csv` (unzip it first). Passwords in `.rdm`, `.xml` and `.json` files are
  encrypted by Remote Desktop Manager and can't be read, so only the user names come over;
  a `.csv` file has them. SSH, Telnet and PuTTY entries and SSH gateways are read, and
  linked and inherited credentials are followed.
- Remote desktops (RDP, VNC), websites and other entries are left out and counted, as
  OpnTerm can't open them yet.
- Any other `.csv` file with a header row works too: `Host`, and if you like `Name`,
  `Port`, `Group` (`Servers\Web`), `Username`, `Password` and `Description`.

### Back up and restore everything

- **Back up OpnTerm…** (Shell menu, or Settings > General > Backup) writes one file,
  `OpnTerm-backup-YYYY-MM-DD.opnbackup`, with every unlocked Local workspace (with its
  passwords and keys, defaults, snippets and trusted host keys), your settings, your
  highlighting profiles and your imported skins. It is always encrypted with a
  passphrase you choose (at least 12 characters, typed twice), with the same Argon2id
  and XChaCha20-Poly1305 encryption as an export. The file is written to a temporary
  file first and then moved into place, so a failed backup never damages an earlier one.
  A skin that breaks the skin-file rules is left out and named. A locked Local workspace is left out
  and the dialog says so: unlock it first to include it.
- Server workspaces are not copied into the backup: they come back when you sign in to
  the server again. The backup lists each server account (email and server address) so
  the restore can remind you where to sign in.
- A backup never holds a master password, a recovery key, a server sign-in, Dashboard
  history or session logs.
- **Restore from Backup…** (Shell menu, or Settings > General > Backup) asks for the
  file and its passphrase, then shows what it will add: workspaces, hosts, credentials,
  snippets, profiles, skins and whether your settings will be replaced (a checkbox, off
  by default; the preview lists the security settings that would change, such as the
  auto-lock time). Each Local workspace in the backup becomes a **new** workspace; if one with
  the same name is already here it is added as "Name (restored)", never merged or
  overwritten. Profiles and skins are added unless one with the same id is already here.
  Host keys from the backup are trusted, in the restored workspaces only. The restored
  workspaces use the master password of an unlocked Local workspace on this computer
  (or a new one you choose when there is none); changing that password later changes it
  for all of them. Restored skins are checked like an imported skin file. Afterwards OpnTerm lists the server
  accounts to sign in to.
- **On a new computer**, the first-run window offers **Restore from a backup…** next to
  creating a vault and connecting to a server: choose the master password (and store the
  recovery key) as usual, then pick the backup and enter its passphrase. Replacing the
  settings is on by default there.
- The format is versioned (major.minor) and documented in
  [docs/export-format.md](export-format.md#opnbackup-app-backup-format-version-10). A
  backup from a newer minor version restores; one from a newer major version is refused
  with a message to update OpnTerm.

