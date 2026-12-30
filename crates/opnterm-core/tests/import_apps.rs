// SPDX-License-Identifier: GPL-3.0-or-later
//! Hosts from PuTTY, Termix and Remote Desktop Manager. Every name,
//! address and secret here is made up.
use opnterm_core::export::{ConflictPolicy, ExportBundle, plan_import};
use opnterm_core::forward::PortForward;
use opnterm_core::ids::WorkspaceId;
use opnterm_core::import_apps::{AppImport, read_app_export};
use opnterm_core::model::{
    Credential, CredentialChoice, CredentialKind, Host, Inheritable, Protocol,
};
use opnterm_core::serial::SerialDevice;
use opnterm_core::ssh_config_import::KeyCheck;

const KEY: &str =
    "-----BEGIN OPENSSH PRIVATE KEY-----\nbWFkZSB1cA==\n-----END OPENSSH PRIVATE KEY-----\n";

fn read(name: &str, bytes: &[u8]) -> AppImport {
    read_app_export(name, bytes, &|_| None).unwrap().unwrap()
}

fn host<'a>(i: &'a AppImport, name: &str) -> &'a Host {
    i.bundle.hosts.iter().find(|h| h.name == name).unwrap()
}

fn credential<'a>(b: &'a ExportBundle, h: &Host) -> &'a Credential {
    let CredentialChoice::Saved(id) = h.settings.credential else {
        panic!("{} has no saved credential", h.name)
    };
    b.credentials.iter().find(|c| c.id == id).unwrap()
}

fn login<'a>(i: &'a AppImport, name: &str) -> (&'a str, &'a CredentialKind) {
    let c = credential(&i.bundle, host(i, name));
    (&c.username, &c.kind)
}

fn password(p: &str) -> CredentialKind {
    CredentialKind::VaultPassword { password: p.into() }
}

/// "Production/Web"
fn folder(i: &AppImport, name: &str) -> String {
    let mut out = Vec::new();
    let mut at = host(i, name).folder;
    while let Some(id) = at {
        let f = i.bundle.folders.iter().find(|f| f.id == id).unwrap();
        out.insert(0, f.name.clone());
        at = f.parent;
    }
    out.join("/")
}

fn noted(i: &AppImport, what: &str) -> bool {
    i.notes.iter().any(|n| n.contains(what))
}

const TERMIX: &str = r#"{"hosts": [
  {"exportId": 1, "connectionType": "ssh", "name": "bastion", "ip": "192.0.2.1", "port": 22,
   "username": "ops", "password": "hunter2", "folder": "Production / Edge", "tags": ["edge", "eu"],
   "notes": "Ask first", "authType": "password", "key": null, "sudoPassword": "sudo-pw"},
  {"exportId": 2, "connectionType": "ssh", "name": "web", "ip": "192.0.2.2", "port": 2222,
   "username": "deploy", "password": null, "folder": "Production / Web", "tags": [],
   "authType": "credential", "credentialId": 7, "key": "KEYTEXT", "keyPassword": "key-pw",
   "jumpHosts": [{"hostId": 1}, {"hostId": 3}], "parentHostId": 1},
  {"exportId": 3, "connectionType": "ssh", "name": "db", "ip": "192.0.2.3", "port": 22,
   "username": "ops", "password": "hunter2", "folder": null, "authType": "password",
   "jumpHosts": [{"hostId": 99}], "useSocks5": true},
  {"exportId": 4, "connectionType": "telnet", "name": "switch", "ip": "192.0.2.4", "port": 23,
   "username": "", "password": null, "folder": "",
   "protocolAuth": {"telnet": {"authType": "direct", "username": "admin", "password": "tel-pw"}}},
  {"exportId": 5, "connectionType": "rdp", "name": "desk", "ip": "192.0.2.5", "port": 3389,
   "username": "", "password": null},
  {"exportId": 6, "connectionType": "vnc", "name": "both", "ip": "192.0.2.6", "port": 5900,
   "enableSsh": true, "sshPort": 2200, "username": "ops", "password": "hunter2"}
]}"#;

