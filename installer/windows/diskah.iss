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
; An open program cannot be replaced, so this asks diskah to close, and ends it if
; that has not worked within a few seconds.
CloseApplications=force
RestartApplications=no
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

function InitializeUninstall: Boolean;
begin
  Result := True;
  while Result and IsOpen do
    Result := SuppressibleMsgBox('diskah is still open. Close it, then press OK to uninstall it.',
      mbError, MB_OKCANCEL, IDCANCEL) = IDOK;
end;
