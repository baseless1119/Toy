param(
    [string]$Out = "dist/shots/ui.png",
    [string]$Title = "Toy",
    [int]$WaitMs = 400
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing

Add-Type @"
using System;
using System.Runtime.InteropServices;

public class ToyWin32
{
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }

    [StructLayout(LayoutKind.Sequential)]
    public struct POINT { public int X; public int Y; }

    [DllImport("user32.dll", SetLastError = true)]
    public static extern IntPtr FindWindow(string lpClassName, string lpWindowName);

    [DllImport("user32.dll")]
    public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);

    [DllImport("user32.dll")]
    public static extern bool GetClientRect(IntPtr hWnd, out RECT lpRect);

    [DllImport("user32.dll")]
    public static extern bool ClientToScreen(IntPtr hWnd, ref POINT lpPoint);

    [DllImport("user32.dll")]
    public static extern bool PrintWindow(IntPtr hWnd, IntPtr hdcBlt, uint nFlags);

    [DllImport("user32.dll")]
    public static extern bool SetForegroundWindow(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);

    [DllImport("user32.dll")]
    public static extern IntPtr GetWindowDC(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern int ReleaseDC(IntPtr hWnd, IntPtr hDC);

    [DllImport("gdi32.dll")]
    public static extern IntPtr CreateCompatibleDC(IntPtr hdc);

    [DllImport("gdi32.dll")]
    public static extern IntPtr CreateCompatibleBitmap(IntPtr hdc, int nWidth, int nHeight);

    [DllImport("gdi32.dll")]
    public static extern IntPtr SelectObject(IntPtr hdc, IntPtr hgdiobj);

    [DllImport("gdi32.dll")]
    public static extern bool DeleteObject(IntPtr hObject);

    [DllImport("gdi32.dll")]
    public static extern bool DeleteDC(IntPtr hdc);
}
"@

$hwnd = [ToyWin32]::FindWindow($null, $Title)
if ($hwnd -eq [IntPtr]::Zero) {
    $process = Get-Process |
        Where-Object { $_.MainWindowTitle -eq $Title -and $_.MainWindowHandle -ne 0 } |
        Select-Object -First 1
    if ($null -ne $process) {
        $hwnd = [IntPtr]$process.MainWindowHandle
    }
}
if ($hwnd -eq [IntPtr]::Zero) {
    throw "Window '$Title' not found. Start toy-gui first."
}

[ToyWin32]::ShowWindow($hwnd, 5) | Out-Null
[ToyWin32]::SetForegroundWindow($hwnd) | Out-Null
Start-Sleep -Milliseconds $WaitMs

$window = New-Object ToyWin32+RECT
$client = New-Object ToyWin32+RECT
[ToyWin32]::GetWindowRect($hwnd, [ref]$window) | Out-Null
[ToyWin32]::GetClientRect($hwnd, [ref]$client) | Out-Null
$origin = New-Object ToyWin32+POINT
$origin.X = 0
$origin.Y = 0
[ToyWin32]::ClientToScreen($hwnd, [ref]$origin) | Out-Null

$fullWidth = $window.Right - $window.Left
$fullHeight = $window.Bottom - $window.Top
$clientWidth = $client.Right - $client.Left
$clientHeight = $client.Bottom - $client.Top
$offsetX = $origin.X - $window.Left
$offsetY = $origin.Y - $window.Top

$screenDc = [ToyWin32]::GetWindowDC($hwnd)
$memoryDc = [ToyWin32]::CreateCompatibleDC($screenDc)
$bitmap = [ToyWin32]::CreateCompatibleBitmap($screenDc, $fullWidth, $fullHeight)
$old = [ToyWin32]::SelectObject($memoryDc, $bitmap)
$printed = [ToyWin32]::PrintWindow($hwnd, $memoryDc, 2)
[ToyWin32]::SelectObject($memoryDc, $old) | Out-Null
[ToyWin32]::DeleteDC($memoryDc) | Out-Null
[ToyWin32]::ReleaseDC($hwnd, $screenDc) | Out-Null

if (-not $printed) {
    throw "PrintWindow failed for '$Title'."
}

$image = [System.Drawing.Image]::FromHbitmap($bitmap)
[ToyWin32]::DeleteObject($bitmap) | Out-Null

$crop = New-Object System.Drawing.Rectangle($offsetX, $offsetY, $clientWidth, $clientHeight)
if ($crop.Right -gt $image.Width -or $crop.Bottom -gt $image.Height) {
    $crop = New-Object System.Drawing.Rectangle(0, 0, $image.Width, $image.Height)
}
$cropped = New-Object System.Drawing.Bitmap($crop.Width, $crop.Height)
$graphics = [System.Drawing.Graphics]::FromImage($cropped)
$graphics.DrawImage($image, (New-Object System.Drawing.Rectangle(0, 0, $crop.Width, $crop.Height)), $crop, [System.Drawing.GraphicsUnit]::Pixel)
$graphics.Dispose()
$image.Dispose()

# PrintWindow can return a black frame for GPU-backed windows. Detect it and
# fall back to copying the foreground window from the screen.
$brightness = 0
$samples = 0
for ($x = 10; $x -lt $cropped.Width; $x += 40) {
    for ($y = 10; $y -lt $cropped.Height; $y += 40) {
        $pixel = $cropped.GetPixel($x, $y)
        $brightness += ($pixel.R + $pixel.G + $pixel.B)
        $samples++
    }
}
if ($samples -gt 0 -and ($brightness / $samples) -lt 6) {
    $cropped.Dispose()
    $cropped = New-Object System.Drawing.Bitmap($clientWidth, $clientHeight)
    $graphics = [System.Drawing.Graphics]::FromImage($cropped)
    $graphics.CopyFromScreen($origin.X, $origin.Y, 0, 0,
        (New-Object System.Drawing.Size($clientWidth, $clientHeight)))
    $graphics.Dispose()
}

$directory = Split-Path -Parent $Out
if ($directory -and -not (Test-Path $directory)) {
    New-Item -ItemType Directory -Path $directory -Force | Out-Null
}
$cropped.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
$cropped.Dispose()
Write-Output "Saved $Out ($($crop.Width)x$($crop.Height))"
