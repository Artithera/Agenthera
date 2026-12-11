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
set "UPDATE_MODE=pull"
git for-each-ref --format="%%(HEAD) %%(upstream)" refs/heads/codex/ | findstr /b /l /c:"* refs/remotes/origin/codex/" >nul
if errorlevel 1 goto update

rem Refresh remote tracking refs before deciding whether the upstream is gone.
git fetch --prune origin "refs/heads/codex/*:refs/remotes/origin/codex/*" "refs/heads/main:refs/remotes/origin/main"
if errorlevel 1 goto update_failed
set "UPDATE_MODE=tracked"
git rev-parse --verify --quiet "@{upstream}" >nul
if not errorlevel 1 goto update

rem Only leave a completed branch when both local tips are already on main.
git merge-base --is-ancestor HEAD refs/remotes/origin/main
if errorlevel 1 goto manual
git merge-base --is-ancestor refs/heads/main refs/remotes/origin/main
if errorlevel 1 goto manual
rem A successful status adds exactly one sentinel line after any changes.
set "CLEAN="
for /f "delims=" %%F in ('git status --porcelain -unormal ^&^& echo clean') do (
    if defined CLEAN goto manual
    if not "%%F"=="clean" goto manual
    set "CLEAN=1"
)
if not defined CLEAN goto update_failed
set "UPDATE_MODE=recover"

:update
rem Read the rest of the successful path before Git can replace this batch file.
(
if "%UPDATE_MODE%"=="recover" (
    echo The tracked branch was removed after merge. Returning to main...
    git switch --no-overwrite-ignore main
    if errorlevel 1 goto update_failed
    git merge --ff-only refs/remotes/origin/main
) else if "%UPDATE_MODE%"=="tracked" (
    git merge --ff-only "@{upstream}"
) else (
    git pull --ff-only
)
if errorlevel 1 goto update_failed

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
)

:manual
echo [ERROR] The tracked branch is missing. Check local changes and unmerged commits.
echo Run git status and review the branches before switching to main.
goto failed

:update_failed
echo [ERROR] Git update failed. No build was attempted.

:failed
echo.
echo Operation stopped. Review the messages above.

:finish
if defined PUSHED popd
echo.
pause
endlocal & exit /b %RESULT%
