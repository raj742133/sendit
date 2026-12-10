@echo off
rem Double-click to install SendIt. Windows will ask for permission (needed for Program Files and the firewall rule).
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1"
