//! `cargo xtask check` and `cargo xtask check-deps` workspace enforcement guards.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

const FORBIDDEN_UI_CRATES: &[&str] = &[
    "gpui",
    "gpui_platform",
    "gpui-kit",
    "gpui-component",
    "gpui-base",
];

const FORBIDDEN_DOMAIN_CRATES: &[&str] = &[
    "tokio",
    "rusqlite",
    "reqwest",
    "ort",
    "windows",
    "notify",
    "rodio",
    "zbus",
    "gpui",
    "gpui_platform",
    "gpui-kit",
];

const AUDITED_UNSAFE_PREFIXES: &[&str] = &[
    "crates/warmon-platform/src/windows/",
    "crates/warmon-platform/src/linux/",
    "crates/warmon-ocr/src/ort_ffi/",
    "crates/warmon-ui/src/platform_window/",
];

pub fn run_check(root: &Path) -> Result<()> {
    run_cmd(root, "cargo", &["fmt", "--all", "--check"])?;
    run_cmd(
        root,
        "cargo",
        &[
            "clippy",
            "--workspace",
            "--exclude",
            "warmon-ui",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ],
    )?;
    run_check_deps(root)?;
    run_cmd(root, "cargo", &["deny", "check"])?;
    run_cmd(root, "cargo", &["test-headless"])?;
    println!("[xtask] All headless check gates passed.");
    Ok(())
}

/// Full local verification gate matching CI (`headless-check` + `ui-check`):
/// fmt, clippy across the full workspace including `warmon-ui`, `check-deps`, optional local
/// `cargo deny check`, `cargo test-headless`, and `cargo test -p warmon-ui --lib`.
pub fn run_check_all(root: &Path) -> Result<()> {
    run_cmd(root, "cargo", &["fmt", "--all", "--check"])?;
    run_check_deps(root)?;
    run_cmd(
        root,
        "cargo",
        &[
            "clippy",
            "--workspace",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ],
    )?;
    if is_cargo_subcommand_available("deny") {
        run_cmd(root, "cargo", &["deny", "check"])?;
    } else {
        println!("[xtask] skipping `cargo deny check` (not installed locally; enforced in CI)");
    }
    run_cmd(root, "cargo", &["test-headless"])?;
    run_cmd(root, "cargo", &["test", "-p", "warmon-ui", "--lib"])?;
    println!("[xtask] All workspace + UI check gates passed.");
    Ok(())
}

