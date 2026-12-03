@echo off
setlocal
REM Windows double-click / cmd.exe entry point for dev.ps1.
REM -ExecutionPolicy Bypass applies only to this PowerShell invocation.
powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%~dp0dev.ps1" %*
set "EXIT_CODE=%ERRORLEVEL%"
endlocal & exit /b %EXIT_CODE%
