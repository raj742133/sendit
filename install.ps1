# SendIt installer. Run via Install.cmd (double-click) or: powershell -ExecutionPolicy Bypass -File install.ps1
# Installs to C:\Program Files\SendIt, adds a Start menu shortcut, a Windows Firewall rule
# (inbound, local subnet only) and an entry in Settings > Apps so it can be uninstalled.
param([switch]$Uninstall)

$ErrorActionPreference = 'Stop'
$name = 'SendIt'
$dest = Join-Path $env:ProgramFiles $name
$exeDest = Join-Path $dest 'SendIt.exe'
$lnk = Join-Path ([Environment]::GetFolderPath('CommonPrograms')) 'SendIt.lnk'
$reg = 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\SendIt'

# Needs admin (Program Files + firewall). Re-launch elevated; Windows shows its own prompt.
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $admin) {
  $argList = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"")
  if ($Uninstall) { $argList += '-Uninstall' }
  Start-Process powershell -Verb RunAs -ArgumentList $argList
  exit
}

function Stop-App { Get-Process -Name SendIt -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep -Milliseconds 600 }

try {
  if ($Uninstall) {
    Stop-App
    netsh advfirewall firewall delete rule name="SendIt" | Out-Null
    Remove-Item $lnk -Force -ErrorAction SilentlyContinue
    Remove-Item $reg -Recurse -Force -ErrorAction SilentlyContinue
    # Remove the program folder last: this script may be running from inside it.
    Start-Process cmd -WindowStyle Hidden -ArgumentList '/c', "timeout /t 2 /nobreak >nul & rmdir /s /q `"$dest`""
    Write-Host 'SendIt removed. Your received files and settings were left alone.'
    Start-Sleep -Seconds 2
    exit
  }

  $src = Join-Path $PSScriptRoot 'dist\SendIt.exe'
  if (-not (Test-Path $src)) { $src = Join-Path $PSScriptRoot 'SendIt.exe' }
  if (-not (Test-Path $src)) { throw "SendIt.exe not found next to this script (looked in dist\ and the script folder)." }

  Stop-App
  New-Item -ItemType Directory -Force -Path $dest | Out-Null
  Copy-Item $src $exeDest -Force
  Copy-Item $PSCommandPath (Join-Path $dest 'install.ps1') -Force

  netsh advfirewall firewall delete rule name="SendIt" | Out-Null
  netsh advfirewall firewall add rule name="SendIt" dir=in action=allow program="$exeDest" enable=yes profile=any remoteip=LocalSubnet | Out-Null

  $sh = New-Object -ComObject WScript.Shell
  $s = $sh.CreateShortcut($lnk)
  $s.TargetPath = $exeDest
  $s.WorkingDirectory = $dest
  $s.Description = 'Send files between your laptops over the same Wi-Fi'
  $s.Save()

  New-Item -Path $reg -Force | Out-Null
  $v = (Get-Item $exeDest).VersionInfo.ProductVersion
  Set-ItemProperty $reg DisplayName 'SendIt'
  Set-ItemProperty $reg DisplayVersion $(if ($v) { $v } else { '1.0.0' })
  Set-ItemProperty $reg Publisher 'SendIt'
  Set-ItemProperty $reg DisplayIcon $exeDest
  Set-ItemProperty $reg InstallLocation $dest
  Set-ItemProperty $reg UninstallString "powershell -NoProfile -ExecutionPolicy Bypass -File `"$(Join-Path $dest 'install.ps1')`" -Uninstall"
  Set-ItemProperty $reg NoModify 1 -Type DWord
  Set-ItemProperty $reg NoRepair 1 -Type DWord

  Write-Host "Installed to $dest. Starting SendIt..."
  Start-Process $exeDest
  Start-Sleep -Seconds 2
} catch {
  Write-Host "Failed: $($_.Exception.Message)" -ForegroundColor Red
  Read-Host 'Press Enter to close'
  exit 1
}
