@echo off
rem Optional, once: translates every shader of the game ahead of time, so the
rem first play does not stop to translate them. Takes a few minutes and uses
rem every core. Run it from the game's folder, like mudskipper-play.cmd.
setlocal
if not exist "%~dp0mudskipper.exe" (
    echo mudskipper.exe is not in this folder.
    pause
    exit /b 1
)
call "%~dp0mudskipper-settings.cmd"
pushd "%~dp0"
"%~dp0mudskipper.exe" shaders
popd
echo Done. Now run mudskipper-play.cmd.
pause
endlocal
