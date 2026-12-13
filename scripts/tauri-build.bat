@echo off
call "D:\Devlop\Microsoft\VisualStudio\18\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul
set PATH=%USERPROFILE%\.cargo\bin;%PATH%
cd /d E:\project\Ai\qcode\vam
npm run tauri build %*
