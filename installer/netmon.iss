; NETMON installer (Inno Setup 6).
; Build:  cargo build --release
;         ISCC installer\netmon.iss          -> dist\NETMON-Setup-<version>.exe
; Installs per-user (no admin prompt) into %LOCALAPPDATA%\Programs\NETMON.

#define MyAppName "NETMON"
#define MyAppVersion "0.3.0"
#define MyAppExe "netmon.exe"
#define MyAppURL "https://github.com/skywalker20006/netmon"
#ifndef ExePath
  #define ExePath "..\target\release\netmon.exe"
#endif

[Setup]
AppId={{5E196E10-968D-4647-BBA7-355E7250674B}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher=skywalker20006
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}/issues
AppUpdatesURL={#MyAppURL}/releases
AppComments=Tiny pixel-terminal network data usage monitor
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputDir=..\dist
OutputBaseFilename=NETMON-Setup-{#MyAppVersion}
SetupIconFile=..\assets\netmon.ico
WizardSmallImageFile=..\assets\netmon.png
UninstallDisplayIcon={app}\{#MyAppExe}
UninstallDisplayName={#MyAppName}
VersionInfoVersion={#MyAppVersion}.0
VersionInfoDescription={#MyAppName} Setup
VersionInfoProductName={#MyAppName}
VersionInfoProductVersion={#MyAppVersion}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "startup"; Description: "Start NETMON in the tray when I sign in to Windows"; GroupDescription: "Startup:"; Flags: unchecked

[Files]
Source: "{#ExePath}"; DestDir: "{app}"; DestName: "{#MyAppExe}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExe}"; Comment: "WiFi data usage monitor"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExe}"; Comment: "WiFi data usage monitor"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "{#MyAppName}"; ValueData: """{app}\{#MyAppExe}"" --tray"; Flags: uninsdeletevalue; Tasks: startup

[Run]
Filename: "{app}\{#MyAppExe}"; Description: "{cm:LaunchProgram,{#MyAppName}}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; Close a running NETMON so its exe can be removed.
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM {#MyAppExe}"; Flags: runhidden; RunOnceId: "CloseNetmon"

[UninstallDelete]
; Usage cache and window settings.
Type: filesandordirs; Name: "{localappdata}\netmon"

[Code]
// A NETMON that was busy saving its cache while being closed can recreate
// the data folder; remove it once more after everything else is done.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
  begin
    Sleep(500);
    DelTree(ExpandConstant('{localappdata}\netmon'), True, True, True);
  end;
end;
