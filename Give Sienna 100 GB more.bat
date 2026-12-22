@echo off
rem  Takes 100 GB from C: and gives it to Sienna, for your files, games and
rem  Windows programs there. It explains everything first, and only starts when
rem  you type yes. Your files on C: stay.
setlocal
cd /d "%~dp0"
if not exist "Sienna OS.exe" (
  echo.
  echo   "Sienna OS.exe" needs to be in the same folder as this file.
  echo.
  pause
  exit /b 1
)
rem  Changing the size of a drive needs administrator rights, so Windows asks first.
fltmc >nul 2>&1
if errorlevel 1 (
  set "SELF=%~f0"
  powershell -NoProfile -Command "try { Start-Process -FilePath $env:SELF -Verb RunAs } catch { Write-Host ''; Write-Host '  Windows did not get permission, so nothing was changed.'; Start-Sleep 4 }"
  exit /b
)
start "" /b /wait "Sienna OS.exe" --more