fn is_cargo_subcommand_available(subcommand: &str) -> bool {
    Command::new("cargo")
        .args([subcommand, "--version"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub fn run_check_deps(root: &Path) -> Result<()> {
    let output = Command::new("cargo")
        .current_dir(root)
        .args(["metadata", "--format-version", "1"])
        .output()
        .context("failed to execute `cargo metadata`")?;
    if !output.status.success() {
        bail!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let meta: CargoMetadata =
        serde_json::from_slice(&output.stdout).context("failed to parse cargo metadata")?;

    verify_crate_dag(&meta)?;
    verify_unsafe_boundaries(root)?;
    verify_ui_svg_guard(root)?;
    verify_ui_theme_tokens_guard(root)?;
    verify_ui_game_icon_keys_guard(root)?;
    println!(
        "[xtask] check-deps passed: 7-crate DAG, zero gpui leakage, audited unsafe boundaries, SVG tint guard, theme-token guard, and game_icon key guard verified."
    );
    Ok(())
}

fn run_cmd(root: &Path, program: &str, args: &[&str]) -> Result<()> {
    println!("[xtask] > {program} {}", args.join(" "));
    let status = Command::new(program)
        .current_dir(root)
        .args(args)
        .status()
        .with_context(|| format!("failed to spawn `{program}`"))?;
    if !status.success() {
        bail!(
            "command `{program} {}` exited with {status}",
            args.join(" ")
        );
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
struct CargoMetadata {
    packages: Vec<MetaPackage>,
    workspace_members: Vec<String>,
    resolve: MetaResolve,
}

#[derive(Debug, Deserialize)]
struct MetaPackage {
    id: String,
    name: String,
}

#[derive(Debug, Deserialize)]
struct MetaResolve {
    nodes: Vec<MetaNode>,
}

#[derive(Debug, Deserialize)]
struct MetaNode {
    id: String,
    dependencies: Vec<String>,
}

fn allowed_workspace_deps(crate_name: &str) -> Option<&'static [&'static str]> {
    match crate_name {
        "warmon-domain" | "xtask" => Some(&[]),
        "warmon-storage" | "warmon-network" | "warmon-ocr" | "warmon-platform" => {
            Some(&["warmon-domain"])
        }
        "warmon-app" => Some(&[
            "warmon-domain",
            "warmon-storage",
            "warmon-network",
            "warmon-ocr",
            "warmon-platform",
        ]),
        "warmon-ui" => Some(&["warmon-app", "warmon-domain"]),
        _ => None,
    }
}

fn verify_crate_dag(meta: &CargoMetadata) -> Result<()> {
    let id_to_name: HashMap<&str, &str> = meta
        .packages
        .iter()
        .map(|p| (p.id.as_str(), p.name.as_str()))
        .collect();
    let ws_set: HashSet<&str> = meta.workspace_members.iter().map(String::as_str).collect();
    let adj: HashMap<&str, &[String]> = meta
        .resolve
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n.dependencies.as_slice()))
        .collect();

    for member_id in &ws_set {
        let Some(&crate_name) = id_to_name.get(member_id) else {
            continue;
        };
        let Some(allowed_ws) = allowed_workspace_deps(crate_name) else {
            continue;
        };

        // Direct workspace-to-workspace DAG check.
        if let Some(direct_deps) = adj.get(member_id) {
            for dep_id in *direct_deps {
                if ws_set.contains(dep_id.as_str()) {
                    let dep_name = id_to_name.get(dep_id.as_str()).copied().unwrap_or("");
                    if !allowed_ws.contains(&dep_name) {
                        bail!(
                            "DAG violation: `{crate_name}` directly depends on `{dep_name}`, allowed workspace deps: {allowed_ws:?}"
                        );
                    }
                }
            }
        }

        // Transitive dependency check.
        let mut visited: HashSet<&str> = HashSet::new();
        let mut queue: VecDeque<&str> = VecDeque::new();
        queue.push_back(member_id);
        while let Some(curr) = queue.pop_front() {
            let Some(deps) = adj.get(curr) else {
                continue;
            };
            for dep_id in *deps {
                if !visited.insert(dep_id.as_str()) {
                    continue;
                }
                let dep_name = id_to_name.get(dep_id.as_str()).copied().unwrap_or("");

                // Enforce zero GPUI leakage outside `warmon-ui`.
                if crate_name != "warmon-ui" && FORBIDDEN_UI_CRATES.contains(&dep_name) {
                    bail!(
                        "Headless invariant violation: `{crate_name}` transitively depends on UI crate `{dep_name}`"
                    );
                }

                // Enforce zero IO/async/OS/GPU dependencies in `warmon-domain`.
                if crate_name == "warmon-domain" && FORBIDDEN_DOMAIN_CRATES.contains(&dep_name) {
                    bail!(
                        "Pure-domain invariant violation: `warmon-domain` transitively depends on `{dep_name}`"
                    );
                }

                queue.push_back(dep_id.as_str());
            }
        }
    }

    Ok(())
}

fn verify_unsafe_boundaries(root: &Path) -> Result<()> {
    let crates_dir = root.join("crates");
    let mut rs_files = Vec::new();
    collect_rs_files(&crates_dir, &mut rs_files)?;

    for path in rs_files {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        check_file_unsafe(&rel, &content)?;
    }

    Ok(())
}

fn collect_rs_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) -> Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out)?;
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
    Ok(())
}

fn check_file_unsafe(rel_path: &str, content: &str) -> Result<()> {
    let is_audited = AUDITED_UNSAFE_PREFIXES
        .iter()
        .any(|prefix| rel_path.starts_with(prefix));

    let lines: Vec<&str> = content.lines().collect();
    for (idx, raw_line) in lines.iter().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("//") {
            continue;
        }

        let has_unsafe_opt_in =
            trimmed.contains("allow(unsafe_code)") || trimmed.contains("unsafe_code =");
        let has_unsafe_token = trimmed.starts_with("unsafe ")
            || trimmed.starts_with("unsafe{")
            || trimmed.contains(" unsafe ")
            || trimmed.contains(" unsafe{")
            || trimmed.contains("(unsafe ")
            || trimmed.contains("(unsafe{")
            || trimmed.contains("pub unsafe fn ")
            || trimmed.contains("unsafe fn ")
            || trimmed.contains("unsafe impl ");

        if (has_unsafe_opt_in || has_unsafe_token) && !is_audited {
            bail!(
                "Unauthorized `unsafe` in `{rel_path}:{}` (allowed only in {AUDITED_UNSAFE_PREFIXES:?})",
                idx + 1
            );
        }

        if is_audited && (trimmed.contains("unsafe {") || trimmed.contains("unsafe{")) {
            let start = idx.saturating_sub(6);
            let has_safety_comment = lines[start..=idx].iter().any(|l| l.contains("// SAFETY:"));
            if !has_safety_comment {
                bail!(
                    "Missing `// SAFETY:` invariant comment above `unsafe` block at `{rel_path}:{}`",
                    idx + 1
                );
            }
        }
    }

    Ok(())
}

