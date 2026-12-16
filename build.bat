@echo off
setlocal EnableExtensions
cd /d "%~dp0"

title VaM Manager Build

echo ============================================
echo   VaM Manager Build Script
echo ============================================
echo.

rem Make cargo available when launched by double-click.
if exist "%USERPROFILE%\.cargo\bin" set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"

where npm >nul 2>nul
if errorlevel 1 (
  echo [ERROR] npm not found. Install Node.js and run this script again.
  goto :fail
)

where cargo >nul 2>nul
if errorlevel 1 (
  echo [ERROR] cargo not found. Install the Rust toolchain and run this script again.
  goto :fail
)

rem Deploy folder for the built exe. Override by setting DST_DIR before running this script.
if not defined DST_DIR set "DST_DIR=%LOCALAPPDATA%\VaM Manager\"
set "TARGET_EXE=%DST_DIR%vam-manager.exe"
set "DIALOG=%CD%\scripts\build-dialog.ps1"
set "SKIP_COPY="

rem ---- Select build mode: release (no console) or debug (console + debug info) ----
set "BUILD_KIND="
if /I "%~1"=="debug" set "BUILD_KIND=debug"
if /I "%~1"=="release" set "BUILD_KIND=release"
if defined BUILD_KIND goto :mode_ready

echo [INFO] Choosing build version...
powershell -NoProfile -ExecutionPolicy Bypass -File "%DIALOG%" -Mode build
set "CHOICE=%errorlevel%"
if "%CHOICE%"=="0" set "BUILD_KIND=release"
if "%CHOICE%"=="1" set "BUILD_KIND=debug"
if not defined BUILD_KIND goto :cancelled

:mode_ready
if /I "%BUILD_KIND%"=="debug" (
  set "SRC_EXE=%CD%\src-tauri\target\debug\vam-manager.exe"
) else (
  set "SRC_EXE=%CD%\src-tauri\target\release\vam-manager.exe"
)

rem ---- Ask before building when the app is already running ----
set "RUNNING="
tasklist /FI "IMAGENAME eq vam-manager.exe" 2>nul | find /I "vam-manager.exe" >nul
if not errorlevel 1 set "RUNNING=1"

if not defined RUNNING goto :deps

echo [INFO] VaM Manager is running. Asking whether to stop it...
powershell -NoProfile -ExecutionPolicy Bypass -File "%DIALOG%" -Mode running
set "CHOICE=%errorlevel%"

if "%CHOICE%"=="3" (
  echo [INFO] Build cancelled by user.
  goto :cancelled
)

if "%CHOICE%"=="1" (
  echo [INFO] VaM Manager keeps running. Copy to the game folder will be skipped.
  set "SKIP_COPY=1"
  goto :deps
)

echo [INFO] Stopping vam-manager.exe...
taskkill /F /IM vam-manager.exe >nul 2>nul
timeout /t 1 /nobreak >nul
goto :deps

:deps
echo.
echo [1/3] Installing / updating frontend dependencies...
call npm install
if errorlevel 1 goto :fail

echo.
if /I "%BUILD_KIND%"=="debug" (
  echo [2/3] Building debug version - console window, debug info, diagnostics...
  call npm run tauri build -- --debug --no-bundle
) else (
  echo [2/3] Building release version - no console, trimmed memory...
  call npm run tauri build
)
if errorlevel 1 goto :fail

if defined SKIP_COPY (
  echo.
  echo [3/3] Skipped copying: VaM Manager is still running.
  goto :build_done
)

echo.
echo [3/3] Copying vam-manager.exe to game folder %DST_DIR%
if not exist "%DST_DIR%" mkdir "%DST_DIR%" >nul 2>nul
copy /Y "%SRC_EXE%" "%TARGET_EXE%" >nul
if errorlevel 1 (
  echo [ERROR] Failed to copy vam-manager.exe.
  echo         Make sure VaM Manager is closed, then run this script again.
  goto :fail
)

:build_done
echo.
echo ============================================
echo   Build finished (%BUILD_KIND%)
echo ============================================
if /I "%BUILD_KIND%"=="debug" (
  echo   Standalone debug exe:
  echo   %SRC_EXE%
  echo.
  echo   Bundle: skipped for debug build
) else (
  echo   Standalone exe:
  echo   %SRC_EXE%
  echo.
  echo   MSI bundle:
  echo   %CD%\src-tauri\target\release\bundle\msi
  echo   NSIS bundle:
  echo   %CD%\src-tauri\target\release\bundle\nsis
)
echo.

if defined SKIP_COPY goto :end
if not exist "%TARGET_EXE%" goto :end

rem ---- Ask whether to launch the freshly copied build ----
powershell -NoProfile -ExecutionPolicy Bypass -File "%DIALOG%" -Mode run
if errorlevel 1 goto :end

echo [INFO] Starting VaM Manager...
start "" "%TARGET_EXE%"

:end
echo.
pause
exit /b 0

:cancelled
echo.
echo [CANCELLED] Build was cancelled.
pause
exit /b 1

:fail
echo.
echo [FAILED] Build did not complete. See the error messages above.
pause
exit /b 1
