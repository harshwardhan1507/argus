<#
.SYNOPSIS
  Verify the installed Freefall App shortcut, offline demo and Stop button.

.DESCRIPTION
  Run on a disposable interactive Windows desktop after installing the MSI.
  The control checks operate only on the launched app. The demo uses a fresh
  profile and the built-in scripted model in Dry-run mode.
#>
param(
  [Parameter(Mandatory = $true)] [string] $Shortcut,
  [Parameter(Mandatory = $true)] [string] $Exe
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest
Add-Type -AssemblyName UIAutomationClient
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

public static class FreefallSmokeControls {
    const uint WM_CLOSE = 0x0010;
    const uint WM_COMMAND = 0x0111;

    [DllImport("user32.dll")]
    public static extern IntPtr GetDlgItem(IntPtr window, int id);

    [DllImport("user32.dll", EntryPoint = "PostMessageW", SetLastError = true)]
    static extern bool Post(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);

    static IntPtr Control(IntPtr window, int id) {
        IntPtr control = GetDlgItem(window, id);
        if (control == IntPtr.Zero) throw new InvalidOperationException("Cannot find control " + id);
        return control;
    }

    public static void Click(IntPtr window, int id) {
        // BN_CLICKED is zero, so wParam contains just the ID.
        if (!Post(window, WM_COMMAND, (IntPtr)id, Control(window, id)))
            throw new InvalidOperationException("Cannot invoke button " + id);
    }

    public static void Close(IntPtr window) {
        if (window != IntPtr.Zero) Post(window, WM_CLOSE, IntPtr.Zero, IntPtr.Zero);
    }
}
'@

function Wait-ForValue([string] $Description, [scriptblock] $Probe, [int] $PollMs = 100) {
  $Deadline = [DateTime]::UtcNow.AddSeconds(30)
  do {
    $Value = & $Probe
    if ($Value) { return $Value }
    Start-Sleep -Milliseconds $PollMs
  } while ([DateTime]::UtcNow -lt $Deadline)
  throw "Timed out waiting for $Description"
}

function Get-DesktopState([string] $BaseUrl) {
  Invoke-RestMethod -Method Get -Uri "$BaseUrl/api/state" -TimeoutSec 5
}

function Send-DesktopAction([string] $BaseUrl, [string] $Path, [hashtable] $Body = @{}) {
  $Params = @{
    Method = "Post"
    Uri = "$BaseUrl$Path"
    Headers = @{ Origin = $BaseUrl }
    TimeoutSec = 5
  }
  if ($Body.Count -gt 0) {
    $Params.ContentType = "application/x-www-form-urlencoded"
    $Params.Body = $Body
  }
  Invoke-RestMethod @Params | Out-Null
}

if (Get-Process -Name freefall-app -ErrorAction SilentlyContinue) { throw "A Freefall App process already exists" }
$Exe = (Resolve-Path -LiteralPath $Exe).ProviderPath
$Shortcut = (Resolve-Path -LiteralPath $Shortcut).ProviderPath
$Profile = [IO.Directory]::CreateTempSubdirectory("freefall-desktop-check-").FullName
$AppData = Join-Path $Profile "Freefall"
New-Item -ItemType Directory -Path $AppData | Out-Null
Set-Content -LiteralPath (Join-Path $AppData "app.txt") -Encoding utf8NoBOM -Value @("model=fake:demo", "mode=dry-run")

# The fake planner's first-token delay gives Stop a repeatable in-flight task.
$Environment = @{
  APPDATA = $Profile
  USERPROFILE = $Profile
  FREEFALL_DATA_DIR = Join-Path $Profile "brain"
  FREEFALL_DECIDER = "local"
  FREEFALL_FAKE_TTFT_MS = "7000"
}
$SavedEnvironment = @{}
$Process = $null
$MainWindow = [IntPtr]::Zero
$BaseUrl = $null
try {
  foreach ($Name in $Environment.Keys) {
    $SavedEnvironment[$Name] = [Environment]::GetEnvironmentVariable($Name, "Process")
    [Environment]::SetEnvironmentVariable($Name, $Environment[$Name], "Process")
  }
  Start-Process -FilePath $Shortcut
  $Process = Wait-ForValue "the installed application process" {
    Get-Process -Name freefall-app -ErrorAction SilentlyContinue |
      Where-Object { $_.Path -eq $Exe } | Select-Object -First 1
  }
  $Port = Wait-ForValue "the Freefall UI endpoint" {
    $Conn = Get-NetTCPConnection -OwningProcess $Process.Id -State Listen -ErrorAction SilentlyContinue |
      Where-Object { $_.LocalAddress -eq "127.0.0.1" } | Select-Object -First 1
    if ($Conn) { [int]$Conn.LocalPort }
  }
  $BaseUrl = "http://127.0.0.1:$Port"
  $State = Wait-ForValue "the desktop UI state" {
    try { Get-DesktopState $BaseUrl } catch { $null }
  }
  if ($State.talk_keys -cne "Ctrl+Shift+Space") { throw "The primary push-to-talk hotkey was not registered" }
  Start-Sleep -Milliseconds 750
  if (Get-CimInstance Win32_Process -Filter "Name='msedge.exe'" |
      Where-Object { $_.CommandLine -like "*--app=*$BaseUrl*" }) {
    throw "The first launch opened Settings instead of staying in the tray"
  }
  Write-Host "Start menu: launched quietly with Ctrl+Shift+Space registered"

  # An explicit second launch opens Settings in the existing tray instance.
  Start-Process -FilePath $Shortcut
  $ByProcess = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ProcessIdProperty, [int]$Process.Id)
  $Root = [Windows.Automation.AutomationElement]::RootElement
  $Window = Wait-ForValue "the Freefall App window" {
    $Root.FindAll([Windows.Automation.TreeScope]::Children, [Windows.Automation.Condition]::TrueCondition) |
      Where-Object {
        $_.Current.NativeWindowHandle -ne 0 -and
        $_.Current.ClassName -eq "Chrome_WidgetWin_1" -and
        $_.Current.Name -match "^Freefall(\s|$)"
      } |
      Where-Object {
        $Owner = Get-Process -Id $_.Current.ProcessId -ErrorAction SilentlyContinue
        $Owner -and $Owner.ProcessName -eq "msedge"
      } |
      Select-Object -First 1
  }
  $MainWindow = [IntPtr]$Window.Current.NativeWindowHandle
  Write-Host "Start menu: launched the installed Freefall App"

  if ($State.settings.model -cne "fake:demo") { throw "The desktop did not load the no-key demo model" }
  if ($State.settings.mode -cne "dry-run") {
    throw "The desktop did not load Dry-run mode"
  }
  Write-Host "Desktop settings: no-key demo and Dry-run mode"
  Send-DesktopAction $BaseUrl "/api/task" @{ text = "Run the offline installation demo" }
  $Consent = Wait-ForValue "the first-request recipient disclosure" {
    foreach ($Candidate in $Root.FindAll([Windows.Automation.TreeScope]::Children, $ByProcess)) {
      $Copy = $Candidate.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)
      if ($Copy | Where-Object { $_.Current.Name -like "*transcribes microphone audio on this computer*" }) { return $Candidate }
    }
  }
  [FreefallSmokeControls]::Click([IntPtr]$Consent.Current.NativeWindowHandle, 1)
  Write-Host "First-use recipient disclosure: shown and accepted"
  Wait-ForValue "the no-key demo completion" {
    $Log = @((Get-DesktopState $BaseUrl).history) -join "`n"
    $Log.Contains("This is a dry run.") -and $Log.Contains("Done: Run the offline installation demo")
  } | Out-Null
  Write-Host "No-key demo: completed in Dry-run mode"

  Send-DesktopAction $BaseUrl "/api/task" @{ text = "Stop the second offline demo" }
  Wait-ForValue "the second request to reach the brain" {
    @((Get-DesktopState $BaseUrl).history) -contains "> Stop the second offline demo"
  } | Out-Null
  $StopLatency = [Diagnostics.Stopwatch]::StartNew()
  Send-DesktopAction $BaseUrl "/api/stop"
  Wait-ForValue "the Stop status" {
    $Current = Get-DesktopState $BaseUrl
    $Current.status -ceq "Interrupted" -and $Current.state -in @("cancelled", "idle")
  } -PollMs 15 | Out-Null
  $StopLatency.Stop()
  if ($StopLatency.Elapsed.TotalMilliseconds -ge 200) {
    throw ("Stop status took {0:N0} ms (target: under 200 ms)" -f $StopLatency.Elapsed.TotalMilliseconds)
  }
  Write-Host ("Stop status: {0:N0} ms" -f $StopLatency.Elapsed.TotalMilliseconds)
  Start-Sleep -Seconds 8
  if (@((Get-DesktopState $BaseUrl).history) -contains "Done: Stop the second offline demo") {
    throw "The stopped request reported completion"
  }
  Send-DesktopAction $BaseUrl "/api/task" @{ text = "Run again after Stop" }
  Wait-ForValue "a fresh demo after Stop" {
    @((Get-DesktopState $BaseUrl).history) -contains "Done: Run again after Stop"
  } | Out-Null
  Write-Host "Stop: cancelled the in-flight demo and a subsequent request completed"
} catch {
  if ($BaseUrl) {
    try {
      $Current = Get-DesktopState $BaseUrl
      Write-Warning ("Desktop status: " + $Current.status + " (" + $Current.state + ")")
      Write-Warning ("Desktop demo history: " + (@($Current.history) -join " | "))
    } catch {
      Write-Warning "The desktop UI endpoint was unavailable for diagnostics"
    }
  }
  throw
} finally {
  if ($MainWindow -ne [IntPtr]::Zero) { [FreefallSmokeControls]::Close($MainWindow) }
  if ($Process) { Stop-Process -InputObject $Process -ErrorAction SilentlyContinue; $null = $Process.WaitForExit(5000) }
  foreach ($Name in $SavedEnvironment.Keys) {
    [Environment]::SetEnvironmentVariable($Name, $SavedEnvironment[$Name], "Process")
  }
}