#[test]
fn termix_with_credentials() {
    let text = TERMIX.replace("KEYTEXT", &KEY.replace('\n', "\\n"));
    let i = read("hosts.json", text.as_bytes());
    assert_eq!(i.app, "Termix");
    assert_eq!(i.bundle.hosts.len(), 5);
    assert_eq!(folder(&i, "web"), "Production/Web");
    assert_eq!(folder(&i, "bastion"), "Production/Edge");
    assert_eq!(folder(&i, "db"), "");
    assert_eq!(i.bundle.folders.len(), 3);

    assert_eq!(login(&i, "bastion"), ("ops", &password("hunter2")));
    let key = CredentialKind::VaultKey {
        private_key: KEY.into(),
        passphrase: Some("key-pw".into()),
    };
    assert_eq!(login(&i, "web"), ("deploy", &key));
    assert_eq!(login(&i, "switch"), ("admin", &password("tel-pw")));
    // The same login is one credential: ops, deploy, admin.
    assert_eq!(i.bundle.credentials.len(), 3);
    assert_eq!(credential(&i.bundle, host(&i, "db")).name, "ops (password)");

    let (bastion, web, db) = (host(&i, "bastion"), host(&i, "web"), host(&i, "db"));
    assert_eq!((bastion.port, web.port), (None, Some(2222)));
    assert_eq!(bastion.settings.about.tags, ["edge", "eu"]);
    assert_eq!(bastion.settings.about.notes, "Ask first");
    assert_eq!(bastion.settings.about.sudo_password, Some("sudo-pw".into()));
    assert_eq!(web.settings.jump_host, Inheritable::Value(Some(bastion.id)));
    assert_eq!(web.settings.about.then_through, [db.id]);
    assert_eq!(web.settings.about.parent, Some(bastion.id));
    // Its jump host is not in the file.
    assert_eq!(db.settings.jump_host, Inheritable::Inherit);
    let both = host(&i, "both");
    assert_eq!((both.protocol, both.port), (Protocol::Ssh, Some(2200)));
    assert_eq!(host(&i, "switch").protocol, Protocol::Telnet);

    assert!(noted(&i, "RDP (1)"), "{:?}", i.notes);
    assert!(noted(&i, "1 host connects through another"));
    assert!(noted(&i, "SOCKS"));
    assert!(noted(&i, "delete the file"));
    for secret in ["hunter2", "key-pw", "tel-pw", "sudo-pw"] {
        assert!(!noted(&i, secret));
    }

    // Applied, the links between hosts follow to their new ids.
    let ws = WorkspaceId::new();
    let plan = plan_import(
        i.bundle,
        &Default::default(),
        ws,
        None,
        ConflictPolicy::KeepBoth,
        false,
    )
    .unwrap();
    let id = |n: &str| plan.hosts.iter().find(|h| h.name == n).unwrap().id;
    let web = plan.hosts.iter().find(|h| h.name == "web").unwrap();
    assert_eq!(
        web.settings.jump_host,
        Inheritable::Value(Some(id("bastion")))
    );
    assert_eq!(web.settings.about.then_through, [id("db")]);
    assert_eq!(web.settings.about.parent, Some(id("bastion")));
    assert!(plan.hosts.iter().all(|h| h.workspace == ws));
}

/// The shape of a real "share" export: no `password`, `key` or
/// `credentialId` at all, and logins named by `credentialAlias`.
#[test]
fn termix_without_credentials() {
    let text = r#"{"version": "1", "exportedAt": "2026-01-01T00:00:00.000Z",
      "credentials": [
        {"alias": "Linux admin", "name": "Linux admin", "description": "", "folder": null,
         "tags": [], "authType": "password", "username": "root", "keyType": null},
        {"alias": "Deploy", "name": "Deploy", "authType": "key", "username": "deploy"}],
      "hosts": [
        {"exportId": 1, "connectionType": "ssh", "name": "a", "ip": "192.0.2.1", "port": 22,
         "username": "root", "folder": "Lab", "authType": "credential", "jumpHosts": null,
         "pluginSettings": {"docker": {"enableDocker": true}}, "credentialAlias": "Linux admin"},
        {"exportId": 2, "connectionType": "ssh", "name": "b", "ip": "192.0.2.2", "port": 22,
         "username": "root", "folder": "Lab", "authType": "credential",
         "credentialAlias": "Linux admin"},
        {"exportId": 3, "connectionType": "ssh", "name": "c", "ip": "192.0.2.3", "port": 22,
         "username": "root", "folder": "Lab", "authType": "password"},
        {"exportId": 4, "connectionType": "ssh", "name": "d", "ip": "192.0.2.4", "port": 22,
         "username": "deploy", "folder": "Lab", "authType": "credential",
         "credentialAlias": "Deploy"}]}"#;
    let i = read("termix-hosts-share.json", text.as_bytes());
    let named = credential(&i.bundle, host(&i, "a"));
    assert_eq!((&*named.name, &*named.username), ("Linux admin", "root"));
    assert!(named.kind.secret_missing());
    assert_eq!(credential(&i.bundle, host(&i, "b")).id, named.id);
    // A host's own password is asked for: others may have another.
    assert_eq!(login(&i, "c"), ("root", &CredentialKind::AskEveryTime));
    assert!(matches!(
        login(&i, "d"),
        ("deploy", CredentialKind::VaultKey { .. })
    ));
    assert_eq!(i.bundle.needs_secret.len(), 2);
    assert!(noted(&i, "export from Termix again with credentials"));
    assert!(!noted(&i, "delete the file"));
}

