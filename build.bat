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

tasklist /FI "IMAGENAME eq vam-manager.exe" 2>nul | find /I "vam-manager.exe" >nul
if not errorlevel 1 (
  echo [WARN] VaM Manager is running. Close it before building.
  echo        Press any key to continue...
  pause >nul
)

echo [1/2] Installing / updating frontend dependencies...
call npm install
if errorlevel 1 goto :fail

echo.
echo [2/2] Building release version (first build may take several minutes)...
call npm run tauri build
if errorlevel 1 goto :fail

echo.
echo ============================================
echo   Build finished
echo ============================================
echo   Standalone exe:
echo   %CD%\src-tauri\target\release\vam-manager.exe
echo.
echo   MSI bundle:
echo   %CD%\src-tauri\target\release\bundle\msi
echo   NSIS bundle:
echo   %CD%\src-tauri\target\release\bundle\nsis
echo.
@REM  if exist "%CD%\src-tauri\target\release\bundle\nsis" (
@REM    start "" explorer "%CD%\src-tauri\target\release\bundle\nsis"
@REM  ) else (
@REM    start "" explorer "%CD%\src-tauri\target\release"
@REM  )
pause
exit /b 0

:fail
echo.
echo [FAILED] Build did not complete. See the error messages above.
pause
exit /b 1
