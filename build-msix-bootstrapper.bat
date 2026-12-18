@echo off
setlocal EnableExtensions DisableDelayedExpansion
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0packaging\msix-bootstrapper\Build-Bootstrapper.ps1" -RevealInExplorer %*
exit /b %errorlevel%
