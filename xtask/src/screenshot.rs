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
    pub crop: Option<String>,
    pub zoom: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CropRect {
    w: u32,
    h: u32,
    x: u32,
    y: u32,
}

fn parse_crop_rect(raw: &str) -> Result<CropRect> {
    let parts: Vec<&str> = raw.split('+').collect();
    if parts.len() != 3 {
        bail!("invalid --crop `{raw}`: expected WxH+X+Y (e.g. 320x64+0+0)");
    }
    let Some((w_str, h_str)) = parts[0].split_once(['x', 'X']) else {
        bail!("invalid --crop `{raw}`: expected WxH+X+Y (e.g. 320x64+0+0)");
    };
    let w: u32 = w_str
        .parse()
        .with_context(|| format!("invalid crop width in `{raw}`"))?;
    let h: u32 = h_str
        .parse()
        .with_context(|| format!("invalid crop height in `{raw}`"))?;
    let x: u32 = parts[1]
        .parse()
        .with_context(|| format!("invalid crop x offset in `{raw}`"))?;
    let y: u32 = parts[2]
        .parse()
        .with_context(|| format!("invalid crop y offset in `{raw}`"))?;
    if w == 0 || h == 0 {
        bail!("invalid --crop `{raw}`: width and height must be > 0");
    }
    Ok(CropRect { w, h, x, y })
}

#[cfg(target_os = "windows")]
const CAPTURE_PS_SCRIPT: &str = r#"
$OutPath = $env:WARMON_SCREENSHOT_OUT
if (-not $OutPath) {
    Write-Error "WARMON_SCREENSHOT_OUT is not set."
    exit 1
}
$TargetPid = 0
if ($env:WARMON_SCREENSHOT_PID) {
    [int]::TryParse($env:WARMON_SCREENSHOT_PID, [ref]$TargetPid) | Out-Null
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

$proc = $null
if ($TargetPid -gt 0) {
    for ($i = 0; $i -lt 30; $i++) {
        $cand = Get-Process -Id $TargetPid -ErrorAction SilentlyContinue
        if (-not $cand -or $cand.HasExited) { break }
        if ($cand.MainWindowHandle -ne 0) {
            $proc = $cand
            break
        }
        Start-Sleep -Milliseconds 500
    }
} else {
    $proc = Get-Process | Where-Object {
        ($_.ProcessName -like 'warmon*' -or $_.MainWindowTitle -eq 'WarMon') -and $_.MainWindowHandle -ne 0
    } | Sort-Object StartTime -Descending | Select-Object -First 1
}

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
    $finalBmp = $bmp
    $ownsFinal = $false
    if ($env:WARMON_SCREENSHOT_CROP) {
        $p = $env:WARMON_SCREENSHOT_CROP.Split(',')
        $cx = [Math]::Min([int]$p[0], $w - 1)
        $cy = [Math]::Min([int]$p[1], $h - 1)
        $cw = [Math]::Min([int]$p[2], $w - $cx)
        $ch = [Math]::Min([int]$p[3], $h - $cy)
        $rectCrop = New-Object System.Drawing.Rectangle($cx, $cy, $cw, $ch)
        $finalBmp = $bmp.Clone($rectCrop, $bmp.PixelFormat)
        $ownsFinal = $true
    }
    $zoom = 1
    if ($env:WARMON_SCREENSHOT_ZOOM) {
        [int]::TryParse($env:WARMON_SCREENSHOT_ZOOM, [ref]$zoom) | Out-Null
    }
    if ($zoom -gt 1) {
        $zw = $finalBmp.Width * $zoom
        $zh = $finalBmp.Height * $zoom
        $scaled = New-Object System.Drawing.Bitmap($zw, $zh)
        $sg = [System.Drawing.Graphics]::FromImage($scaled)
        try {
            $sg.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::NearestNeighbor
            $sg.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::Half
            $sg.DrawImage($finalBmp, 0, 0, $zw, $zh)
        } finally {
            $sg.Dispose()
        }
        if ($ownsFinal) { $finalBmp.Dispose() }
        $finalBmp = $scaled
        $ownsFinal = $true
    }
    try {
        $finalBmp.Save($OutPath, [System.Drawing.Imaging.ImageFormat]::Png)
        Write-Output "CAPTURED $($finalBmp.Width)x$($finalBmp.Height) -> $OutPath (pid=$($proc.Id))"
    } finally {
        if ($ownsFinal) { $finalBmp.Dispose() }
    }
} finally {
    $gfx.Dispose()
    $bmp.Dispose()
}
"#;

struct LaunchGuard {
    child: Option<Child>,
    temp_data_dir: Option<PathBuf>,
}

impl Drop for LaunchGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(dir) = self.temp_data_dir.take() {
            #[cfg(target_os = "windows")]
            {
                for rel in [Path::new("cache").join("icons"), PathBuf::from("icons")] {
                    let icons_junction = dir.join(rel);
                    if icons_junction.exists() {
                        let _ = Command::new("cmd")
                            .args(["/C", "rmdir", &icons_junction.to_string_lossy()])
                            .status();
                    }
                }
            }
            let _ = fs::remove_dir_all(&dir);
        }
    }
}

