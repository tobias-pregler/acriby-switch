# Builds a release copy and installs it to %LOCALAPPDATA%\Programs\AcribySwitch, then starts it.
# A running installed copy is asked to quit first, as its Quit button does (matched by its exact
# path, never by name); it is stopped only if it hasn't gone within five seconds.
# Saved accounts live in Windows Credential Manager, so reinstalling keeps them.
# Run from the project root: powershell -File scripts\install.ps1
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
. .\scripts\env.ps1
cargo build --release --bin acriby-switch
if ($LASTEXITCODE -ne 0) { throw 'release build failed' }
$dest = Join-Path $env:LOCALAPPDATA 'Programs\AcribySwitch'
$exe = Join-Path $dest 'acriby-switch.exe'
New-Item -ItemType Directory -Force $dest | Out-Null
Add-Type -Namespace AcribySwitchInstall -Name Shell -MemberDefinition @'
[DllImport("shell32.dll", CharSet = CharSet.Unicode)] public static extern void SHChangeNotify(int e, uint f, string a, System.IntPtr b);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern System.IntPtr FindWindowW(string c, string t);
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(System.IntPtr h, out uint pid);
[DllImport("user32.dll")] public static extern bool PostMessageW(System.IntPtr h, uint m, System.IntPtr w, System.IntPtr l);
'@
$main = [AcribySwitchInstall.Shell]::FindWindowW('AcribySwitchTray', 'Local\AcribySwitchTray')
$mainPid = [uint32]0
if ($main -ne [IntPtr]::Zero) { [AcribySwitchInstall.Shell]::GetWindowThreadProcessId($main, [ref]$mainPid) | Out-Null }
$running = Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.Path -and $_.Path -ieq $exe }
foreach ($p in $running) {
    if ($p.Id -eq $mainPid) {
        Write-Host "Asking the installed Acriby Switch (PID $($p.Id)) to quit"
        [AcribySwitchInstall.Shell]::PostMessageW($main, 0x8007, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null  # WM_APP + 7
    }
    if (-not $p.WaitForExit(5000)) {
        Write-Host "Stopping installed Acriby Switch (PID $($p.Id))"
        Stop-Process -Id $p.Id
        $p.WaitForExit(5000) | Out-Null
    }
}
Copy-Item target\release\acriby-switch.exe $exe -Force
# Windows caches file icons by path; tell the shell this file changed.
[AcribySwitchInstall.Shell]::SHChangeNotify(0x00002000, 0x1005, $exe, [IntPtr]::Zero)  # SHCNE_UPDATEITEM, SHCNF_PATHW | SHCNF_FLUSH
# That alone leaves the old icon in Task Manager and Start: rebuild the shell's icon cache too.
[AcribySwitchInstall.Shell]::SHChangeNotify(0x08000000, 0x1000, $null, [IntPtr]::Zero)  # SHCNE_ASSOCCHANGED, SHCNF_FLUSH
$ie4uinit = Join-Path $env:SystemRoot 'System32\ie4uinit.exe'
# -show refreshes the shell's icons; -ClearIconCache drops the cached copies Task Manager and Start
# keep showing after an icon change. Neither restarts Explorer or opens a window.
if (Test-Path $ie4uinit) { & $ie4uinit -show; & $ie4uinit -ClearIconCache }
$started = Start-Process -FilePath $exe -PassThru
Write-Host "Installed $exe ($([math]::Round((Get-Item $exe).Length / 1KB)) KB), running as PID $($started.Id)"
Write-Host "Stop it with: Stop-Process -Id $($started.Id)   (or Quit Acriby Switch in its panel)"
