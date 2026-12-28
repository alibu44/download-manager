; Inno Setup script: ISCC.exe installer\setup.iss  (run from the project root after `cargo build --release`)
#define AppName "Download Manager"
#define AppVersion "2.5.0"
#define AppExe "DownloadManager.exe"

[Setup]
AppId={{8C1B7F4E-5D2A-4E7B-9A53-D0A1C2B3E4F5}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
; Per-user install: no administrator rights needed, and the extension folder stays writable.
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SourceDir=..
OutputDir=installer\out
OutputBaseFilename=DownloadManager-Setup-{#AppVersion}
SetupIconFile=assets\icon.ico
UninstallDisplayIcon={app}\{#AppExe}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=no

[Languages]
Name: "turkish"; MessagesFile: "compiler:Languages\Turkish.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"
Name: "autostart"; Description: "Windows açılışında başlat (sistem tepsisinde)"; GroupDescription: "Başlangıç:"

[Files]
Source: "dist\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "dist\yt-dlp.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "dist\ffmpeg.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "extension\*"; DestDir: "{app}\extension"; Flags: ignoreversion recursesubdirs
Source: "installer\KURULUM.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{group}\Eklenti kurulumu"; Filename: "{app}\KURULUM.txt"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "DownloadManager"; ValueData: """{app}\{#AppExe}"" --minimized"; Flags: uninsdeletevalue; Tasks: autostart

[Run]
; The app opens its browser extension guide (three short animations, a button per installed browser).
Filename: "{app}\{#AppExe}"; Parameters: "--ext-guide"; Description: "{#AppName} uygulamasını başlat ve tarayıcı eklentisi kurulum rehberini aç"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/IM {#AppExe} /F"; Flags: runhidden; RunOnceId: "StopApp"

[Code]
// A running copy keeps the exe locked: stop it before files are replaced.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/IM {#AppExe} /F', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Sleep(500);
  Result := '';
end;

// The app registers itself for magnet: links and .torrent files at run time (HKCU); undo that.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Cmd, Def: String;
begin
  if CurUninstallStep <> usUninstall then Exit;
  RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Classes\DownloadManager.Torrent');
  RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Classes\DownloadManager.Magnet');
  RegDeleteKeyIncludingSubkeys(HKCU, 'Software\DownloadManager');
  RegDeleteValue(HKCU, 'Software\RegisteredApplications', 'DownloadManager');
  RegDeleteValue(HKCU, 'Software\Classes\.torrent\OpenWithProgids', 'DownloadManager.Torrent');
  RegDeleteValue(HKCU, 'Software\Classes\magnet\OpenWithProgids', 'DownloadManager.Magnet');
  if RegQueryStringValue(HKCU, 'Software\Classes\.torrent', '', Def) and (Def = 'DownloadManager.Torrent') then
    RegDeleteValue(HKCU, 'Software\Classes\.torrent', '');
  if RegQueryStringValue(HKCU, 'Software\Classes\magnet\shell\open\command', '', Cmd) and (Pos(LowerCase('{#AppExe}'), LowerCase(Cmd)) > 0) then
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Classes\magnet');
end;

