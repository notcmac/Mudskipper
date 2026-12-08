@echo off
rem Starts the game through Mudskipper with the settings of scripts\play.ps1 -Fast -Stream.
rem Put mudskipper.exe and the mudskipper-*.cmd files in the game's folder (next to
rem MicrosoftGame.config and the game's executable) and run this. A log is written to
rem mudskipper-logs\. (2026-12-08: the executable is read from the package manifest,
rem MicrosoftGame.config, no longer named here: the repo names no game file.)
rem   mudskipper-play.cmd raytracing    also turns the title's ray tracing on (slower)
rem   mudskipper-play.cmd fsr3          AMD's PC upscaler, FSR 3.1, in place of the title's own
rem                                  (3840x2160 out; add balanced or performance for less in
rem                                  than quality's 2560x1440). Upscaling only (frame
rem                                  generation: framegen). Needs AMD's DLL: see
rem                                  mudskipper-settings.cmd.
rem   mudskipper-play.cmd fsr4          the same with FSR 4 where the card has it (else FSR 3.1)
rem   mudskipper-play.cmd fsr3 framegen AMD's FSR frame generation on top (with fsr3 or fsr4):
rem                                  a frame made between each two of the game's. Needs
rem                                  amd_fidelityfx_framegeneration_dx12.dll next to the
rem                                  upscaler's DLL (AMD FSR SDK 2.4.0, Kits\FidelityFX\
rem                                  signedbin); without it, upscaling only (the log says
rem                                  so). The menu (F1, Game settings) turns it on and off.
rem                                  The game's HUD is kept out of interpolation.
rem   mudskipper-play.cmd borderless    the whole screen without a frame, the picture at its own
rem                                  size in the middle (black sides on a wider screen)
rem   Streaming goes through the software page table by default, as scripts\play.ps1 does
rem   (MUD_SOFT_PAGES=1 with the title's maps, the wide clamp batches and joined sends played with it).
rem   mudskipper-play.cmd nosoftpages   the streaming of the build of 2026-11-27 11:55 instead
rem                                  (docs/streaming-paths.md); "softpages" is still accepted.
rem The words go together in any order: mudskipper-play.cmd fsr3 balanced borderless
setlocal
if not exist "%~dp0mudskipper.exe" (
    echo mudskipper.exe is not in this folder.
    pause
    exit /b 1
)
rem The game's executable, as the package manifest names it (2026-12-08).
set "GAME_EXE="
if exist "%~dp0MicrosoftGame.config" for /f "usebackq delims=" %%e in (`powershell -NoProfile -Command "$n = ([xml](Get-Content -LiteralPath '%~dp0MicrosoftGame.config')).SelectSingleNode('//*[local-name()=''Executable'']'); if ($n) { $n.GetAttribute('Name') }"`) do set "GAME_EXE=%%e"
if not defined GAME_EXE (
    echo MicrosoftGame.config is not in this folder: put these files in the game's folder.
    pause
    exit /b 1
)
if not exist "%~dp0%GAME_EXE%" (
    echo The game's executable, %GAME_EXE%, is not in this folder: put these files in the game's folder.
    pause
    exit /b 1
)
call "%~dp0mudskipper-settings.cmd"
set "FSR_PROFILE=quality"
set "MUD_FSR_VERSION="
set "MUD_FSR_4K="
set "MUD_FSR_FRAMEGEN="
set "SOFT_PAGES=1"
:words
if "%~1"=="" goto words_done
if /i "%~1"=="raytracing" set MUD_BVH_BUILDER=1
if /i "%~1"=="borderless" set MUD_BORDERLESS=1
if /i "%~1"=="softpages" set "SOFT_PAGES=1"
if /i "%~1"=="nosoftpages" set "SOFT_PAGES="
if /i "%~1"=="fsr3" set "MUD_FSR_VERSION=3"
if /i "%~1"=="fsr4" set "MUD_FSR_VERSION=4"
if /i "%~1"=="framegen" set "MUD_FSR_FRAMEGEN=1"
if /i "%~1"=="quality" set "FSR_PROFILE=quality"
if /i "%~1"=="balanced" set "FSR_PROFILE=balanced"
if /i "%~1"=="performance" set "FSR_PROFILE=performance"
rem /1: %0 (this file's folder, %~dp0) stays.
shift /1
goto words
:words_done
if not defined SOFT_PAGES goto soft_done
set MUD_SOFT_PAGES=1
set MUD_SOFT_TITLE_MAPS=2
set MUD_SOFT_WRITE_PAGES=1
set MUD_INDIRECT_BATCH_WIDE=1
set MUD_CLAMP_SCAN=1
set MUD_JOIN_SEND=1
echo Streaming through the software page table (softpages)
:soft_done
if not defined MUD_FSR_VERSION goto fsr_done
set "MUD_FSR_4K=%FSR_PROFILE%"
if defined MUD_FIDELITYFX_DIR echo FSR %MUD_FSR_VERSION% %FSR_PROFILE%, AMD's DLL from %MUD_FIDELITYFX_DIR%
if not defined MUD_FIDELITYFX_DIR echo FSR %MUD_FSR_VERSION% %FSR_PROFILE%: AMD's DLL's folder from mudskipper.toml [paths].fidelityfx_dir, see mudskipper-settings.cmd
if defined MUD_FSR_FRAMEGEN echo Frame generation on (needs amd_fidelityfx_framegeneration_dx12.dll in the same folder)
:fsr_done
if defined MUD_FSR_FRAMEGEN if not defined MUD_FSR_4K (
    echo framegen needs fsr3 or fsr4: frame generation takes the PC upscaler's depth and motion vectors.
    pause
    exit /b 1
)

for /f %%i in ('powershell -NoProfile -Command "Get-Date -Format yyyyMMdd-HHmmss"') do set "STAMP=%%i"
if not exist "%~dp0mudskipper-logs" mkdir "%~dp0mudskipper-logs"
set "MUD_LOG_FILE=%~dp0mudskipper-logs\play-%STAMP%.log"
if defined SOFT_PAGES set "MUD_LOG_FILE=%~dp0mudskipper-logs\play-%STAMP%-softpages.log"
echo Log: %MUD_LOG_FILE%

pushd "%~dp0"
"%~dp0mudskipper.exe" run "%~dp0%GAME_EXE%" --execute
set "CODE=%ERRORLEVEL%"
popd
echo mudskipper.exe ended with code %CODE% (0 is normal).
>>"%MUD_LOG_FILE%" echo mudskipper-play.cmd: mudskipper.exe exited with %CODE%
pause
endlocal
