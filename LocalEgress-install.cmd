@echo off
setlocal
chcp 65001 >nul
title LocalEgress one-click install

powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0install-local.ps1"
set "RC=%ERRORLEVEL%"

if not "%RC%"=="0" (
  echo.
  echo Install failed. Exit code: %RC%
  echo Log: %TEMP%\LocalEgress-install.log
  echo.
  pause
  exit /b %RC%
)

echo.
echo Install complete. LocalEgress is running from C:\ProgramData\LocalEgress.
echo This window will close in 5 seconds.
timeout /t 5 >nul
exit /b 0
