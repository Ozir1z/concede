<#
.SYNOPSIS
  Screenshot the Concede app in a given state on Windows (the counterpart of
  snapshot.sh, which needs Linux/KDE).

.DESCRIPTION
  Starts the debug build with CONCEDE_SNAPSHOT set, waits for the map to read, captures
  only the Concede window (PrintWindow, so nothing else on the desktop is captured) and
  closes the app. The window does appear briefly on screen.

.EXAMPLE
  ./examples/snapshot.ps1 "C:\dev\SomeRepo" scratch/shot.png "changes"
  ./examples/snapshot.ps1 "C:\dev\SomeRepo" scratch/code.png "change=0" -Size 1500x950
#>
param(
    [Parameter(Mandatory)] [string] $Repo,
    [Parameter(Mandatory)] [string] $Out,
    [string] $Tokens = "",
    [string] $Size = "1500x950",
    [int] $WaitSeconds = 6
)

$ErrorActionPreference = "Stop"
$exe = Join-Path $PSScriptRoot "..\target\debug\concede-app.exe"
if (-not (Test-Path $exe)) { throw "Build first: cargo build -p concede-app" }

Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class ConcedeWin {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
}
"@
[void][ConcedeWin]::SetProcessDPIAware()

$psi = New-Object System.Diagnostics.ProcessStartInfo $exe
$psi.ArgumentList.Add($Repo)
$psi.UseShellExecute = $false
$psi.Environment["CONCEDE_SNAPSHOT"] = $Tokens
$psi.Environment["CONCEDE_WINDOW"] = $Size
$proc = [System.Diagnostics.Process]::Start($psi)
try {
    $deadline = (Get-Date).AddSeconds(30)
    while ($proc.MainWindowHandle -eq [IntPtr]::Zero -and (Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 200
        $proc.Refresh()
    }
    if ($proc.MainWindowHandle -eq [IntPtr]::Zero) { throw "No window appeared" }
    Start-Sleep -Seconds $WaitSeconds
    $h = $proc.MainWindowHandle
    $r = New-Object ConcedeWin+RECT
    [void][ConcedeWin]::GetWindowRect($h, [ref]$r)
    $w = $r.Right - $r.Left; $hgt = $r.Bottom - $r.Top
    $bmp = New-Object System.Drawing.Bitmap $w, $hgt
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $dc = $g.GetHdc()
    # 2 = PW_RENDERFULLCONTENT: needed for GPU-rendered (DirectX) windows.
    [void][ConcedeWin]::PrintWindow($h, $dc, 2)
    $g.ReleaseHdc($dc); $g.Dispose()
    $full = [System.IO.Path]::GetFullPath((Join-Path (Get-Location) $Out))
    New-Item -ItemType Directory -Force (Split-Path $full) | Out-Null
    $bmp.Save($full, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    Write-Output $full
} finally {
    if (-not $proc.HasExited) { $proc.Kill() }
}
