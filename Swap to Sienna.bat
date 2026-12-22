@echo off
rem  Restarts this PC into Sienna. Windows stays the normal choice: any other
rem  restart, or turning the PC off and on, goes back to Windows.
rem
rem      "Swap to Sienna.bat" remove      takes Sienna out of the PC's start-up
setlocal
cd /d "%~dp0"
if not exist "Sienna OS.exe" (
  echo.
  echo   "Sienna OS.exe" needs to be in the same folder as this file.
  echo.
  pause
  exit /b 1
)
rem  Changing how a PC starts needs administrator rights, so Windows asks first.
fltmc >nul 2>&1
if errorlevel 1 (
  set "SELF=%~f0"
  set "WHAT=%~1"
  powershell -NoProfile -Command "try { $a = @{ FilePath = $env:SELF; Verb = 'RunAs' }; if ($env:WHAT -eq 'remove') { $a.ArgumentList = 'remove' }; Start-Process @a } catch { Write-Host ''; Write-Host '  Windows did not get permission, so nothing was changed.'; Start-Sleep 4 }"
  exit /b
)
start "" /b /wait "Sienna OS.exe" --swap %1
