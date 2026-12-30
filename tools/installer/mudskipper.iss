; The Mudskipper setup wizard (Inno Setup 7). Built by tools\installer\build.ps1,
; which passes the version, the launcher exe and the folder of wizard pictures
; it renders from apps\mudskipper\assets\mudskipper.png (2026-12-18).
;
; Per-user: no administrator rights, installs to %LOCALAPPDATA%\Programs\Mudskipper
; so the launcher's own updater can replace its exe. The launcher's data
; (%LOCALAPPDATA%\mudskipper: settings, saves, save backups, mods, unpacked
; engines and caches) is a separate folder: setup never writes there, and
; uninstall only offers to remove the caches, never saves or settings.
; Unsigned for now: Windows SmartScreen asks the player to choose "Run anyway".

#ifndef AppVersion
  #error Pass /DAppVersion=x.y.z (tools\installer\build.ps1 does)
#endif
#ifndef LauncherExe
  #error Pass /DLauncherExe=<path to mudskipper.exe> (tools\installer\build.ps1 does)
#endif
#ifndef Art
  #error Pass /DArt=<folder of wizard pictures> (tools\installer\build.ps1 does)
#endif
#ifndef OutDir
  #define OutDir "."
#endif

; The version without its "-rc.1": Windows' own version field takes numbers only (2026-12-26).
#define NumbersOnly Pos("-", AppVersion) > 0 ? Copy(AppVersion, 1, Pos("-", AppVersion) - 1) : AppVersion

#define AppName "Mudskipper"
#define AppExe "mudskipper.exe"
; The launcher's own taskbar identity (apps\mudskipper\src\identity.rs).
#define AppUserModelID "Mudskipper.Desktop.Play"