const SVG_HELPER_FILE: &str = "crates/warmon-ui/src/components.rs";
const THEME_TOKEN_FILE: &str = "crates/warmon-ui/src/theme.rs";
const ICON_CACHE_FILE: &str = "crates/warmon-network/src/icon_cache.rs";

fn verify_ui_game_icon_keys_guard(root: &Path) -> Result<()> {
    let icon_cache_path = root.join(ICON_CACHE_FILE);
    let icon_cache_src = std::fs::read_to_string(&icon_cache_path)
        .with_context(|| format!("failed to read {}", icon_cache_path.display()))?;
    let valid_keys = extract_official_ui_icon_keys(&icon_cache_src)?;
    if valid_keys.is_empty() {
        bail!(
            "Failed to parse any icon keys from `OFFICIAL_WARFRAME_UI_ICONS` in `{ICON_CACHE_FILE}`"
        );
    }

    let ui_src = root.join("crates/warmon-ui/src");
    let mut rs_files = Vec::new();
    collect_rs_files(&ui_src, &mut rs_files)?;

    for path in rs_files {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        check_file_game_icon_keys(&rel, &content, &valid_keys)?;
    }

    Ok(())
}

/// Extract all registered UI icon keys from `OFFICIAL_WARFRAME_UI_ICONS` in `icon_cache.rs`.
fn extract_official_ui_icon_keys(content: &str) -> Result<HashSet<String>> {
    let Some(start) = content.find("const OFFICIAL_WARFRAME_UI_ICONS") else {
        bail!("Missing `const OFFICIAL_WARFRAME_UI_ICONS` in `{ICON_CACHE_FILE}`");
    };
    let slice = &content[start..];
    let Some(end) = slice.find("];") else {
        bail!("Unterminated `OFFICIAL_WARFRAME_UI_ICONS` array in `{ICON_CACHE_FILE}`");
    };
    let body = &slice[..end];
    let mut keys = HashSet::new();
    let mut pos = 0;
    while let Some(open) = body[pos..].find('(') {
        let abs = pos + open + 1;
        let rest = &body[abs..];
        let trimmed = rest.trim_start();
        if let Some(after_q) = trimmed.strip_prefix('"')
            && let Some(q_end) = after_q.find('"')
        {
            let key = &after_q[..q_end];
            let after_key = after_q[q_end + 1..].trim_start();
            if let Some(after_comma) = after_key.strip_prefix(',')
                && after_comma.trim_start().starts_with("\"https://")
            {
                keys.insert(key.to_owned());
            }
        }
        pos = abs;
    }
    Ok(keys)
}

/// Prevent silent Lucide fallbacks caused by typos in string keys passed to `game_icon(...)`,
/// `currency_readout(...)`, or `ui_icon_for(...)`.
fn check_file_game_icon_keys(
    rel_path: &str,
    content: &str,
    valid_keys: &HashSet<String>,
) -> Result<()> {
    let stripped = strip_line_comments_preserving_newlines(content);
    for (needle, key_arg_idx) in [
        ("game_icon(", 1usize),
        ("currency_readout(", 1usize),
        ("ui_icon_for(", 0usize),
    ] {
        let bytes = stripped.as_bytes();
        let mut pos = 0;
        while let Some(found) = stripped[pos..].find(needle) {
            let abs = pos + found;
            let prev_is_ident = abs > 0
                && (bytes[abs - 1].is_ascii_alphanumeric()
                    || bytes[abs - 1] == b'_'
                    || (bytes[abs - 1] == b'.' && needle != "ui_icon_for("));
            // Skip `pub fn game_icon(` / `fn currency_readout(` declarations.
            let before = stripped[..abs].trim_end();
            let is_fn_decl = before.ends_with("fn");
            if !prev_is_ident
                && !is_fn_decl
                && let Some(arg_text) = nth_call_arg(&stripped[abs + needle.len()..], key_arg_idx)
                && let Some(lit) = extract_exact_string_literal(arg_text.trim())
                && !valid_keys.contains(lit)
            {
                let line = stripped[..abs].bytes().filter(|&b| b == b'\n').count() + 1;
                bail!(
                    "Unknown Warframe UI icon key `{lit}` in `{rel_path}:{line}`: register it in `OFFICIAL_WARFRAME_UI_ICONS` (`{ICON_CACHE_FILE}`) or fix the typo"
                );
            }
            pos = abs + needle.len();
        }
    }
    Ok(())
}

