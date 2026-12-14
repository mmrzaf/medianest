; Builds the Windows installer from the folder package-windows.ps1 stages:
;   iscc /DVersion=1.0.0 scripts\windows-installer.iss
; The result is dist\medianest-VERSION-windows-x86_64-setup.exe.
;
; It installs for the current user, so it asks for no administrator rights,
; and its uninstaller removes the program only: libraries, settings and
; caches stay where they are.
#ifndef Version
  #error Pass the version: iscc /DVersion=1.0.0
#endif

[Setup]
AppId={{6F0B8F5C-2D1E-4C0B-9A57-3E8D4B1C7A20}
AppName=MediaNest
AppVersion={#Version}
AppPublisher=MediaNest
DefaultDirName={autopf}\MediaNest
DefaultGroupName=MediaNest
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
LicenseFile=..\dist\medianest\LICENSE.txt
OutputDir=..\dist
OutputBaseFilename=medianest-{#Version}-windows-x86_64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\medianest.exe
CloseApplications=yes
DisableProgramGroupPage=yes

[Tasks]
Name: desktopicon; Description: "Create a desktop shortcut"; Flags: unchecked

[Files]
Source: "..\dist\medianest\*"; DestDir: "{app}"; Flags: recursesubdirs createallsubdirs ignoreversion

[Icons]
Name: "{autoprograms}\MediaNest"; Filename: "{app}\medianest.exe"
Name: "{autodesktop}\MediaNest"; Filename: "{app}\medianest.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\medianest.exe"; Description: "Start MediaNest"; Flags: nowait postinstall skipifsilent
