@echo off
setlocal
chcp 65001 >nul
title LocalEgress one-click uninstall

set "TARGET=%ProgramData%\LocalEgress"
if not exist "%TARGET%\bin\app\LocalEgress.exe" (
  echo LocalEgress is not installed at %TARGET%
  pause
  exit /b 1
)

powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "Start-Process -FilePath '%TARGET%\bin\app\LocalEgress.exe' -ArgumentList 'uninstall' -Verb RunAs -Wait"
echo.
echo Uninstall command finished.
pause
