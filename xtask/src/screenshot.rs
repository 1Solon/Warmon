//! Capture a PNG screenshot of the live WarMon GPUI window (`cargo xtask screenshot`).
//!
//! Uses Win32 `PrintWindow(..., PW_RENDERFULLCONTENT)` via PowerShell + .NET `System.Drawing`
//! so Direct3D11/GPUI frames capture cleanly—even when occluded behind other windows—with zero
//! `unsafe` Rust code in `xtask`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail};

pub struct ScreenshotOptions {
    pub out: PathBuf,
    pub route: Option<String>,
    pub launch: bool,
    pub wait_ms: u64,
}

#[cfg(target_os = "windows")]
const CAPTURE_PS_SCRIPT: &str = r#"
$OutPath = $env:WARMON_SCREENSHOT_OUT
if (-not $OutPath) {
    Write-Error "WARMON_SCREENSHOT_OUT is not set."
    exit 1
}
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class WinCapture {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hWnd, IntPtr hdcBlt, uint nFlags);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr hWnd);
}
"@
[WinCapture]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null

$proc = Get-Process | Where-Object {
    ($_.ProcessName -like 'warmon*' -or $_.MainWindowTitle -eq 'WarMon') -and $_.MainWindowHandle -ne 0
} | Sort-Object StartTime -Descending | Select-Object -First 1

if (-not $proc) {
    Write-Error "No visible WarMon window found. Start `cargo dev` or pass `--launch`."
    exit 2
}

$hwnd = $proc.MainWindowHandle
if ([WinCapture]::IsIconic($hwnd)) {
    Write-Error "WarMon window is minimized; restore it before capturing."
    exit 3
}

$rect = New-Object WinCapture+RECT
if (-not [WinCapture]::GetWindowRect($hwnd, [ref]$rect)) {
    Write-Error "GetWindowRect failed for WarMon window."
    exit 4
}
$w = $rect.Right - $rect.Left
$h = $rect.Bottom - $rect.Top
if ($w -le 0 -or $h -le 0) {
    Write-Error "Invalid window dimensions: ${w}x${h}"
    exit 5
}

$bmp = New-Object System.Drawing.Bitmap($w, $h)
$gfx = [System.Drawing.Graphics]::FromImage($bmp)
try {
    $hdc = $gfx.GetHdc()
    try {
        # PW_RENDERFULLCONTENT (2) captures Direct3D11/DWM composition cleanly.
        $ok = [WinCapture]::PrintWindow($hwnd, $hdc, 2)
    } finally {
        $gfx.ReleaseHdc($hdc)
    }
    if (-not $ok) {
        Write-Error "PrintWindow failed."
        exit 6
    }
    $bmp.Save($OutPath, [System.Drawing.Imaging.ImageFormat]::Png)
    Write-Output "CAPTURED ${w}x${h} -> $OutPath (pid=$($proc.Id))"
} finally {
    $gfx.Dispose()
    $bmp.Dispose()
}
"#;

struct ChildGuard(Option<Child>);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub fn run_screenshot(root: &Path, opts: &ScreenshotOptions) -> Result<()> {
    let out_path = if opts.out.is_absolute() {
        opts.out.clone()
    } else {
        root.join(&opts.out)
    };
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }

    let _guard = if opts.launch {
        let mut build = Command::new("cargo");
        build.current_dir(root).args(["build", "-p", "warmon-ui"]);
        let status = build.status().context("failed to build warmon-ui")?;
        if !status.success() {
            bail!("`cargo build -p warmon-ui` failed with {status}");
        }
        let exe_suffix = std::env::consts::EXE_SUFFIX;
        let bin = root
            .join("target")
            .join("debug")
            .join(format!("warmon{exe_suffix}"));
        let mut cmd = Command::new(&bin);
        cmd.current_dir(root);
        if let Some(ref route) = opts.route {
            cmd.args(["--route", route]);
        }
        let child = cmd
            .spawn()
            .with_context(|| format!("failed to launch {}", bin.display()))?;
        thread::sleep(Duration::from_millis(opts.wait_ms.max(500)));
        ChildGuard(Some(child))
    } else {
        ChildGuard(None)
    };

    capture_window_png(&out_path)
}

#[cfg(target_os = "windows")]
fn capture_window_png(out_path: &Path) -> Result<()> {
    let out_str = out_path.to_string_lossy().to_string();
    let shell = if Command::new("pwsh")
        .arg("-Version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        "pwsh"
    } else {
        "powershell"
    };

    let output = Command::new(shell)
        .env("WARMON_SCREENSHOT_OUT", &out_str)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            CAPTURE_PS_SCRIPT,
        ])
        .output()
        .with_context(|| format!("failed to execute `{shell}` for window capture"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        bail!(
            "screenshot capture failed ({}): {}{}",
            output.status,
            stderr.trim(),
            stdout.trim()
        );
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    println!("[xtask] {}", stdout.trim());
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn capture_window_png(_out_path: &Path) -> Result<()> {
    bail!("`cargo xtask screenshot` is currently implemented for Windows hosts only")
}