const PUTTY: &str = r#"Windows Registry Editor Version 5.00

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions]

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\Default%20Settings]
"HostName"=""
"Protocol"="ssh"

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\core%20switch]
"HostName"="192.0.2.10"
"Protocol"="telnet"
"PortNumber"=dword:00000017
"UserName"=""

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\jump]
"HostName"="ops@192.0.2.11"
"Protocol"="ssh"
"PortNumber"=dword:000008ae

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\web]
"HostName"="web.example.com"
"Protocol"="ssh"
"PortNumber"=dword:00000016
"UserName"="deploy"
"PublicKeyFile"="C:\\Users\\me\\web key.ppk"
"PortForwardings"="L8080=localhost:80,4D1080=,R2222=127.0.0.1:22,Lnonsense"
"ProxyMethod"=dword:00000006
"ProxyHost"="192.0.2.11"
"ProxyPort"=dword:000008ae

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\console]
"HostName"=""
"Protocol"="serial"
"SerialLine"="COM3"
"SerialSpeed"=dword:0001c200

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\old]
"HostName"="192.0.2.12"
"Protocol"="rlogin"

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\SshHostKeys]
"HostName"="not a session"
"#;

#[test]
fn putty_registry_file() {
    // As regedit writes it: UTF-16 with a byte order mark, CRLF.
    let mut bytes = vec![0xff, 0xfe];
    for u in PUTTY.replace('\n', "\r\n").encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    let key = |p: &std::path::Path| {
        assert_eq!(p.to_str(), Some(r"C:\Users\me\web key.ppk"));
        Some((KEY.to_string(), KeyCheck::NoPassphrase))
    };
    let i = read_app_export("putty.reg", &bytes, &key).unwrap().unwrap();
    let mut names: Vec<&str> = i.bundle.hosts.iter().map(|h| h.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["console", "core switch", "jump", "web"]);

    let switch = host(&i, "core switch");
    assert_eq!((switch.protocol, switch.port), (Protocol::Telnet, None));
    assert_eq!(switch.settings.credential, CredentialChoice::Inherit);
    let jump = host(&i, "jump");
    assert_eq!((&*jump.address, jump.port), ("192.0.2.11", Some(2222)));
    assert_eq!(login(&i, "jump").0, "ops");
    let web = host(&i, "web");
    assert!(matches!(login(&i, "web"),
        ("deploy", CredentialKind::VaultKey { private_key, .. }) if private_key.expose() == KEY));
    assert_eq!(
        web.settings.forwards,
        [
            PortForward::local(8080, "localhost", 80),
            PortForward::socks(1080),
            PortForward::remote(2222, "127.0.0.1", 22),
        ]
    );
    assert_eq!(web.settings.jump_host, Inheritable::Value(Some(jump.id)));
    let console = host(&i, "console");
    assert_eq!(
        console.settings.serial_device,
        SerialDevice::Path("COM3".into())
    );
    assert!(matches!(&console.settings.serial_line, Inheritable::Value(l) if l.speed == 115_200));
    assert!(noted(&i, "rlogin (1)"));
    assert!(noted(&i, "1 port forward could not be used"));

    // Without the key file here (the web page), it is asked for.
    let i = read("putty.reg", &bytes);
    assert_eq!(login(&i, "web"), ("deploy", &CredentialKind::AskEveryTime));
    assert!(noted(&i, "web key.ppk"));
}

/// Opening `\\server\share` would sign this computer in there.
#[test]
fn a_key_on_another_computer_is_not_opened() {
    for path in [r"\\\\192.0.2.66\\share\\id", "//192.0.2.66/share/id"] {
        let text = format!(
            "REGEDIT4\n[HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\x]\n\
             \"HostName\"=\"192.0.2.1\"\n\"PublicKeyFile\"=\"{path}\"\n"
        );
        let i = read_app_export("x.reg", text.as_bytes(), &|p| panic!("opened {p:?}"));
        assert!(noted(&i.unwrap().unwrap(), "could not be read"));
    }
}

