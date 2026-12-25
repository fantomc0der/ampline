<#
.SYNOPSIS
Takes a picture of a scene in a real Windows Terminal window.

.DESCRIPTION
The screenshot tool paints its pictures itself, which makes it a model of a terminal.
This script is the check on that model: it opens a new Windows Terminal window, shows
one scene in it with the tool's --live option, and saves what the window shows.

Run it from the root of the repository:

    pwsh examples/shot/capture.ps1 sheet-digits
    pwsh examples/shot/capture.ps1 eq-focus-100x36 -Columns 100 -Rows 36

.PARAMETER Scene
The name of the scene, as `cargo run --example shot -- --list` prints it.

.PARAMETER Out
The picture to write. The default is target/shots/real-<scene>.png.

.PARAMETER Columns
Columns of the window.

.PARAMETER Rows
Rows of the window.

.PARAMETER HoldMs
How long the scene stays on screen. The picture is taken halfway through.
#>
param(
    [Parameter(Mandatory)][string]$Scene,
    [string]$Out,
    [int]$Columns = 100,
    [int]$Rows = 36,
    [int]$HoldMs = 6000
)

$ErrorActionPreference = 'Stop'
if (-not $Out) { $Out = "target/shots/real-$Scene.png" }

cargo build --quiet --example shot
if ($LASTEXITCODE -ne 0) { throw 'the screenshot tool does not build' }
$exe = (Resolve-Path 'target/debug/examples/shot.exe').Path
$here = (Get-Location).Path

Add-Type -AssemblyName System.Drawing.Common
Add-Type -Namespace Ampline -Name Window -MemberDefinition @'
[StructLayout(LayoutKind.Sequential)]
public struct Edges { public int Left, Top, Right, Bottom; }

[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowW(string kind, string title);
[DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out Edges edges);
[DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr window, IntPtr target, uint flags);
'@
[Ampline.Window]::SetProcessDPIAware() | Out-Null

# Asks the window to draw itself into a bitmap, so nothing else on the screen is in the
# picture, whatever is in front of the window.
function Save-Window([IntPtr]$Window, [string]$Path) {
    $edges = [Ampline.Window+Edges]::new()
    if (-not [Ampline.Window]::GetWindowRect($Window, [ref]$edges)) { throw 'the window is gone' }
    $picture = [System.Drawing.Bitmap]::new($edges.Right - $edges.Left, $edges.Bottom - $edges.Top)
    try {
        $graphics = [System.Drawing.Graphics]::FromImage($picture)
        $target = $graphics.GetHdc()
        $drawn = [Ampline.Window]::PrintWindow($Window, $target, 2)
        $graphics.ReleaseHdc($target)
        $graphics.Dispose()
        if (-not $drawn) { throw 'the window did not draw itself' }
        $picture.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
    } finally {
        $picture.Dispose()
    }
}

# The window gets this environment, and a terminal library draws no colors under NO_COLOR.
Remove-Item Env:NO_COLOR -ErrorAction SilentlyContinue

$title = "ampline-shot-$PID"
$arguments = @(
    '--window', 'new', '--size', "$Columns,$Rows",
    'new-tab', '--title', $title, '--suppressApplicationTitle', '--startingDirectory', "`"$here`"",
    '--', "`"$exe`"", '--live', $Scene, '--hold', $HoldMs
)
Start-Process wt.exe -ArgumentList $arguments

$window = [IntPtr]::Zero
$deadline = (Get-Date).AddSeconds(15)
while ($window -eq [IntPtr]::Zero -and (Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 100
    # A plain $null would reach the function as an empty string, which names no window class.
    $window = [Ampline.Window]::FindWindowW([NullString]::Value, $title)
}
if ($window -eq [IntPtr]::Zero) { throw "no Windows Terminal window called $title opened" }

Start-Sleep -Milliseconds ([int]($HoldMs / 2))
$folder = Split-Path -Parent $Out
if ($folder) { New-Item -ItemType Directory -Force $folder | Out-Null }
$path = Join-Path (Resolve-Path ($folder ? $folder : '.')).Path (Split-Path -Leaf $Out)
Save-Window $window $path
Write-Output $path
