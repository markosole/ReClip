@echo off
setlocal EnableExtensions DisableDelayedExpansion
pushd "%~dp0" || exit /b 1

cargo clean --profile dev --target-dir target
set "CLEAN_DEV_EXIT=%errorlevel%"

popd
exit /b %CLEAN_DEV_EXIT%
