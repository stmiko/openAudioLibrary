@echo off
setlocal

set "GIT_BASH=%ProgramFiles%\Git\bin\bash.exe"
if not exist "%GIT_BASH%" set "GIT_BASH=%ProgramFiles(x86)%\Git\bin\bash.exe"
if not exist "%GIT_BASH%" (
    echo Fehler: Git Bash wurde nicht gefunden. Bitte Git fuer Windows installieren. 1>&2
    exit /b 1
)

"%GIT_BASH%" --login "%~dp0git_deploy.sh"
exit /b %ERRORLEVEL%
