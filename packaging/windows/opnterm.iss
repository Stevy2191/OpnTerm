; SPDX-License-Identifier: GPL-3.0-or-later
; The Windows installer (Inno Setup 6). Built by the release workflow:
;   iscc /DAppVersion=X.Y.Z /DSourceExe=<path to OpnTerm.exe> /DOutputDir=<dir> opnterm.iss
; Installs for the current user only (no administrator prompt), so the
; app's "Update now" can run a newer installer silently.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceExe
  #define SourceExe "..\..\target\release\opnterm-mac.exe"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\target\windows"
#endif

[Setup]
; Never change: Windows uses it to find this app for upgrades and removal.
AppId={{6F1B5A9E-3C2D-4E8F-9A7B-0D1C2E3F4A5B}
AppName=OpnTerm
AppVersion={#AppVersion}
AppVerName=OpnTerm {#AppVersion}
AppPublisher=OpnTerm
AppPublisherURL=https://github.com/Stevy2191/OpnTerm
AppSupportURL=https://github.com/Stevy2191/OpnTerm/issues
AppUpdatesURL=https://github.com/Stevy2191/OpnTerm/releases
DefaultDirName={autopf}\OpnTerm
DefaultGroupName=OpnTerm
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
LicenseFile=..\..\LICENSE
SetupIconFile=..\..\apps\opnterm-mac\assets\icon.ico
UninstallDisplayIcon={app}\OpnTerm.exe
OutputDir={#OutputDir}
OutputBaseFilename=OpnTerm-{#AppVersion}-x64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; An update closes a running OpnTerm instead of failing on the open file.
CloseApplications=force
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "OpnTerm.exe"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\OpnTerm"; Filename: "{app}\OpnTerm.exe"
Name: "{autodesktop}\OpnTerm"; Filename: "{app}\OpnTerm.exe"; Tasks: desktopicon

[Run]
; Offered at the end of an interactive install; a silent update is
; restarted by the app's own helper.
Filename: "{app}\OpnTerm.exe"; Description: "{cm:LaunchProgram,OpnTerm}"; Flags: nowait postinstall skipifsilent
