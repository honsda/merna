@echo off
setlocal
rem merna installer: copies merna.exe, merna-gui.exe and the example assets into
rem %LOCALAPPDATA%\Programs\merna, puts that folder first on the user PATH, adds a Start Menu
rem shortcut and registers an uninstall entry. Pass --dir DIR, --no-path or --no-shortcut to
rem change what it does; MERNA_NO_PAUSE=1 skips the final pause.
set "EXE=%~dp0merna.exe"
if not exist "%EXE%" set "EXE=%~dp0target\release\merna.exe"
if not exist "%EXE%" (
  echo merna.exe was not found next to install.cmd or in target\release.
  echo Build it first with: cargo build --release
  set "RC=1"
  goto done
)
"%EXE%" install %*
set "RC=%ERRORLEVEL%"
:done
if not defined MERNA_NO_PAUSE pause
exit /b %RC%
