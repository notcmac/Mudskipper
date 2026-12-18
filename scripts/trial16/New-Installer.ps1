# 2026-12-17. Render the existing project logo at wizard sizes and compile
# the per-user Inno wizard for an already assembled local trial.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Kit,
    [Parameter(Mandatory)][string]$Compiler,
    [string]$Repository = (Get-Location).Path
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath $Repository).Path
$target = (Resolve-Path -LiteralPath $Kit).Path
$details = Join-Path $target 'Build-details'
$compiler = (Resolve-Path -LiteralPath $Compiler).Path
if ($target.StartsWith($root + '\', [StringComparison]::OrdinalIgnoreCase) -or
    $target -eq $root -or (Test-Path -LiteralPath "$target\Mudskipper-1.6-Setup.exe")) {
    throw 'Use an external trial folder without an existing installer.'
}
& "$target\Trial.exe" --check
if ($LASTEXITCODE -ne 0) { throw 'Selector or launcher hash check failed.' }
Copy-Item -LiteralPath "$root\apps\mudskipper\assets\mudskipper.ico" -Destination "$details\Mudskipper.ico"
Add-Type -AssemblyName System.Drawing
$logo=[System.Drawing.Image]::FromFile("$root\apps\mudskipper\assets\mudskipper.png")
function Write-SetupPanel([int]$w,[int]$h,[string]$name){
  $img=New-Object System.Drawing.Bitmap($w,$h)
  $gfx=[Drawing.Graphics]::FromImage($img)
  $gfx.InterpolationMode=[Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
  $bg=New-Object Drawing.Drawing2D.LinearGradientBrush([Drawing.Rectangle]::new(0,0,$w,$h),[Drawing.Color]::FromArgb(59,33,66),[Drawing.Color]::FromArgb(23,16,31),90.0)
  $gfx.FillRectangle($bg,0,0,$w,$h)
  $k=[Math]::Min(($w*0.88)/$logo.Width,($h*0.8)/$logo.Height)
  $lw=[int]($k*$logo.Width);$lh=[int]($k*$logo.Height)
  $gfx.DrawImage($logo,[int](($w-$lw)/2),[int](($h-$lh)/2),$lw,$lh)
  $img.Save("$details\$name.bmp",[Drawing.Imaging.ImageFormat]::Bmp)
  $gfx.Dispose();$img.Dispose();$bg.Dispose()
}
Write-SetupPanel 492 942 'Wizard'
Write-SetupPanel 165 165 'Corner'
$logo.Dispose()
$wizard = @'
; 2026-12-17. Separate per-user trial, no major release or service changes.
[Setup]
AppId=Mudskipper.Trial.16
AppName=Mudskipper 1.6 Trial
AppVersion=1.6.0-trial
AppPublisher=Mudskipper
DefaultDirName={localappdata}\Programs\Mudskipper
DefaultGroupName=Mudskipper
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19041
DisableWelcomePage=no
DisableDirPage=no
DisableProgramGroupPage=yes
AllowNoIcons=yes
WizardStyle=modern
SetupIconFile=Mudskipper.ico
UninstallDisplayIcon={app}\mudskipper.exe
LicenseFile=..\Notices\GPL.txt
WizardImageFile=Wizard.bmp
WizardSmallImageFile=Corner.bmp
OutputDir=..
OutputBaseFilename=Mudskipper-1.6-Setup
Compression=lzma2/fast
SolidCompression=yes
CloseApplications=no
RestartApplications=no
UsePreviousAppDir=no
UsePreviousTasks=no
[Tasks]
Name: "desktop"; Description: "Create a desktop shortcut"; Flags: unchecked
Name: "startmenu"; Description: "Create a Start menu shortcut"
[Dirs]
Name: "{app}\VISE\scripts"
[Files]
Source: "..\mudskipper.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\Trial.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\Components.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\Test card.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "launcher.sha256"; DestDir: "{app}\Build-details"; Flags: ignoreversion
Source: "..\Notices\*"; DestDir: "{app}\Notices"; Flags: ignoreversion
Source: "..\VISE\vise_core.dll"; DestDir: "{app}\VISE"; Flags: ignoreversion
Source: "..\VISE\vise.ini"; DestDir: "{app}\VISE"; Flags: onlyifdoesntexist uninsneveruninstall
Source: "..\VISE\plugins\vise-menu.asi"; DestDir: "{app}\VISE\plugins"; Flags: ignoreversion
Source: "..\VISE\plugins\vise-luau.asi"; DestDir: "{app}\VISE\plugins"; Flags: ignoreversion
Source: "..\VISE\profiles\*.json"; DestDir: "{app}\VISE\profiles"; Flags: ignoreversion
[Icons]
Name: "{userdesktop}\Mudskipper 1.6 Trial"; Filename: "{app}\Trial.exe"; WorkingDir: "{app}"; Tasks: desktop
Name: "{group}\Mudskipper 1.6 Trial"; Filename: "{app}\Trial.exe"; WorkingDir: "{app}"; Tasks: startmenu
Name: "{group}\Mudskipper"; Filename: "{app}\mudskipper.exe"; WorkingDir: "{app}"; Tasks: startmenu
[Run]
Filename: "{app}\Trial.exe"; Description: "Open the trial selector"; WorkingDir: "{app}"; Flags: postinstall nowait skipifsilent unchecked
[Code]
// 2026-12-17. Do not silently overwrite an ordinary launcher installation.
function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if (CurPageID = wpSelectDir) and FileExists(ExpandConstant('{app}\mudskipper.exe')) and
    (not FileExists(ExpandConstant('{app}\Build-details\launcher.sha256'))) then
  begin
    MsgBox('This folder already contains another Mudskipper build. Choose an empty folder to keep both copies.',mbInformation,MB_OK);
    Result := False;
  end;
end;
'@

[IO.File]::WriteAllText("$details\Trial.iss",$wizard,(New-Object System.Text.UTF8Encoding($false)))
& $compiler /Q "$details\Trial.iss"
if ($LASTEXITCODE -ne 0) { throw 'Inno Setup compilation failed.' }
Get-FileHash -LiteralPath "$target\Mudskipper-1.6-Setup.exe"