[Setup]
AppId={{6E0B7C3A-4F7D-4B8E-9A1E-2D5C8F0A3B71}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=Mudskipper
AppPublisherURL=https://github.com/notcmac/Mudskipper
AppSupportURL=https://discord.gg/UjhwgXUuue
AppUpdatesURL=https://github.com/notcmac/Mudskipper/releases
AppCopyright=Mudskipper contributors. GPL-3.0-or-later.
VersionInfoVersion={#NumbersOnly}
VersionInfoProductName={#AppName}
VersionInfoDescription={#AppName} setup
DefaultDirName={localappdata}\Programs\Mudskipper
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19041
WizardStyle=modern dark
WizardSizePercent=110
WizardImageFile={#Art}\wizard.bmp,{#Art}\wizard-150.bmp,{#Art}\wizard-200.bmp
WizardSmallImageFile={#Art}\corner.bmp,{#Art}\corner-150.bmp,{#Art}\corner-200.bmp
WizardBackColor=#161022
WizardBackColorDynamicDark=#161022
SetupIconFile=..\..\apps\mudskipper\assets\mudskipper.ico
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
DisableWelcomePage=no
; The folder can be chosen on a first install (2026-12-18); an update stays where it is (ShouldSkipPage).
DisableDirPage=no
InfoBeforeFile=notice.txt
OutputDir={#OutDir}
OutputBaseFilename=Mudskipper-{#AppVersion}-Setup
Compression=lzma2/ultra64
SolidCompression=yes
CloseApplications=yes
RestartApplications=no
ShowLanguageDialog=no
AllowNoIcons=yes
; The exe is about 100 MB; the version line and publisher in Apps & features.
AppContact=https://discord.gg/UjhwgXUuue

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"

[Messages]
WelcomeLabel1=Install [name]
WelcomeLabel2=This installs the Mudskipper launcher [ver] for your account.%n%nNo administrator rights are needed. Your saves and settings are kept.%n%nMudskipper contains no game files: you need your own copy of the game.
FinishedHeadingLabel=Mudskipper is installed
FinishedLabel=Mudskipper is ready. The first start on a new version prepares shaders on the loading screen; later starts are quicker.

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Shortcuts:"

[Files]
Source: "{#LauncherExe}"; DestDir: "{app}"; DestName: "{#AppExe}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\..\CREDITS.md"; DestDir: "{app}"; DestName: "CREDITS.md"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"; WorkingDir: "{app}"; AppUserModelID: "{#AppUserModelID}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; WorkingDir: "{app}"; AppUserModelID: "{#AppUserModelID}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExe}"; Description: "Launch Mudskipper"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; Only what setup itself put in the install folder, plus anything the launcher's
; updater left beside its exe there (an older exe kept for rollback).
Type: files; Name: "{app}\{#AppExe}.old"
Type: files; Name: "{app}\{#AppExe}.new"
Type: dirifempty; Name: "{app}"

[Code]
const
  CachesNote = 'Also remove Mudskipper''s caches (unpacked engines, shader files and logs)?' + #13#10#13#10 +
    'Your saves, save backups, mods and settings are always kept.';

function DataDir: String;
begin
  Result := ExpandConstant('{localappdata}\mudskipper');
end;

procedure RemoveCaches;
var
  Names: array of String;
  I: Integer;
begin
  { The caches the launcher rebuilds by itself. Never: data, cmac\data,
    save-backups, mods, launcher.txt, overlay.txt or any other settings. }
  Names := ['cmac-engine', 'dlss-files', 'fidelityfx-files', 'xess-files', 'cmac\cache', 'shader-replace', 'logs'];
  for I := 0 to GetArrayLength(Names) - 1 do
    if DirExists(DataDir + '\' + Names[I]) then
      DelTree(DataDir + '\' + Names[I], True, True, True);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if (CurUninstallStep = usPostUninstall) and DirExists(DataDir) and not UninstallSilent then
    if SuppressibleMsgBox(CachesNote, mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES then
      RemoveCaches;
end;

function NextButtonClick(CurPageID: Integer): Boolean;
var
  Dir: String;
begin
  Result := True;
  if CurPageID = wpSelectDir then
  begin
    Dir := Lowercase(WizardDirValue);
    { The launcher updates itself in place: a folder this account cannot write
      to (Program Files) would stop its updates. }
    if (Pos(Lowercase(ExpandConstant('{commonpf}')), Dir) = 1) or
       (Pos(Lowercase(ExpandConstant('{commonpf32}')), Dir) = 1) then
      Result := SuppressibleMsgBox('Program Files needs administrator rights, so the launcher could not update itself there.' + #13#10#13#10 +
        'Install there anyway?', mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES;
  end;
end;

{ Run again where Mudskipper is already installed (2026-12-18): setup says so, updates it in its own folder
  (or repairs it, the same version), and keeps saves and settings, which live elsewhere. }
const
  UninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{6E0B7C3A-4F7D-4B8E-9A1E-2D5C8F0A3B71}_is1';

function Installed: Boolean;
begin
  Result := WizardForm.PrevAppDir <> '';
end;

function InstalledVersion: String;
begin
  if not RegQueryStringValue(HKCU, UninstallKey, 'DisplayVersion', Result) then
    Result := '';
end;

procedure InitializeWizard;
var
  Old, NewVer: String;
begin
  if not Installed then
    exit;
  Old := InstalledVersion;
  NewVer := '{#AppVersion}';
  if Old = NewVer then
  begin
    WizardForm.WelcomeLabel1.Caption := 'Repair Mudskipper';
    WizardForm.WelcomeLabel2.Caption := 'Mudskipper ' + NewVer + ' is already installed in:' + #13#10 + WizardForm.PrevAppDir + #13#10#13#10 +
      'Setup puts its files back in that folder. Your saves, mods and settings are kept.' + #13#10#13#10 +
      'To move Mudskipper to another folder, uninstall it first (Settings > Apps), then run setup again.';
  end
  else
  begin
    WizardForm.WelcomeLabel1.Caption := 'Update Mudskipper';
    if Old <> '' then
      Old := ' ' + Old;
    WizardForm.WelcomeLabel2.Caption := 'Mudskipper' + Old + ' is installed in:' + #13#10 + WizardForm.PrevAppDir + #13#10#13#10 +
      'Setup updates it to ' + NewVer + ' in that folder. Your saves, mods and settings are kept.' + #13#10#13#10 +
      'To move Mudskipper to another folder, uninstall it first (Settings > Apps), then run setup again.';
  end;
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  { An update or a repair stays in the folder it is in. }
  Result := (PageID = wpSelectDir) and Installed;
end;

procedure CurPageChanged(CurPageID: Integer);
begin
  if (CurPageID = wpFinished) and Installed then
  begin
    WizardForm.FinishedHeadingLabel.Caption := 'Mudskipper is up to date';
    WizardForm.FinishedLabel.Caption := 'Mudskipper {#AppVersion} is ready, with your saves and settings as they were.' + #13#10#13#10 +
      'On some cards the first start of a new version prepares the shaders again.';
  end;
end;
