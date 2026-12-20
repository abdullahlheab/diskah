; The Windows installer, made with Inno Setup (https://jrsoftware.org/isinfo.php).
;
;   ISCC /DVersion=0.1.0 /DProgram=C:\path\to\diskah.exe installer\windows\diskah.iss
;
; It installs for the current user only, so it never asks for an administrator.
; The app updates itself by running the installer of the new version, see
; crates/diskah/src/sys/windows/update.rs.

[Setup]
; Never change this: it is how Windows knows an update from another program.
AppId={{0F0C2B5E-6E0B-4C0B-9C39-2B1D6E6B7A41}
AppName=diskah
AppVersion={#Version}
AppVerName=diskah {#Version}
AppPublisher=abdullahlheab
AppPublisherURL=https://github.com/abdullahlheab/diskah
VersionInfoVersion={#Version}
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
DefaultDirName={autopf}\diskah
DisableDirPage=yes
DisableProgramGroupPage=yes
UninstallDisplayIcon={app}\diskah.exe
SetupIconFile=..\..\crates\diskah\assets\icon.ico
WizardStyle=modern dynamic
Compression=lzma2/max
SolidCompression=yes
; Windows' own way of closing what is in the way would also close other programs
; that only happen to read diskah.exe, even Explorer or a virus scanner. So this
; waits for diskah to close instead, see PrepareToInstall. Versions up to 0.2.0
; ask for it when they update themselves, which is why no file may match either.
CloseApplications=no
CloseApplicationsFilterExcludes=*
OutputDir=output
OutputBaseFilename=diskah-setup

[Tasks]
Name: desktop; Description: "Put an icon on the desktop"; Flags: unchecked

[Files]
Source: "{#Program}"; DestDir: "{app}"; DestName: "diskah.exe"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\diskah"; Filename: "{app}\diskah.exe"
Name: "{autodesktop}\diskah"; Filename: "{app}\diskah.exe"; Tasks: desktop

[Run]
Filename: "{app}\diskah.exe"; Description: "Start diskah"; Flags: nowait postinstall skipifsilent
; After an update from within the app, which runs this without any questions.
Filename: "{app}\diskah.exe"; Flags: nowait; Check: IsUpdate

[UninstallDelete]
; The scans it remembers to compare with, which hold names of files.
Type: filesandordirs; Name: "{userappdata}\diskah\data\scans"

[Code]
function IsUpdate: Boolean;
begin
  Result := ExpandConstant('{param:relaunch|0}') = '1';
end;

{ Windows does not let anyone write to a program that is open. }
function IsOpen: Boolean;
var
  Name: String;
  Stream: TFileStream;
begin
  Name := ExpandConstant('{app}\diskah.exe');
  Result := False;
  if FileExists(Name) then
    try
      Stream := TFileStream.Create(Name, fmOpenReadWrite or fmShareDenyNone);
      Stream.Free;
    except
      Result := True;
    end;
end;

{ An update starts while the app is still closing itself. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Patience: Integer;
begin
  Result := '';
  Patience := 3000;
  if IsUpdate then
    Patience := 15000;
  while IsOpen do
    if Patience > 0 then begin
      Sleep(100);
      Patience := Patience - 100;
    end else if SuppressibleMsgBox('diskah is still open. Close it, then press OK to install the new version.',
      mbError, MB_OKCANCEL, IDCANCEL) <> IDOK then begin
      Result := 'The new version was not installed, because diskah is still open.';
      Exit;
    end;
end;

function InitializeUninstall: Boolean;
begin
  Result := True;
  while Result and IsOpen do
    Result := SuppressibleMsgBox('diskah is still open. Close it, then press OK to uninstall it.',
      mbError, MB_OKCANCEL, IDCANCEL) = IDOK;
end;