/// Stage a disposable copy of the local WarMon data directory so `--launch` runs in an isolated
/// single-instance scope (never hijacking a running `cargo dev` window) while rendering real data.
fn stage_isolated_data_dir(root: &Path) -> Result<PathBuf> {
    let dir = root
        .join(".cache")
        .join(format!("screenshot-data-{}", std::process::id()));
    if dir.exists() {
        #[cfg(target_os = "windows")]
        {
            for rel in [Path::new("cache").join("icons"), PathBuf::from("icons")] {
                let icons_junction = dir.join(rel);
                if icons_junction.exists() {
                    let _ = Command::new("cmd")
                        .args(["/C", "rmdir", &icons_junction.to_string_lossy()])
                        .status();
                }
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }
    fs::create_dir_all(&dir).with_context(|| format!("failed to create {}", dir.display()))?;

    #[cfg(target_os = "windows")]
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let src = PathBuf::from(local_app_data).join("WarMon");
        if src.is_dir() {
            for name in [
                "config.toml",
                "user.db",
                "user.db-wal",
                "user.db-shm",
                "cache.db",
                "cache.db-wal",
                "cache.db-shm",
            ] {
                let from = src.join(name);
                if from.is_file() {
                    let _ = fs::copy(&from, dir.join(name));
                }
            }
            let icons_src = src.join("cache").join("icons");
            if icons_src.is_dir() {
                let cache_dst = dir.join("cache");
                let _ = fs::create_dir_all(&cache_dst);
                let icons_dst = cache_dst.join("icons");
                let _ = Command::new("cmd")
                    .args([
                        "/C",
                        "mklink",
                        "/J",
                        &icons_dst.to_string_lossy(),
                        &icons_src.to_string_lossy(),
                    ])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status();
            }
        }
    }

    Ok(dir)
}

pub fn run_screenshot(root: &Path, opts: &ScreenshotOptions) -> Result<()> {
    let crop = opts.crop.as_deref().map(parse_crop_rect).transpose()?;
    if opts.zoom == 0 || opts.zoom > 16 {
        bail!("invalid --zoom {}: expected 1..=16", opts.zoom);
    }
    let out_path = if opts.out.is_absolute() {
        opts.out.clone()
    } else {
        root.join(&opts.out)
    };
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }

    let (guard, target_pid) = if opts.launch {
        let target_dir = root.join("target").join("xtask");
        let mut build = Command::new("cargo");
        build
            .current_dir(root)
            .env("CARGO_TARGET_DIR", &target_dir)
            .args(["build", "-p", "warmon-ui", "--bin", "warmon"]);
        let status = build.status().context("failed to build warmon-ui")?;
        if !status.success() {
            bail!("`cargo build -p warmon-ui --bin warmon` failed with {status}");
        }
        let temp_data_dir = stage_isolated_data_dir(root)?;
        let exe_suffix = std::env::consts::EXE_SUFFIX;
        let bin = target_dir.join("debug").join(format!("warmon{exe_suffix}"));
        let mut cmd = Command::new(&bin);
        cmd.current_dir(root).arg("--data-dir").arg(&temp_data_dir);
        if let Some(ref route) = opts.route {
            cmd.args(["--route", route]);
        }
        let child = cmd
            .spawn()
            .with_context(|| format!("failed to launch {}", bin.display()))?;
        let pid = child.id();
        thread::sleep(Duration::from_millis(opts.wait_ms.max(500)));
        (
            LaunchGuard {
                child: Some(child),
                temp_data_dir: Some(temp_data_dir),
            },
            Some(pid),
        )
    } else {
        (
            LaunchGuard {
                child: None,
                temp_data_dir: None,
            },
            None,
        )
    };

    let res = capture_window_png(&out_path, target_pid, crop, opts.zoom);
    drop(guard);
    res
}

#[cfg(target_os = "windows")]
fn capture_window_png(
    out_path: &Path,
    target_pid: Option<u32>,
    crop: Option<CropRect>,
    zoom: u32,
) -> Result<()> {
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

    let mut cmd = Command::new(shell);
    cmd.env("WARMON_SCREENSHOT_OUT", &out_str);
    if let Some(pid) = target_pid {
        cmd.env("WARMON_SCREENSHOT_PID", pid.to_string());
    }
    if let Some(c) = crop {
        cmd.env(
            "WARMON_SCREENSHOT_CROP",
            format!("{},{},{},{}", c.x, c.y, c.w, c.h),
        );
    }
    if zoom > 1 {
        cmd.env("WARMON_SCREENSHOT_ZOOM", zoom.to_string());
    }
    let output = cmd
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
fn capture_window_png(
    _out_path: &Path,
    _target_pid: Option<u32>,
    _crop: Option<CropRect>,
    _zoom: u32,
) -> Result<()> {
    bail!("`cargo xtask screenshot` is currently implemented for Windows hosts only")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_and_rejects_invalid_crop_rects() {
        assert_eq!(
            parse_crop_rect("320x64+0+0").expect("valid crop"),
            CropRect {
                w: 320,
                h: 64,
                x: 0,
                y: 0,
            }
        );
        assert_eq!(
            parse_crop_rect("200X40+12+8").expect("uppercase X"),
            CropRect {
                w: 200,
                h: 40,
                x: 12,
                y: 8,
            }
        );
        assert!(parse_crop_rect("0x64+0+0").is_err());
        assert!(parse_crop_rect("320x64").is_err());
        assert!(parse_crop_rect("bad").is_err());
    }
}
