[Setup]
AppName=ReClip Development MSIX
AppVersion={#AppVersion}
AppPublisher=Reflect DEV
CreateAppDir=no
Uninstallable=no
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
MinVersion=10.0.22000
SetupIconFile=..\..\crates\runeshot-desktop\assets\runeshot.ico
WizardStyle=modern
CloseApplications=no
OutputBaseFilename=ReClip_{#AppVersion}_x64
VersionInfoVersion={#AppVersion}

[Files]
Source: "{#PayloadPath}"; Flags: dontcopy
Source: "{#CertificatePath}"; Flags: dontcopy
Source: "Open-DevelopmentMsix.ps1"; Flags: dontcopy

[Messages]
FinishedLabelNoIcons=App Installer has opened. Complete the ReClip installation there.

[Code]
function UpdateReadyMemo(Space, NewLine, MemoUserInfoInfo, MemoDirInfo, MemoTypeInfo,
  MemoComponentsInfo, MemoGroupInfo, MemoTasksInfo: String): String;
begin
  Result :=
    'This setup opens the signed ReClip development MSIX in Windows App Installer.' + NewLine + NewLine +
    'If this PC has not trusted the bundled development certificate, Windows will request administrator approval to add it to Local Computer > Trusted People. That trust applies to the whole PC.';
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Runner, LogPath, Arguments, Detail: String;
  Output: AnsiString;
  Status: Integer;
begin
  ExtractTemporaryFile('payload.msix');
  ExtractTemporaryFile('development.cer');
  ExtractTemporaryFile('Open-DevelopmentMsix.ps1');
  Runner := ExpandConstant('{tmp}\Open-DevelopmentMsix.ps1');
  LogPath := ExpandConstant('{tmp}\bootstrapper-error.txt');
  Arguments := '-NoProfile -ExecutionPolicy Bypass -File "' + Runner + '"' +
    ' -PackageName "ReClip_{#AppVersion}_x64-setup.msix"' +
    ' -PackageHash {#PackageHash} -CertificateHash {#CertificateHash} -ErrorLog "' + LogPath + '"';
  if not Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'), Arguments,
    '', SW_HIDE, ewWaitUntilTerminated, Status) then
    Result := 'Could not start PowerShell. ' + SysErrorMessage(Status)
  else if Status <> 0 then begin
    Detail := 'Windows App Installer could not open the ReClip package.';
    if LoadStringFromFile(LogPath, Output) then
      Detail := UTF8Decode(Output);
    Result := Detail;
  end else
    Result := '';
end;
