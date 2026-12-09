<#
.SYNOPSIS
  Screenshot the Concede app in a given state on Windows (the counterpart of
  snapshot.sh, which needs Linux/KDE).

.DESCRIPTION
  Starts the debug build with CONCEDE_SNAPSHOT set, waits for the map to read, captures
  only the Concede window (PrintWindow, so nothing else on the desktop is captured) and
  closes the app. The window does appear briefly on screen.

  A keys= token presses keys inside the app; the script then waits for the last one and
  prints the app's log of them. -Drag drags with the left mouse button after that, with
  messages posted to this window only (the real pointer and focus stay where they are).
  Its coordinates are screenshot pixels.

.EXAMPLE
  ./examples/snapshot.ps1 "C:\dev\SomeRepo" scratch/shot.png "changes"
  ./examples/snapshot.ps1 "C:\dev\SomeRepo" scratch/code.png "change=0" -Size 1500x950
  ./examples/snapshot.ps1 "C:\dev\SomeRepo" scratch/keys.png "keys=j,j,j"
  ./examples/snapshot.ps1 "C:\dev\SomeRepo" scratch/live.png "keys=j" -Settle 8
  ./examples/snapshot.ps1 "C:\dev\SomeRepo" scratch/drag.png "" -Drag 300,900,600,900
#>
param(
    [Parameter(Mandatory)] [string] $Repo,
    [Parameter(Mandatory)] [string] $Out,
    [string] $Tokens = "",
    [string] $Size = "1500x950",
    [int] $WaitSeconds = 6,
    # After the keys, keep the app open this long (to watch something land live).
    [int] $Settle = 0,
    [int[]] $Drag = @()
)

$ErrorActionPreference = "Stop"
if ($Drag.Count -notin 0, 4) { throw "-Drag takes x1,y1,x2,y2" }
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
    [StructLayout(LayoutKind.Sequential)]
    public struct POINT { public int X, Y; }
    [DllImport("user32.dll")] public static extern bool ScreenToClient(IntPtr h, ref POINT p);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
    // Post a mouse message at a point given from the window's top-left corner.
    public static void Mouse(IntPtr h, uint msg, int buttons, int x, int y) {
        RECT r; GetWindowRect(h, out r);
        POINT p; p.X = r.Left + x; p.Y = r.Top + y;
        ScreenToClient(h, ref p);
        PostMessage(h, msg, (IntPtr)buttons, (IntPtr)((p.Y << 16) | (p.X & 0xffff)));
    }
}
"@
[void][ConcedeWin]::SetProcessDPIAware()

$psi = New-Object System.Diagnostics.ProcessStartInfo $exe
$psi.ArgumentList.Add($Repo)
$psi.UseShellExecute = $false
$psi.RedirectStandardError = $true
$psi.Environment["CONCEDE_SNAPSHOT"] = $Tokens
$psi.Environment["CONCEDE_WINDOW"] = $Size
$proc = [System.Diagnostics.Process]::Start($psi)
# Read the log line by line; a pending read is kept, so a quiet app can't block us.
$script:line = $proc.StandardError.ReadLineAsync()
# Print what the app logged, until $Until appears or the time is up. Says whether it did.
function Watch-Log([double] $Seconds, [string] $Until) {
    $end = (Get-Date).AddSeconds($Seconds)
    while ($true) {
        $left = [int][Math]::Max(0, ($end - (Get-Date)).TotalMilliseconds)
        if (-not $script:line.Wait($left)) { return $false }
        $text = $script:line.Result
        if ($null -eq $text) { return $false } # the app exited
        Write-Host $text
        $script:line = $proc.StandardError.ReadLineAsync()
        if ($Until -and $text -eq $Until) { return $true }
    }
}
try {
    $deadline = (Get-Date).AddSeconds(30)
    while ($proc.MainWindowHandle -eq [IntPtr]::Zero -and (Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 200
        $proc.Refresh()
    }
    if ($proc.MainWindowHandle -eq [IntPtr]::Zero) { throw "No window appeared" }
    if ($Tokens -match "(^|\s)keys=") {
        if (-not (Watch-Log 120 "concede: keys done")) { throw "The keys weren't all pressed" }
        if ($Settle -gt 0) { [void](Watch-Log $Settle "") }
    } else {
        [void](Watch-Log $WaitSeconds "")
    }
    $h = $proc.MainWindowHandle
    if ($Drag.Count -eq 4) {
        $x1, $y1, $x2, $y2 = $Drag
        # 0x200 move, 0x201 left down, 0x202 left up; 1 = left button held.
        [ConcedeWin]::Mouse($h, 0x200, 0, $x1, $y1)
        Start-Sleep -Milliseconds 100
        [ConcedeWin]::Mouse($h, 0x201, 1, $x1, $y1)
        foreach ($step in 1..10) {
            Start-Sleep -Milliseconds 30
            $x = [int]($x1 + ($x2 - $x1) * $step / 10)
            $y = [int]($y1 + ($y2 - $y1) * $step / 10)
            [ConcedeWin]::Mouse($h, 0x200, 1, $x, $y)
        }
        Start-Sleep -Milliseconds 30
        [ConcedeWin]::Mouse($h, 0x202, 0, $x2, $y2)
        [void](Watch-Log 0.5 "")
    }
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
