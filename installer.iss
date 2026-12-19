[Setup]
AppName=Backrooms: Lost Levels
AppVersion=0.1.0
DefaultDirName={autopf}\Backrooms Lost Levels
DefaultGroupName=Backrooms Lost Levels
OutputDir=dist
OutputBaseFilename=Backrooms_Setup
Compression=lzma2
SolidCompression=yes
ArchitecturesInstallIn64BitMode=x64compatible
UninstallDisplayName=Backrooms: Lost Levels

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"

[Files]
Source: "target\release\backrooms.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Backrooms: Lost Levels"; Filename: "{app}\backrooms.exe"
Name: "{autodesktop}\Backrooms: Lost Levels"; Filename: "{app}\backrooms.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\backrooms.exe"; Description: "Launch the game"; Flags: nowait postinstall skipifsilent