#[test]
fn a_putty_for_linux_session() {
    let i = read(
        "my%20box",
        b"PresentIsUTF8=1\nHostName=192.0.2.9\nProtocol=ssh\nPortNumber=22\nUserName=me\n",
    );
    assert_eq!(host(&i, "my box").address, "192.0.2.9");
}

const RDM: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<RDMExport><Connections>
 <Connection><ConnectionType>Group</ConnectionType><Group>Linux</Group><Name>Linux</Name>
  <GroupDetails><UserName>folder-user</UserName><Password>folder-pw</Password></GroupDetails></Connection>
 <Connection><ConnectionType>Group</ConnectionType><Group>Linux\Web</Group><Name>Web</Name></Connection>
 <Connection><ConnectionType>Credential</ConnectionType><Group>Keys</Group><ID>C1</ID><Name>Deploy key</Name>
  <Credentials><CredentialType>PrivateKey</CredentialType><PrivateKeyOverrideUsername>deploy</PrivateKeyOverrideUsername>
  <PrivateKeyData>KEYTEXT</PrivateKeyData></Credentials></Connection>
 <Connection><ConnectionType>Credential</ConnectionType><ID>C2</ID><Name>Admin</Name>
  <Credentials><Domain>EXAMPLE</Domain><UserName>admin</UserName><SafePassword>LOCKED==</SafePassword></Credentials></Connection>
 <Connection><ConnectionType>VPN</ConnectionType><Group>Linux</Group><ID>G1</ID><Name>gate</Name>
  <VPN><Application>SSHGateway</Application><SSHGateways><SSHGateway><Host>gw.example.com</Host><Port>1022</Port>
  <Username>jumper</Username></SSHGateway></SSHGateways></VPN></Connection>
 <Connection><ConnectionType>SSHShell</ConnectionType><Group>Linux\Web</Group><ID>H1</ID><Name>web01</Name>
  <Description>Front end</Description>
  <Terminal><Host>web01.example.com</Host><HostPort>2222</HostPort><Username>ops</Username><Password>own-pw</Password>
  <UseSSHGateway>true</UseSSHGateway><LinkedSSHGateway>g1</LinkedSSHGateway></Terminal></Connection>
 <Connection><ConnectionType>SSHShell</ConnectionType><Group>Linux\Web</Group><ID>H2</ID><Name>web02</Name>
  <CredentialConnectionID>1310CF82-6FAB-4B7A-9EEA-3E2E451CA2CF</CredentialConnectionID>
  <Terminal><Host>192.0.2.22</Host></Terminal></Connection>
 <Connection><ConnectionType>SSHShell</ConnectionType><ID>H3</ID><Name>keyed</Name>
  <CredentialConnectionID>c1</CredentialConnectionID><Terminal><Host>192.0.2.23:2200</Host></Terminal></Connection>
 <Connection><ConnectionType>Telnet</ConnectionType><ID>H4</ID><Name>switch</Name>
  <CredentialConnectionID>c2</CredentialConnectionID><Terminal><Host>192.0.2.24</Host></Terminal></Connection>
 <Connection><ConnectionType>Putty</ConnectionType><ID>H5</ID><Name>putty</Name>
  <Putty><Host>192.0.2.25</Host><Port>22</Port></Putty></Connection>
 <Connection><ConnectionType>RDPConfigured</ConnectionType><ID>H6</ID><Name>desk</Name><Url>192.0.2.26</Url></Connection>
</Connections></RDMExport>"#;

#[test]
fn rdm_file() {
    let i = read("all.rdm", RDM.replace("KEYTEXT", KEY).as_bytes());
    assert_eq!(i.app, "Remote Desktop Manager");
    assert_eq!(i.bundle.hosts.len(), 6);
    assert_eq!(folder(&i, "web01"), "Linux/Web");
    let web = host(&i, "web01");
    assert_eq!((&*web.address, web.port), ("web01.example.com", Some(2222)));
    assert_eq!(web.settings.about.notes, "Front end");
    assert_eq!(login(&i, "web01"), ("ops", &password("own-pw")));
    let gate = host(&i, "gate");
    assert_eq!((&*gate.address, gate.port), ("gw.example.com", Some(1022)));
    assert_eq!(web.settings.jump_host, Inheritable::Value(Some(gate.id)));
    assert_eq!(login(&i, "web02"), ("folder-user", &password("folder-pw")));
    assert_eq!(host(&i, "keyed").port, Some(2200));
    assert!(matches!(login(&i, "keyed"),
        ("deploy", CredentialKind::VaultKey { private_key, .. }) if private_key.expose() == KEY));
    let admin = credential(&i.bundle, host(&i, "switch"));
    assert_eq!((&*admin.name, &*admin.username), ("Admin", "admin"));
    assert_eq!(admin.domain.as_deref(), Some("EXAMPLE"));
    assert!(admin.kind.secret_missing());
    assert_eq!(i.bundle.needs_secret, [admin.id]);
    assert_eq!(host(&i, "putty").protocol, Protocol::Ssh);
    assert!(noted(&i, "RDP (1)"));
    assert!(noted(&i, "encrypts the passwords"));
    assert!(!noted(&i, "LOCKED"));
}

