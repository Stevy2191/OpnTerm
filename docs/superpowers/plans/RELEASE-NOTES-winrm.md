<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Release notes: PowerShell hosts

Text for the top of the GitHub Release. The list of changes under it is made by the
release workflow.

---

## Read this before you update

**Update the server and every app together.** Old apps stop syncing with a new server, and
new apps with an old one, until both are updated. Nothing on your devices is lost meanwhile.
If you set `OPNTERM_RELAY_PORTS` on the server, add `5986` (and `5985` for HTTP) to use
PowerShell hosts through it.

## PowerShell on Windows hosts

- **Add a Windows machine once and open PowerShell on it** from the desktop, the web page or
  the phone, with nothing to install on it. Pick **PowerShell** as the host's protocol. It
  uses WinRM, over HTTPS (port 5986) unless you choose HTTP (5985).
- **HTTPS is not on by default in Windows Server.** When it doesn't answer, OpnTerm offers
  the command that sets it up. The first connection asks you to trust the machine's certificate.
- **Run PowerShell scripts** from your library on these hosts, beside SSH hosts in the same
  run, with parameters, live output and Cancel.

**What doesn't work in these sessions:** full-screen programs, and programs that ask for input
themselves, such as `diskpart` or `python`. Files, Docker, Services, tunnels and metrics are
for SSH hosts. For those, keep using OpenSSH on the machine.

**Sign-in is by password with NTLM**, for local and domain accounts. Kerberos comes later, so a
domain that blocks NTLM can't be used yet.

More in [Features](https://github.com/Stevy2191/OpnTerm/blob/main/docs/FEATURES.md)
and the [security model](https://github.com/Stevy2191/OpnTerm/blob/main/docs/SECURITY-MODEL.md#powershell-hosts-winrm).
