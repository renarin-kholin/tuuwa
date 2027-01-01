; The installer for Windows. packaging/windows.ps1 builds it.

#define Name "Tuuwa"
#define Program "tuuwa.exe"

[Setup]
; Identifies Tuuwa, so that new versions replace old ones. Must never change.
AppId={{6E0B1A52-3C0F-4C3B-9F0B-7C2B5D6E8A41}
AppName={#Name}
AppVersion={#Version}
AppPublisher=Renarin Kholin
AppPublisherURL=https://github.com/renarin-kholin/tuuwa
AppSupportURL=https://github.com/renarin-kholin/tuuwa/issues
VersionInfoVersion={#Version}
; Capturing the sound of single apps needs Windows 10 version 2004.
MinVersion=10.0.19041
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Installs for the current user only, which needs no administrator.
PrivilegesRequired=lowest
DefaultDirName={autopf}\{#Name}
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\{#Program}
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
OutputDir={#Output}
OutputBaseFilename=Tuuwa-x86_64-setup

[Files]
Source: "{#Source}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{autoprograms}\{#Name}"; Filename: "{app}\{#Program}"
Name: "{autodesktop}\{#Name}"; Filename: "{app}\{#Program}"; Tasks: desktop

[Tasks]
Name: desktop; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Run]
; Browsers pass restrictions on to the installers they open, and those would reach Tuuwa
; and keep it from starting. Explorer starts it without them.
Filename: "{win}\explorer.exe"; Parameters: """{app}\{#Program}"""; Description: "{cm:LaunchProgram,{#Name}}"; Flags: nowait postinstall skipifsilent
; Updates are silent, and continue where the user was.
Filename: "{win}\explorer.exe"; Parameters: """{app}\{#Program}"""; Flags: nowait skipifnotsilent

[UninstallDelete]
; The models take several gigabytes and can be downloaded again. Conversations stay.
Type: filesandordirs; Name: "{localappdata}\tuuwa\models"
