; LZ Vision Mixer für Windows: Installation ohne Administratorrechte in den Benutzerordner,
; GStreamer (ohne GPL-Teile) ist enthalten. Quelle der Dateien: target\windows-app (release.yml).
[Setup]
AppId=de.larszumpe.lz-vision-mixer
AppName=LZ Vision Mixer
AppVersion={#Version}
AppPublisher=Lars Zumpe Medienproduktion
AppPublisherURL=https://github.com/larszu/lz-vision-mixer
DefaultDirName={autopf}\LZ Vision Mixer
DefaultGroupName=LZ Vision Mixer
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
DisableProgramGroupPage=yes
DisableDirPage=auto
OutputDir=..\target\desktop
OutputBaseFilename=lz-vision-mixer-{#Version}-windows-x64-setup
SetupIconFile=icon\lz-vision-mixer.ico
UninstallDisplayIcon={app}\LZ Vision Mixer.exe
UninstallDisplayName=LZ Vision Mixer
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "de"; MessagesFile: "compiler:Languages\German.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "..\target\windows-app\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\LZ Vision Mixer"; Filename: "{app}\LZ Vision Mixer.exe"
Name: "{autodesktop}\LZ Vision Mixer"; Filename: "{app}\LZ Vision Mixer.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\LZ Vision Mixer.exe"; Description: "{cm:LaunchProgram,LZ Vision Mixer}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /T /IM lz-vision-mixer.exe"; Flags: runhidden; RunOnceId: "StopEngine"
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM ""LZ Vision Mixer.exe"""; Flags: runhidden; RunOnceId: "StopLauncher"

[UninstallDelete]
Type: filesandordirs; Name: "{localappdata}\lz-vision-mixer\gst-registry-*.bin"
