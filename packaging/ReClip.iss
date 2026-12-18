[Setup]
AppId={{E36DE8D3-73CF-488C-81D0-87EA49666B59}
AppName=ReClip
AppVersion={#AppVersion}
AppPublisher=Reflect DEV
AppPublisherURL=https://reclip.reflect.ba/
DefaultDirName={localappdata}\Programs\ReClip
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19045
UninstallDisplayIcon={app}\ReClip.exe
SetupIconFile=..\crates\runeshot-desktop\assets\runeshot.ico
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
OutputBaseFilename=ReClip_{#AppVersion}_x64-setup
VersionInfoVersion={#AppVersion}

[Files]
Source: "{#AppExecutable}"; DestDir: "{app}"; DestName: "ReClip.exe"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\ReClip"; Filename: "{app}\ReClip.exe"
