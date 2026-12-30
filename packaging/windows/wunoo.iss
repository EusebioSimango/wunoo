; Makes the installer for Windows with Inno Setup: iscc /DVersion=0.1.0 packaging\windows\wunoo.iss
; With /DArm it is the one for computers with ARM. The other one runs there too, but Windows takes no camera
; from it. It is only for the user who runs it, so it needs no administrator.
#ifndef Version
  #error Say the version: iscc /DVersion=0.1.0
#endif

[Setup]
AppId={{C2D2B2B1-6E0B-4C7B-9B0E-0D6E4F3A7A51}
AppName=Wunoo
AppVersion={#Version}
AppPublisher=Tnsor Labs, Lda
AppPublisherURL=https://github.com/Tnsor-Labs/wunoo
LicenseFile=..\..\LICENSE
PrivilegesRequired=lowest
DefaultDirName={autopf}\Wunoo
DisableProgramGroupPage=yes
DisableDirPage=auto
#ifdef Arm
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
OutputBaseFilename=wunoo-setup-{#Version}-arm
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputBaseFilename=wunoo-setup-{#Version}
#endif
MinVersion=10.0.19041
SetupIconFile=..\..\assets\wunoo.ico
UninstallDisplayIcon={app}\wunoo.exe
UninstallDisplayName=Wunoo
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
OutputDir=..\..\target\installer
CloseApplications=yes
RestartApplications=no

[Files]
Source: "..\..\target\release\wunoo.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\target\release\wunoo-calls.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\target\release\wunoo_camera.dll"; DestDir: "{app}"; DestName: "wunoo-camera.dll"; Flags: ignoreversion
Source: "..\..\target\wunoo-calls.msix"; DestDir: "{app}"; Flags: ignoreversion
; For phones that do not have it yet.
Source: "..\..\target\wunoo.apk"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\assets\fonts\OFL.txt"; DestDir: "{app}"; DestName: "Font licence.txt"; Flags: ignoreversion

[Run]
Filename: "{app}\wunoo.exe"; Parameters: "install"; Flags: runhidden
Filename: "{app}\wunoo.exe"; Description: "Open Wunoo"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\wunoo.exe"; Parameters: "quit"; Flags: runhidden; RunOnceId: "quit"
Filename: "{app}\wunoo-calls.exe"; Parameters: "forget"; Flags: runhidden; RunOnceId: "calls"
Filename: "{app}\wunoo.exe"; Parameters: "uninstall"; Flags: runhidden; RunOnceId: "undo"

[UninstallDelete]
Type: files; Name: "{app}\wunoo-calls-signed.msix"

[Code]
// One that runs cannot be replaced.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  if FileExists(ExpandConstant('{app}\wunoo.exe')) then
  begin
    Exec(ExpandConstant('{app}\wunoo.exe'), 'quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
    Sleep(1500);
  end;
  Result := '';
end;