fn strip_line_comments_preserving_newlines(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.split_inclusive('\n') {
        let mut in_str = false;
        let mut escaped = false;
        let bytes = line.as_bytes();
        let mut cut = line.len();
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            if in_str {
                if escaped {
                    escaped = false;
                } else if b == b'\\' {
                    escaped = true;
                } else if b == b'"' {
                    in_str = false;
                }
            } else if b == b'"' {
                in_str = true;
            } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                cut = i;
                break;
            }
            i += 1;
        }
        out.push_str(&line[..cut]);
        if cut < line.len() && line.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

fn nth_call_arg(after_open_paren: &str, target_idx: usize) -> Option<&str> {
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escaped = false;
    let mut arg_idx = 0usize;
    let mut arg_start = 0usize;
    for (i, ch) in after_open_paren.char_indices() {
        if in_str {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '(' | '[' | '{' => depth += 1,
            ')' => {
                if depth == 0 {
                    return (arg_idx == target_idx).then_some(&after_open_paren[arg_start..i]);
                }
                depth -= 1;
            }
            ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                if arg_idx == target_idx {
                    return Some(&after_open_paren[arg_start..i]);
                }
                arg_idx += 1;
                arg_start = i + 1;
            }
            _ => {}
        }
    }
    None
}

fn extract_exact_string_literal(expr: &str) -> Option<&str> {
    let inner = expr.strip_prefix('"')?.strip_suffix('"')?;
    if inner.contains('"') {
        return None;
    }
    Some(inner)
}

fn verify_ui_svg_guard(root: &Path) -> Result<()> {
    let ui_src = root.join("crates/warmon-ui/src");
    let mut rs_files = Vec::new();
    collect_rs_files(&ui_src, &mut rs_files)?;

    for path in rs_files {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        check_file_raw_svg(&rel, &content)?;
    }

    Ok(())
}

fn verify_ui_theme_tokens_guard(root: &Path) -> Result<()> {
    let ui_src = root.join("crates/warmon-ui/src");
    let mut rs_files = Vec::new();
    collect_rs_files(&ui_src, &mut rs_files)?;

    for path in rs_files {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        check_file_hardcoded_colors(&rel, &content)?;
    }

    Ok(())
}

/// Prevent views from drifting away from `WarMonTheme` (which breaks light/high-contrast presets):
/// forbid raw `HexColor(...)` and `rgb(...)` color literals outside `crates/warmon-ui/src/theme.rs`.
fn check_file_hardcoded_colors(rel_path: &str, content: &str) -> Result<()> {
    if rel_path == THEME_TOKEN_FILE {
        return Ok(());
    }
    for (idx, raw_line) in content.lines().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("//") {
            continue;
        }
        let code = trimmed.split("//").next().unwrap_or("");
        if has_ident_call(code, "HexColor(") || has_ident_call(code, "rgb(") {
            bail!(
                "Hardcoded color literal in `{rel_path}:{}`: derive colors from `WarMonTheme` tokens in `crates/warmon-ui/src/theme.rs` instead of `HexColor(...)` / `rgb(...)`",
                idx + 1
            );
        }
    }
    Ok(())
}

/// Prevent silent invisible icons in GPUI: raw `gpui::svg()` defaults to transparent when
/// `.text_color(...)` is omitted. Route all SVG rendering through `tinted_svg`/`ui_icon` in
/// `components.rs` or `IconName`'s `RenderOnce` impl.
fn check_file_raw_svg(rel_path: &str, content: &str) -> Result<()> {
    if rel_path == SVG_HELPER_FILE {
        return Ok(());
    }
    for (idx, raw_line) in content.lines().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("//") {
            continue;
        }
        let code = trimmed.split("//").next().unwrap_or("");
        if has_ident_call(code, "svg(") {
            bail!(
                "Direct `gpui::svg()` call in `{rel_path}:{}`: use `ui_icon(...)`, `tinted_svg(...)` from `components.rs`, or render `IconName` directly so SVGs always receive an explicit color",
                idx + 1
            );
        }
    }
    Ok(())
}

