# Opt-in Windows smoke test. Uses only temporary players and an isolated profile.
$ErrorActionPreference = 'Stop'
$source = (Resolve-Path "$PSScriptRoot\..\target\release\pearlite.exe").Path
$mutex = $null
if ([Threading.Mutex]::TryOpenExisting('Local\PearLiteNative.Instance.1', [ref]$mutex)) {
    $mutex.Dispose()
    throw 'Close PearLite before running this test.'
}
$root = Join-Path ([IO.Path]::GetTempPath()) "PearLite test $([Guid]::NewGuid())"
$player = Join-Path $root 'Test Player.exe'
$profileDir = Join-Path $root 'PearLiteNative'
$staging = Join-Path $root '.pearlite-update-000000000000002a'
$worker = Join-Path $staging 'Test Player.exe'
$next = Join-Path $staging 'new.bin'
$original = $env:LOCALAPPDATA
if (-not ('PearTestWindows' -as [type])) {
    Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class PearTestWindows {
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    public static extern IntPtr FindWindow(string cls, IntPtr title);
    [DllImport("user32.dll")]
    public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out int pid);
    [DllImport("user32.dll")]
    public static extern bool PostMessage(IntPtr hwnd, uint msg, IntPtr w, IntPtr l);
}
"@
}
function Get-TestWindow {
    $handle = [PearTestWindows]::FindWindow('PearLiteNative.Window.1', 0)
    $processId = 0
    [void][PearTestWindows]::GetWindowThreadProcessId($handle, [ref]$processId)
    if ($processId) {
        $process = Get-Process -Id $processId -ErrorAction SilentlyContinue
        if ($process.Path -eq $player) { return $process }
    }
}
function Wait-TestWindow {
    for ($i = 0; $i -lt 100; $i++) {
        $window = Get-TestWindow
        if ($window) { return $window }
        Start-Sleep -Milliseconds 100
    }
    throw 'Isolated player did not open'
}
function Close-TestWindow($window) {
    $handle = [PearTestWindows]::FindWindow('PearLiteNative.Window.1', 0)
    $processId = 0
    [void][PearTestWindows]::GetWindowThreadProcessId($handle, [ref]$processId)
    if ($processId -ne $window.Id -or -not [PearTestWindows]::PostMessage($handle, 16, 0, 0) -or -not $window.WaitForExit(5000)) {
        throw 'Isolated player did not close'
    }
}

New-Item -ItemType Directory -Path $profileDir | Out-Null
try {
    $env:LOCALAPPDATA = $root
    '{"homepage":"library","volume":17}' | Set-Content "$profileDir\settings.json" -Encoding ascii
    Copy-Item -LiteralPath $source -Destination $player
    foreach ($case in 'success', 'failed-launch', 'tampered') {
        New-Item -ItemType Directory -Path $staging | Out-Null
        Copy-Item -LiteralPath $player -Destination $worker
        $expected = (Get-FileHash -LiteralPath $player).Hash
        if ($case -eq 'failed-launch') {
            # Inject a non-executable after staging to exercise CreateProcess failure.
            [IO.File]::WriteAllText($next, 'not an executable')
        } else {
            Copy-Item -LiteralPath $source -Destination $next
            [IO.File]::AppendAllText($next, 'test overlay')
        }
        $digest = (Get-FileHash -LiteralPath $next).Hash
        if ($case -eq 'success') { $expected = $digest }
        if ($case -eq 'tampered') { [IO.File]::AppendAllText($next, 'modified') }
        Start-Process -FilePath $player -WindowStyle Hidden
        $parent = Wait-TestWindow
        $helper = Start-Process -FilePath $worker -WindowStyle Hidden -PassThru -ArgumentList '--pearlite-apply',$parent.Id,$digest
        Start-Sleep -Milliseconds 250
        if ($helper.HasExited -or -not (Test-Path -LiteralPath $next)) { throw 'Helper failed to wait' }
        Close-TestWindow $parent
        if (-not $helper.WaitForExit(15000)) { throw 'Helper did not exit' }
        $updated = Wait-TestWindow
        for ($i = 0; $i -lt 50 -and (Test-Path -LiteralPath $staging); $i++) {
            Start-Sleep -Milliseconds 100
        }
        if (Test-Path -LiteralPath $staging) { throw "Staging folder left behind in $case" }
        Close-TestWindow $updated
        if ((Get-FileHash -LiteralPath $player).Hash -ne $expected) { throw "Unexpected executable in $case" }
        if ((Get-Content "$profileDir\settings.json" -Raw | ConvertFrom-Json).volume -ne 17) { throw 'Profile changed' }
        Write-Host "Verified $case"
    }
} finally {
    $env:LOCALAPPDATA = $original
    $window = Get-TestWindow
    if ($window) { Close-TestWindow $window }
    if ([IO.Path]::GetDirectoryName([IO.Path]::GetFullPath($root)) -eq [IO.Path]::GetTempPath().TrimEnd('\') -and
        [IO.Path]::GetFileName($root) -match '^PearLite test [a-f0-9-]{36}$') {
        Remove-Item -LiteralPath $root -Recurse -Force
    }
}