/// JSON files number the types and may put the port in the host.
#[test]
fn rdm_json() {
    let text = r#"{"Connections": [
      {"ConnectionType": 25, "Group": "tmp", "Name": "test"},
      {"ConnectionType": 26, "Group": "tmp\\test", "Name": "vault1", "ID": "aa-1",
       "Credentials": {"UserName": "root", "Password": "plain-pw"}},
      {"ConnectionType": 77, "Group": "tmp\\test", "Name": "box", "ID": "aa-2",
       "CredentialConnectionID": "AA-1", "Terminal": {"Host": "192.0.2.30:2022"}},
      {"ConnectionType": 1, "Name": "desk", "Url": "192.0.2.31"}]}"#;
    let i = read("all.json", text.as_bytes());
    let h = host(&i, "box");
    assert_eq!((&*h.address, h.port), ("192.0.2.30", Some(2022)));
    assert_eq!(folder(&i, "box"), "tmp/test");
    assert_eq!(credential(&i.bundle, h).name, "vault1");
    assert_eq!(login(&i, "box"), ("root", &password("plain-pw")));
}

#[test]
fn rdm_csv() {
    let text = "\u{feff}ConnectionType,Name,Group,Host,Port,CredentialUserName,CredentialPassword,Description\r\n\
                SSHShell,web,Linux\\Web,192.0.2.40,2222,ops,\"p,\"\"w\",\"two\nlines\"\r\n\
                SSH Shell,db,Linux,192.0.2.41,,dba,db-pw,\r\n\
                RDPConfigured,desk,,192.0.2.42,,,,\r\n";
    let i = read("all.csv", text.as_bytes());
    assert_eq!(i.bundle.hosts.len(), 2);
    assert_eq!(folder(&i, "web"), "Linux/Web");
    assert_eq!(login(&i, "web"), ("ops", &password("p,\"w")));
    assert_eq!(host(&i, "web").settings.about.notes, "two\nlines");
    assert_eq!(login(&i, "db"), ("dba", &password("db-pw")));

    let i = read(
        "x.csv",
        b"Terminal\\Host;Name;ConnectionType;Terminal\\Username\n192.0.2.43;a;SSHShell;me\n",
    );
    assert_eq!(host(&i, "a").address, "192.0.2.43");
    assert_eq!(login(&i, "a").0, "me");
    // A plain host list has no types.
    let i = read("list.csv", b"Host,Name\n192.0.2.44,a\n192.0.2.45:23,b\n");
    assert_eq!(host(&i, "b").protocol, Protocol::Telnet);
    assert!(noted(&i, "added as SSH"));
}

#[test]
fn files_it_cannot_use() {
    let read = |b: &[u8]| read_app_export("f", b, &|_| None).map(|r| r.map(|_| ()));
    for unknown in [
        &b""[..],
        b"hello",
        b"hello, world\n",
        b"{\"a\": 1}",
        b"[]",
        b"{broken",
        b"<html><body/></html>",
        b"<RDMExport><Connections><Connection><Name>x</Name>",
        b"<!DOCTYPE a [<!ENTITY b \"c\">]><Connection><Name>&b;</Name></Connection>",
        b"\xff\xfe\x00",
        b"Windows Registry Editor Version 5.00\n[HKEY_CURRENT_USER\\Software\\Other]\n",
    ] {
        assert_eq!(
            read(unknown),
            None,
            "{:?}",
            String::from_utf8_lossy(unknown)
        );
    }
    assert!(
        read(b"PK\x03\x04rest")
            .unwrap()
            .unwrap_err()
            .contains("zip")
    );
    let only_rdp = br#"{"hosts": [{"ip": "192.0.2.1", "connectionType": "rdp"}]}"#;
    assert!(read(only_rdp).unwrap().unwrap_err().contains("RDP (1)"));
    let bad = br#"{"hosts": [{"ip": "two words"}]}"#;
    assert!(read(bad).unwrap().is_err());
}