fn has_ident_call(code: &str, needle: &str) -> bool {
    let bytes = code.as_bytes();
    let mut pos = 0;
    while let Some(found) = code[pos..].find(needle) {
        let abs = pos + found;
        let prev_is_ident = abs > 0
            && (bytes[abs - 1].is_ascii_alphanumeric()
                || bytes[abs - 1] == b'_'
                || bytes[abs - 1] == b'.');
        if !prev_is_ident {
            return true;
        }
        pos = abs + needle.len();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_outside_audited_submodules() {
        let res = check_file_unsafe(
            "crates/warmon-domain/src/lib.rs",
            "fn bad() { unsafe { std::ptr::null::<u8>().read(); } }",
        );
        assert!(res.is_err());
    }

    #[test]
    fn requires_safety_comment_inside_audited_submodule() {
        let missing = check_file_unsafe(
            "crates/warmon-platform/src/windows/mem.rs",
            "fn ok() {\n    unsafe { foo() }\n}",
        );
        assert!(missing.is_err());

        let present = check_file_unsafe(
            "crates/warmon-platform/src/windows/mem.rs",
            "fn ok() {\n    // SAFETY: handle is valid and read-only.\n    unsafe { foo() }\n}",
        );
        assert!(present.is_ok());
    }

    #[test]
    fn rejects_raw_svg_calls_outside_components_module() {
        assert!(
            check_file_raw_svg(
                "crates/warmon-ui/src/shell.rs",
                "div().child(svg().path(\"x.svg\"))",
            )
            .is_err()
        );
        assert!(
            check_file_raw_svg(
                "crates/warmon-ui/src/shell.rs",
                "div().child(gpui::svg().path(\"x.svg\"))",
            )
            .is_err()
        );
        assert!(
            check_file_raw_svg(
                "crates/warmon-ui/src/shell.rs",
                "div().child(tinted_svg(\"nav/lotus_crest.svg\", 16.0, gold))",
            )
            .is_ok()
        );
        assert!(
            check_file_raw_svg(
                "crates/warmon-ui/src/components.rs",
                "svg().path(asset_path).text_color(color.to_gpui_rgb())",
            )
            .is_ok()
        );
    }

    #[test]
    fn rejects_hardcoded_colors_outside_theme_module() {
        assert!(
            check_file_hardcoded_colors(
                "crates/warmon-ui/src/views/foundry.rs",
                ".bg(HexColor(0x001B_2130).to_gpui_rgb())",
            )
            .is_err()
        );
        assert!(
            check_file_hardcoded_colors(
                "crates/warmon-ui/src/views/foundry.rs",
                ".bg(rgb(0x1B2130))",
            )
            .is_err()
        );
        assert!(
            check_file_hardcoded_colors(
                "crates/warmon-ui/src/views/foundry.rs",
                ".bg(theme.palette.surface.to_gpui_rgb())",
            )
            .is_ok()
        );
        assert!(
            check_file_hardcoded_colors(
                "crates/warmon-ui/src/theme.rs",
                "primary: HexColor(0x00D4_A843),",
            )
            .is_ok()
        );
    }

    #[test]
    fn rejects_unknown_game_icon_keys_and_accepts_registered_ones() {
        let valid: HashSet<String> = ["foundry_crafted", "platinum", "foundry_blueprint"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        assert!(
            check_file_game_icon_keys(
                "crates/warmon-ui/src/views/dailies.rs",
                "game_icon(\n    catalog,\n    \"crafted\",\n    IconName::Check,\n    11.0,\n    col,\n)",
                &valid,
            )
            .is_err()
        );
        assert!(
            check_file_game_icon_keys(
                "crates/warmon-ui/src/views/dailies.rs",
                "game_icon(catalog, \"foundry_crafted\", IconName::Check, 11.0, col)",
                &valid,
            )
            .is_ok()
        );
        assert!(
            check_file_game_icon_keys(
                "crates/warmon-ui/src/views/foundry.rs",
                "if let Some(p) = catalog.ui_icon_for(\"foundry_blueprint\") {}",
                &valid,
            )
            .is_ok()
        );
        assert!(
            check_file_game_icon_keys(
                "crates/warmon-ui/src/views/market.rs",
                "currency_readout(catalog, \"unknown_coin\", IconName::Coins, \"1\", c, c, 14.0)",
                &valid,
            )
            .is_err()
        );
    }
}
