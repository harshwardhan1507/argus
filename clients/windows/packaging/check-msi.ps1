<#
.SYNOPSIS
  Install the built ARGUS MSI, check what a user sees, then remove it.

.DESCRIPTION
  For a throwaway Windows machine (the msi CI job), run as administrator. It
  installs the MSI silently and checks:
  - Apps and features lists ARGUS (an uninstall entry named ARGUS, with
    its version, publisher, and uninstall command);
  - the Start menu entries "ARGUS" and "ARGUS App" point at the command
    launcher and the desktop app in the install folder;
  - the installed files are there, and the installed brain imports, with the
    parts of pywin32 that mcp uses;
  - bin\ is on the machine PATH, and argus, argus-brain.cmd and
    argus-windows.exe found by name there are the installed ones;
  - removing it takes away the entry, the Start menu entries, the folder and
    the PATH entry.
  Both msiexec logs are written next to the MSI.

.EXAMPLE
  pwsh clients/windows/packaging/check-msi.ps1 -Msi clients/windows/packaging/out/ARGUS-0.3.1-x64.msi
#>
param(
  [Parameter(Mandatory = $true)] [string] $Msi,
  # Default: the version in the file name build-msi.ps1 gives it.
  [string] $Version = "",
  # Requires an interactive desktop for the installed app's smoke test.
  [switch] $CheckDesktop
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$Msi = (Resolve-Path -LiteralPath $Msi).Path
if (-not $Version) {
  if ((Split-Path -Leaf $Msi) -notmatch '^ARGUS-(\d+\.\d+\.\d+)-x64\.msi$') { throw "pass -Version: no version in the file name $Msi" }
  $Version = $Matches[1]
}
$Logs = Split-Path -Parent $Msi
$InstallDir = Join-Path $env:ProgramFiles "ARGUS"
$StartMenu = Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs"
$Shortcuts = [ordered]@{
  "ARGUS" = "argus.cmd"
  "ARGUS App" = "bin\argus-app.exe"
}
$UninstallKeys = @(
  "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*",
  "HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*"
)

function Get-AppsEntry {
  @(Get-ItemProperty -Path $UninstallKeys -ErrorAction SilentlyContinue |
    Where-Object { $_.PSObject.Properties["DisplayName"] -and $_.DisplayName -ceq "ARGUS" })
}

function Invoke-Msiexec([string[]] $Arguments) {
  $p = Start-Process -FilePath "msiexec.exe" -ArgumentList $Arguments -Wait -PassThru
  # 3010: done, a restart is needed to finish; 1641: done, a restart was started.
  if ($p.ExitCode -notin @(0, 3010, 1641)) { throw "msiexec $($Arguments -join ' ') exited with $($p.ExitCode)" }
}

if (Get-AppsEntry) { throw "ARGUS is already installed on this machine; this check needs a clean one" }

Write-Host "install"
Invoke-Msiexec @("/i", "`"$Msi`"", "/qn", "/norestart", "/l*v", "`"$(Join-Path $Logs 'install.log')`"")

$Entry = @(Get-AppsEntry)
if ($Entry.Count -ne 1) { throw "Apps and features: expected one ARGUS entry, found $($Entry.Count)" }
$Entry = $Entry[0]
if ($Entry.DisplayVersion -ne $Version) { throw "Apps and features: version $($Entry.DisplayVersion), expected $Version" }
if ($Entry.Publisher -ne "ARGUS") { throw "Apps and features: publisher '$($Entry.Publisher)'" }
if (-not ($Entry.UninstallString -match "MsiExec\.exe")) { throw "Apps and features: no uninstall command ($($Entry.UninstallString))" }
Write-Host "Apps and features: $($Entry.DisplayName) $($Entry.DisplayVersion)"

foreach ($f in @("argus.cmd", "argus-brain.cmd", "bin\argus.cmd", "bin\argus-brain.cmd", "bin\argus-windows.exe", "bin\argus-app.exe", "brain\python\python.exe", "LICENSE.txt")) {
  if (-not (Test-Path -LiteralPath (Join-Path $InstallDir $f))) { throw "missing after install: $f" }
}

# What a user types in a new CMD window finds all commands on PATH. A new
# terminal reads PATH from the registry; this process still has the old one.
# The installer adds bin\ to the machine PATH (System="yes"), and the
# uninstall takes it away again.
function Get-MachinePathEntries {
  @(([Environment]::GetEnvironmentVariable("Path", "Machine") + "") -split ";" |
    Where-Object { $_ } | ForEach-Object { $_.TrimEnd("\") })
}
$BinDir = Join-Path $InstallDir "bin"
if ((Get-MachinePathEntries) -notcontains $BinDir) { throw "machine PATH is missing $BinDir" }
# cmd.exe and where.exe look in the current folder before PATH: run from one
# with no launcher in it, so only the installed copy can answer.
Push-Location -LiteralPath $env:TEMP
$OldPath = $env:Path
$env:Path = [Environment]::GetEnvironmentVariable("Path", "Machine") + ";" + [Environment]::GetEnvironmentVariable("Path", "User")
try {
  foreach ($Name in @("argus.cmd", "argus-brain.cmd", "argus-windows.exe")) {
    $Found = @(& where.exe $Name 2>$null)
    if ($LASTEXITCODE -ne 0 -or -not $Found) { throw "$Name is not on PATH after install" }
    $Want = Join-Path $BinDir $Name
    if ($Found[0].Trim() -ne $Want) { throw "$Name resolves to '$($Found[0])', expected '$Want'" }
    Write-Host "on PATH: $Name -> $($Found[0])"
  }
  # Check that `argus` resolves on PATH without the .cmd extension.
  $ArgusCmd = @(& where.exe argus 2>$null)
  if ($LASTEXITCODE -ne 0 -or -not $ArgusCmd -or $ArgusCmd[0].Trim() -ne (Join-Path $BinDir "argus.cmd")) {
    throw "argus does not resolve to $(Join-Path $BinDir 'argus.cmd') on PATH"
  }
  Write-Host "on PATH: argus -> $($ArgusCmd[0])"
  # By name, through the bin\ launcher, to the brain: it answers --help.
  $Help = & cmd.exe /d /c "argus-brain.cmd --help" | Out-String
  if ($LASTEXITCODE -ne 0 -or $Help -notmatch "usage") { throw "argus-brain.cmd --help by name failed: $Help" }
  Write-Host "argus-brain.cmd by name: starts the brain"
  # Check argus-windows.exe CLI responds to --help.
  $ClientHelp = & argus-windows.exe --help 2>&1 | Out-String
  if ($LASTEXITCODE -ne 0 -or $ClientHelp -notmatch "usage|argus-windows|freefall-windows") {
    throw "argus-windows.exe --help failed: $ClientHelp"
  }
  Write-Host "argus-windows.exe --help: ok"
} finally {
  $env:Path = $OldPath
  Pop-Location
}
# The launchers keep CRLF line ends (cmd can miss a goto label in LF-only files).
foreach ($Cmd in @("argus.cmd", "argus-brain.cmd", "bin\argus.cmd", "bin\argus-brain.cmd")) {
  $Launcher = [IO.File]::ReadAllText((Join-Path $InstallDir $Cmd))
  if ($Launcher -match "[^\r]`n") { throw "$Cmd was installed with LF-only line ends" }
}

$Shell = New-Object -ComObject WScript.Shell
foreach ($Name in $Shortcuts.Keys) {
  $Shortcut = Join-Path $StartMenu "$Name.lnk"
  if (-not (Test-Path -LiteralPath $Shortcut)) { throw "no Start menu entry at $Shortcut" }
  $Link = $Shell.CreateShortcut($Shortcut)
  $Want = Join-Path $InstallDir $Shortcuts[$Name]
  if ($Link.TargetPath -ne $Want) { throw "the Start menu entry $Name points at '$($Link.TargetPath)', expected '$Want'" }
  Write-Host "Start menu: $Name -> $($Link.TargetPath)"
}

$Python = Join-Path $InstallDir "brain\python\python.exe"
& $Python -I -B -c "import freefall.cli, pywintypes, win32api, win32con, win32job, mcp.os.win32.utilities; print('installed brain imports')"
if ($LASTEXITCODE -ne 0) { throw "the installed brain does not import" }

try {
  if ($CheckDesktop) {
    & (Join-Path $PSScriptRoot "check-desktop.ps1") `
      -Shortcut (Join-Path $StartMenu "ARGUS App.lnk") `
      -Exe (Join-Path $BinDir "argus-app.exe")
  }
} finally {
  Write-Host "uninstall"
  Invoke-Msiexec @("/x", "`"$Msi`"", "/qn", "/norestart", "/l*v", "`"$(Join-Path $Logs 'uninstall.log')`"")
}
if (Get-AppsEntry) { throw "Apps and features still lists ARGUS after uninstall" }
foreach ($Name in $Shortcuts.Keys) {
  if (Test-Path -LiteralPath (Join-Path $StartMenu "$Name.lnk")) { throw "the Start menu entry $Name is still there after uninstall" }
}
if (Test-Path -LiteralPath $InstallDir) { throw "$InstallDir is still there after uninstall" }
if ((Get-MachinePathEntries) -contains $BinDir) { throw "machine PATH still has $BinDir after uninstall" }
Write-Host "install check: PASS"
