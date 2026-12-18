@echo off
setlocal EnableExtensions DisableDelayedExpansion
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0packaging\Build-Local.ps1" -RevealInExplorer %*
exit /b %errorlevel%
