@echo off
setlocal
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0packaging\Build-Msix.ps1" -RevealInExplorer %*
exit /b %errorlevel%
