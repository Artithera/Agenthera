@echo off
rem Copyright (c) 2026 Artithera and Agenthera contributors.
rem Licensed under AGPL-3.0-only with additional terms under Section 7; see LICENSE and LICENSE-TERMS.md.
setlocal EnableExtensions DisableDelayedExpansion
title Agenthera - Update and Build
set "RESULT=1"

pushd "%~dp0" || goto failed
set "PUSHED=1"

echo.
echo ========================================
echo       Agenthera - Update and Build
echo ========================================
echo.

where git.exe >nul 2>&1
if errorlevel 1 (
    echo [ERROR] Git is not installed or is missing from PATH.
    goto failed
)
if exist "%USERPROFILE%\.cargo\bin\cargo.exe" set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
where cargo.exe >nul 2>&1
if errorlevel 1 (
    echo [ERROR] Cargo is not installed or is missing from PATH.
    goto failed
)

git rev-parse --is-inside-work-tree >nul 2>&1
if errorlevel 1 (
    echo [ERROR] This directory is not a Git working tree.
    goto failed
)
if not exist "Cargo.toml" (
    echo [ERROR] Cargo.toml is missing.
    goto failed
)

echo [1/2] Updating repository...
git pull --ff-only
if errorlevel 1 (
    echo [ERROR] Git pull failed. No build was attempted.
    goto failed
)

echo.
echo [2/2] Building release...
cargo build --release --locked
if errorlevel 1 (
    echo [ERROR] Release build failed.
    goto failed
)

echo.
echo [SUCCESS] Update and release build completed.
if exist "target\release\agenthera.exe" echo Executable: "%CD%\target\release\agenthera.exe"
set "RESULT=0"
goto finish

:failed
echo.
echo Operation stopped. Review the messages above.

:finish
if defined PUSHED popd
echo.
pause

if "%RESULT%"=="0" (
    echo.
    echo Launching Agenthera...
    start "" "C:\Users\Goby\Desktop\Projects\Agenthera\target\release\agenthera.exe"
)

endlocal & exit /b %RESULT%
