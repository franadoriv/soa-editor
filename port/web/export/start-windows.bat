@echo off
rem Starts a small server for this folder on this computer and opens the game in the browser.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0serve.ps1"
pause
