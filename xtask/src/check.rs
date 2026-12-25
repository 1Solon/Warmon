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
    run_headless_tests(root)?;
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
    #[cfg(target_os = "linux")]
    run_cmd_in_target(
        root,
        "cargo",
        &["check", "-p", "warmon-ui", "--no-default-features"],
        "target/xtask-nofeat",
    )?;
    if is_cargo_subcommand_available("deny") {
        run_cmd(root, "cargo", &["deny", "check"])?;
    } else {
        println!("[xtask] skipping `cargo deny check` (not installed locally; enforced in CI)");
    }
    run_headless_tests(root)?;
    run_ui_tests(root)?;
    println!("[xtask] All workspace + UI check gates passed.");
    Ok(())
}

fn run_headless_tests(root: &Path) -> Result<()> {
    if is_cargo_subcommand_available("nextest") {
        run_cmd(
            root,
            "cargo",
            &["nextest", "run", "--workspace", "--exclude", "warmon-ui"],
        )
    } else {
        run_cmd(root, "cargo", &["test-headless"])
    }
}

fn run_ui_tests(root: &Path) -> Result<()> {
    if is_cargo_subcommand_available("nextest") {
        run_cmd(
            root,
            "cargo",
            &["nextest", "run", "-p", "warmon-ui", "--lib"],
        )
    } else {
        run_cmd(root, "cargo", &["test", "-p", "warmon-ui", "--lib"])
    }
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
    verify_ui_item_icon_hydration_guard(root)?;
    verify_ui_theme_tokens_guard(root)?;
    verify_ui_radius_tokens_guard(root)?;
    verify_ui_game_icon_keys_guard(root)?;
    verify_ui_nav_assets_guard(root)?;
    verify_ui_i18n_default_guard(root)?;
    verify_ui_config_patch_guard(root)?;
    verify_app_watch_send_guard(root)?;
    verify_network_bounded_http_guard(root)?;
    verify_unused_workspace_deps(root)?;
    verify_agents_map_paths(root)?;
    println!(
        "[xtask] check-deps passed: 7-crate DAG, zero gpui leakage, audited unsafe boundaries, UI icon/SVG/theme/radius/i18n/config guards, app atomic watch-send guard, network bounded-HTTP guard, workspace-dep guard, and AGENTS.md path guard verified."
    );
    Ok(())
}

fn run_cmd(root: &Path, program: &str, args: &[&str]) -> Result<()> {
    run_cmd_in_target(root, program, args, "target/xtask")
}

fn run_cmd_in_target(root: &Path, program: &str, args: &[&str], target_subdir: &str) -> Result<()> {
    println!("[xtask] > {program} {}", args.join(" "));
    let mut cmd = Command::new(program);
    cmd.current_dir(root).args(args);
    // Locally isolate check builds in `target/xtask` so they share one warm cache with ad-hoc
    // `CARGO_TARGET_DIR=target/xtask` commands and never collide with `cargo dev`. On CI, leave
    // `CARGO_TARGET_DIR` unset so `Swatinem/rust-cache` hits `target/`.
    if program == "cargo"
        && std::env::var_os("CARGO_TARGET_DIR").is_none()
        && std::env::var_os("CI").is_none()
    {
        cmd.env("CARGO_TARGET_DIR", root.join(target_subdir));
    }
    let status = cmd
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
const NAV_ASSETS_RS_FILE: &str = "crates/warmon-ui/src/assets.rs";
const NAV_ASSETS_DIR: &str = "crates/warmon-ui/assets/nav";
/// Currency UI icon keys intentionally pre-registered in `OFFICIAL_WARFRAME_UI_ICONS` for future
/// currency readouts even when not yet referenced in `crates/warmon-ui/src/`.
const RESERVED_UI_ICON_KEYS: &[&str] = &["aya", "void_traces"];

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

    let mut all_ui_stripped = String::new();
    for path in rs_files {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        check_file_game_icon_keys(&rel, &content, &valid_keys)?;
        let prod_code = strip_cfg_test_modules(&strip_line_comments_preserving_newlines(&content));
        all_ui_stripped.push_str(&prod_code);
        all_ui_stripped.push('\n');
    }

    check_orphaned_game_icon_keys(&valid_keys, &all_ui_stripped)?;
    Ok(())
}

/// Remove `#[cfg(test)]` inline `mod ... { ... }` blocks so test-only string literals cannot
/// mask orphaned icon keys or dead bundled assets in production UI code.
fn strip_cfg_test_modules(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(idx) = rest.find("#[cfg(test)]") {
        out.push_str(&rest[..idx]);
        let after = &rest[idx + "#[cfg(test)]".len()..];
        let Some(brace_rel) = after.find('{') else {
            // Trailing `#[cfg(test)]` item without braces (e.g. `mod tests;`) — skip to `;`.
            if let Some(semi) = after.find(';') {
                rest = &after[semi + 1..];
                continue;
            }
            return out;
        };
        let mut depth = 0usize;
        let mut end_idx = after.len();
        for (i, ch) in after[brace_rel..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        end_idx = brace_rel + i + ch.len_utf8();
                        break;
                    }
                }
                _ => {}
            }
        }
        rest = &after[end_idx..];
    }
    out.push_str(rest);
    out
}

/// Prevent dead keys in `OFFICIAL_WARFRAME_UI_ICONS` from being downloaded and cached on startup
/// after a view or feature is removed. Recognizes only actual icon rendering/registration
/// arguments and helper lookup tables so unrelated string literals cannot mask dead keys.
fn check_orphaned_game_icon_keys(
    valid_keys: &HashSet<String>,
    all_ui_stripped: &str,
) -> Result<()> {
    let referenced = extract_referenced_game_icon_keys(all_ui_stripped);
    let mut orphans: Vec<&str> = valid_keys
        .iter()
        .map(String::as_str)
        .filter(|key| !RESERVED_UI_ICON_KEYS.contains(key) && !referenced.contains(*key))
        .collect();
    orphans.sort_unstable();
    if !orphans.is_empty() {
        bail!(
            "Orphaned key(s) in `OFFICIAL_WARFRAME_UI_ICONS` (`{ICON_CACHE_FILE}`) not referenced by icon rendering/registration in `crates/warmon-ui/src/`: {orphans:?}"
        );
    }
    Ok(())
}

fn extract_referenced_game_icon_keys(src: &str) -> HashSet<String> {
    let mut out = HashSet::new();

    // 1. Direct icon rendering / lookup calls: extract string literals from the icon-key argument.
    for (needle, key_arg_idx) in [
        ("game_icon(", 1usize),
        ("currency_readout(", 1usize),
        ("ui_icon_for(", 0usize),
        ("CategoryIconSource::Game(", 0usize),
    ] {
        let bytes = src.as_bytes();
        let mut pos = 0;
        while let Some(found) = src[pos..].find(needle) {
            let abs = pos + found;
            let prev_is_ident = abs > 0
                && (bytes[abs - 1].is_ascii_alphanumeric()
                    || bytes[abs - 1] == b'_'
                    || (bytes[abs - 1] == b'.' && needle != "ui_icon_for("));
            let is_fn_decl = src[..abs].trim_end().ends_with("fn");
            if !prev_is_ident
                && !is_fn_decl
                && let Some(arg_text) = nth_call_arg(&src[abs + needle.len()..], key_arg_idx)
            {
                collect_string_literals(arg_text, &mut out);
            }
            pos = abs + needle.len();
        }
    }

    // 2. Struct-variant nav registrations: `NavIcon::Game { key: "...", .. }`.
    let mut pos = 0;
    while let Some(found) = src[pos..].find("NavIcon::Game") {
        let after = &src[pos + found + "NavIcon::Game".len()..];
        if let Some(block) = extract_delimited_block(after, '{', '}')
            && let Some(key_pos) = block.find("key:")
        {
            let tail = block[key_pos + "key:".len()..].trim_start();
            if let Some(lit) = leading_string_literal(tail) {
                out.insert(lit.to_owned());
            }
        }
        pos += found + "NavIcon::Game".len();
    }

    // 3. Dedicated icon-key mapping functions and category-icon tables.
    for fn_header in [
        "fn relic_era_icon_key(",
        "fn world_cycle_icon_key(",
        "fn polarity_icon_key(",
    ] {
        let mut pos = 0;
        while let Some(found) = src[pos..].find(fn_header) {
            let after = &src[pos + found + fn_header.len()..];
            if let Some(body) = extract_delimited_block(after, '{', '}') {
                collect_string_literals(body, &mut out);
            }
            pos += found + fn_header.len();
        }
    }
    let mut pos = 0;
    while let Some(found) = src[pos..].find("const FOUNDRY_CATEGORIES:") {
        let after = &src[pos + found + "const FOUNDRY_CATEGORIES:".len()..];
        if let Some(eq) = after.find('=')
            && let Some(arr) = extract_delimited_block(&after[eq + 1..], '[', ']')
        {
            collect_string_literals(arr, &mut out);
        }
        pos += found + "const FOUNDRY_CATEGORIES:".len();
    }

    out
}

fn extract_delimited_block(src: &str, open: char, close: char) -> Option<&str> {
    let start_rel = src.find(open)?;
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escaped = false;
    for (i, ch) in src[start_rel..].char_indices() {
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
        if ch == '"' {
            in_str = true;
            continue;
        }
        if ch == open {
            depth += 1;
        } else if ch == close {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(&src[start_rel + open.len_utf8()..start_rel + i]);
            }
        }
    }
    None
}

fn leading_string_literal(src: &str) -> Option<&str> {
    let rest = src.strip_prefix('"')?;
    let mut escaped = false;
    for (i, ch) in rest.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            return Some(&rest[..i]);
        }
    }
    None
}

fn collect_string_literals(src: &str, out: &mut HashSet<String>) {
    let mut rest = src;
    while let Some(idx) = rest.find('"') {
        let after = &rest[idx..];
        if let Some(lit) = leading_string_literal(after) {
            out.insert(lit.to_owned());
            rest = &after[1 + lit.len() + 1..];
        } else {
            break;
        }
    }
}

/// Ensure every bundled `.png`/`.svg` under `crates/warmon-ui/assets/nav/` is registered in
/// `assets.rs` and referenced in `crates/warmon-ui/src/` (prevents dead binary assets after
/// removing a view or nav entry).
fn verify_ui_nav_assets_guard(root: &Path) -> Result<()> {
    let nav_dir = root.join(NAV_ASSETS_DIR);
    let mut disk_files = HashSet::new();
    for entry in std::fs::read_dir(&nav_dir)
        .with_context(|| format!("failed to read {}", nav_dir.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        if matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("png" | "svg")
        ) && let Some(name) = path.file_name().and_then(|n| n.to_str())
        {
            disk_files.insert(name.to_owned());
        }
    }

    let assets_src = std::fs::read_to_string(root.join(NAV_ASSETS_RS_FILE))
        .with_context(|| format!("failed to read {NAV_ASSETS_RS_FILE}"))?;
    let registered = extract_registered_nav_assets(&assets_src);

    let ui_src = root.join("crates/warmon-ui/src");
    let mut rs_files = Vec::new();
    collect_rs_files(&ui_src, &mut rs_files)?;
    let mut all_ui_stripped = String::new();
    for path in rs_files {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if rel == NAV_ASSETS_RS_FILE {
            continue;
        }
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        all_ui_stripped.push_str(&strip_cfg_test_modules(
            &strip_line_comments_preserving_newlines(&content),
        ));
        all_ui_stripped.push('\n');
    }

    check_nav_assets(&disk_files, &registered, &all_ui_stripped)
}

fn extract_registered_nav_assets(assets_src: &str) -> HashSet<String> {
    let stripped = strip_line_comments_preserving_newlines(assets_src);
    let mut out = HashSet::new();
    let needle = "nav_asset!(\"";
    let mut pos = 0;
    while let Some(found) = stripped[pos..].find(needle) {
        let start = pos + found + needle.len();
        if let Some(end) = stripped[start..].find('"') {
            out.insert(stripped[start..start + end].to_owned());
            pos = start + end + 1;
        } else {
            break;
        }
    }
    out
}

fn check_nav_assets(
    disk_files: &HashSet<String>,
    registered: &HashSet<String>,
    ui_sources_without_assets_rs: &str,
) -> Result<()> {
    let mut unregistered: Vec<&str> = disk_files
        .difference(registered)
        .map(String::as_str)
        .collect();
    unregistered.sort_unstable();
    if !unregistered.is_empty() {
        bail!(
            "Unregistered file(s) in `{NAV_ASSETS_DIR}` missing from `{NAV_ASSETS_RS_FILE}`: {unregistered:?}"
        );
    }

    let referenced = extract_referenced_nav_assets(ui_sources_without_assets_rs);
    let mut unreferenced: Vec<&str> = registered
        .iter()
        .map(String::as_str)
        .filter(|name| !referenced.contains(*name))
        .collect();
    unreferenced.sort_unstable();
    if !unreferenced.is_empty() {
        bail!(
            "Orphaned bundled nav asset(s) registered in `{NAV_ASSETS_RS_FILE}` but unreferenced by nav registration/rendering in `crates/warmon-ui/src/`: {unreferenced:?}"
        );
    }
    Ok(())
}

fn extract_referenced_nav_assets(src: &str) -> HashSet<String> {
    let mut out = HashSet::new();

    // 1. Struct-field registrations: `asset_path: "nav/<file>"`.
    let mut pos = 0;
    while let Some(found) = src[pos..].find("asset_path:") {
        let tail = src[pos + found + "asset_path:".len()..].trim_start();
        if let Some(lit) = leading_string_literal(tail)
            && let Some(name) = lit.strip_prefix("nav/")
        {
            out.insert(name.to_owned());
        }
        pos += found + "asset_path:".len();
    }

    // 2. Rendering / bundled-icon calls: `tinted_svg("nav/...")`, `tinted_svg_sized("nav/...")`,
    //    `img("nav/...")`, `CategoryIconSource::Bundled("nav/...")`.
    for needle in [
        "tinted_svg(",
        "tinted_svg_sized(",
        "img(",
        "CategoryIconSource::Bundled(",
    ] {
        let bytes = src.as_bytes();
        let mut pos = 0;
        while let Some(found) = src[pos..].find(needle) {
            let abs = pos + found;
            let prev_is_ident = abs > 0
                && (bytes[abs - 1].is_ascii_alphanumeric()
                    || bytes[abs - 1] == b'_'
                    || bytes[abs - 1] == b'.');
            let is_fn_decl = src[..abs].trim_end().ends_with("fn");
            if !prev_is_ident
                && !is_fn_decl
                && let Some(arg_text) = nth_call_arg(&src[abs + needle.len()..], 0)
                && let Some(lit) = extract_exact_string_literal(arg_text.trim())
                && let Some(name) = lit.strip_prefix("nav/")
            {
                out.insert(name.to_owned());
            }
            pos = abs + needle.len();
        }
    }

    out
}

/// Prevent dead entries from lingering in root `[workspace.dependencies]` after a crate or feature
/// is removed.
fn verify_unused_workspace_deps(root: &Path) -> Result<()> {
    let root_toml = std::fs::read_to_string(root.join("Cargo.toml"))
        .context("failed to read root Cargo.toml")?;
    let mut member_manifests = Vec::new();
    let crates_dir = root.join("crates");
    for entry in std::fs::read_dir(&crates_dir)
        .with_context(|| format!("failed to read {}", crates_dir.display()))?
    {
        let manifest = entry?.path().join("Cargo.toml");
        if manifest.is_file() {
            member_manifests.push(std::fs::read_to_string(&manifest)?);
        }
    }
    let xtask_manifest = root.join("xtask/Cargo.toml");
    if xtask_manifest.is_file() {
        member_manifests.push(std::fs::read_to_string(xtask_manifest)?);
    }

    check_unused_workspace_deps(&root_toml, &member_manifests)
}

fn check_unused_workspace_deps(root_toml: &str, member_manifests: &[String]) -> Result<()> {
    let mut in_ws_deps = false;
    let mut declared = Vec::new();
    for raw_line in root_toml.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            in_ws_deps = line == "[workspace.dependencies]";
            continue;
        }
        if in_ws_deps
            && let Some((name, _)) = line.split_once('=')
            && !name.trim().is_empty()
        {
            declared.push(name.trim().to_owned());
        }
    }

    let mut used = HashSet::new();
    for manifest in member_manifests {
        let mut in_deps = false;
        for raw_line in manifest.lines() {
            let line = raw_line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') {
                in_deps = line.ends_with("dependencies]");
                continue;
            }
            if in_deps
                && let Some((name, _)) = line.split_once('=')
                && !name.trim().is_empty()
            {
                used.insert(name.trim().to_owned());
            }
        }
    }

    let mut unused: Vec<&str> = declared
        .iter()
        .map(String::as_str)
        .filter(|dep| !used.contains(*dep))
        .collect();
    unused.sort_unstable();
    if !unused.is_empty() {
        bail!(
            "Unused `[workspace.dependencies]` entry(ies) in root `Cargo.toml` not referenced by any member crate: {unused:?}"
        );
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

fn verify_ui_item_icon_hydration_guard(root: &Path) -> Result<()> {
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
        check_file_direct_local_icon(&rel, &content)?;
    }

    Ok(())
}

/// Prevent views from rendering uncached item-icon placeholders without requesting hydration:
/// forbid direct `.local_icon_for(` calls outside `crates/warmon-ui/src/components.rs` so all
/// catalog item-icon lookups flow through `resolve_item_icon(...)` / `item_artwork(...)`.
fn check_file_direct_local_icon(rel_path: &str, content: &str) -> Result<()> {
    if rel_path == SVG_HELPER_FILE {
        return Ok(());
    }
    let stripped = strip_line_comments_preserving_newlines(content);
    for (idx, line) in stripped.lines().enumerate() {
        if line.contains(".local_icon_for(") {
            bail!(
                "Direct `CatalogState::local_icon_for(...)` call in `{rel_path}:{}`: use `components::resolve_item_icon(...)` or `components::item_artwork(...)` so missing icons are always queued for hydration",
                idx + 1
            );
        }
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

fn verify_ui_radius_tokens_guard(root: &Path) -> Result<()> {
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
        check_file_hardcoded_radii(&rel, &content)?;
    }

    Ok(())
}

/// Prevent views from drifting away from `WarMonTheme`'s corner-radius scale:
/// forbid hardcoded `.rounded*(px(<number>))` literals outside `crates/warmon-ui/src/theme.rs`.
fn check_file_hardcoded_radii(rel_path: &str, content: &str) -> Result<()> {
    const ROUNDED_CALLS: &[&str] = &[
        ".rounded(px(",
        ".rounded_t(px(",
        ".rounded_b(px(",
        ".rounded_l(px(",
        ".rounded_r(px(",
        ".rounded_tl(px(",
        ".rounded_tr(px(",
        ".rounded_bl(px(",
        ".rounded_br(px(",
    ];
    if rel_path == THEME_TOKEN_FILE {
        return Ok(());
    }
    for (idx, raw_line) in content.lines().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("//") {
            continue;
        }
        let code = trimmed.split("//").next().unwrap_or("");
        for needle in ROUNDED_CALLS {
            let mut pos = 0;
            while let Some(found) = code[pos..].find(needle) {
                let arg_start = pos + found + needle.len();
                let arg = code[arg_start..].trim_start();
                if arg.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                    bail!(
                        "Hardcoded corner radius literal in `{rel_path}:{}`: use `theme.radius_*()` / `RADIUS_*` tokens from `crates/warmon-ui/src/theme.rs` or `.rounded_none()`",
                        idx + 1
                    );
                }
                pos = arg_start;
            }
        }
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

fn verify_agents_map_paths(root: &Path) -> Result<()> {
    let agents_path = root.join("AGENTS.md");
    if !agents_path.exists() {
        return Ok(());
    }
    let content = std::fs::read_to_string(&agents_path)
        .with_context(|| format!("failed to read {}", agents_path.display()))?;
    check_agents_map_paths(root, &content)
}

fn check_agents_map_paths(root: &Path, content: &str) -> Result<()> {
    check_agents_map_paths_with(content, |rel| root.join(rel).exists())
}

fn check_agents_map_paths_with(content: &str, exists: impl Fn(&str) -> bool) -> Result<()> {
    const REPO_PREFIXES: &[&str] = &[
        "crates/",
        "docs/",
        "xtask/",
        ".github/",
        "packaging/",
        "tests/",
    ];
    const ROOT_FILES: &[&str] = &[
        "CODING_STANDARDS.md",
        "GLOSSARY.md",
        "README.md",
        "Cargo.toml",
        "deny.toml",
        "rustfmt.toml",
    ];

    let mut missing = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let mut rest = line;
        while let Some(start) = rest.find('`') {
            rest = &rest[start + 1..];
            let Some(end) = rest.find('`') else {
                break;
            };
            let token = &rest[..end];
            rest = &rest[end + 1..];

            if token.is_empty()
                || token.contains(char::is_whitespace)
                || token.contains(['*', '{', '}', '<', '>'])
            {
                continue;
            }
            let is_repo_path =
                REPO_PREFIXES.iter().any(|p| token.starts_with(p)) || ROOT_FILES.contains(&token);
            if is_repo_path && !exists(token) {
                missing.push(format!(
                    "AGENTS.md:{} references missing path `{token}`",
                    idx + 1
                ));
            }
        }
    }

    if !missing.is_empty() {
        bail!(
            "Broken workspace pointer(s) in AGENTS.md:\n  {}",
            missing.join("\n  ")
        );
    }
    Ok(())
}

/// Prevent `warmon-app` from clobbering concurrent watch-slice updates via `borrow().clone()` +
/// `.send(Arc::new(...))`; require atomic `send_modify` / `send_if_modified` instead.
fn verify_app_watch_send_guard(root: &Path) -> Result<()> {
    let app_src = root.join("crates/warmon-app/src");
    let mut rs_files = Vec::new();
    collect_rs_files(&app_src, &mut rs_files)?;
    for path in rs_files {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        check_file_watch_send(&rel, &content)?;
    }
    Ok(())
}

fn check_file_watch_send(rel_path: &str, content: &str) -> Result<()> {
    let prod = strip_cfg_test_modules(&strip_line_comments_preserving_newlines(content));
    for (idx, line) in prod.lines().enumerate() {
        if line.contains(".send(Arc::new(") {
            bail!(
                "Non-atomic watch slice `.send(Arc::new(...))` in `{rel_path}:{}`: use `send_modify` or `send_if_modified`",
                idx + 1
            );
        }
    }
    Ok(())
}

/// Prevent UI views/overlays from hardcoding `en-US` via `I18n::default()` instead of reading the
/// active `I18n` GPUI global.
fn verify_ui_i18n_default_guard(root: &Path) -> Result<()> {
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
        check_file_ui_i18n_default(&rel, &content)?;
    }
    Ok(())
}

fn check_file_ui_i18n_default(rel_path: &str, content: &str) -> Result<()> {
    let prod = strip_cfg_test_modules(&strip_line_comments_preserving_newlines(content));
    for (idx, line) in prod.lines().enumerate() {
        if line.contains("I18n::default()") {
            bail!(
                "Hardcoded `I18n::default()` in `{rel_path}:{}`: read the active `I18n` global from GPUI context",
                idx + 1
            );
        }
    }
    Ok(())
}

/// Prevent UI callers from sending full-snapshot config replacements that clobber concurrent
/// background/bounds/KIM mutations; route UI changes through field-level `patch_*` methods.
fn verify_ui_config_patch_guard(root: &Path) -> Result<()> {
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
        check_file_ui_config_patch(&rel, &content)?;
    }
    Ok(())
}

fn check_file_ui_config_patch(rel_path: &str, content: &str) -> Result<()> {
    let prod = strip_cfg_test_modules(&strip_line_comments_preserving_newlines(content));
    for (idx, line) in prod.lines().enumerate() {
        for forbidden in [
            "AppCommand::UpdateConfig(",
            "AppCommand::UpdateOverlayConfig(",
            "AppCommand::UpdateWorkspaces(",
        ] {
            if line.contains(forbidden) {
                bail!(
                    "Full-snapshot config replacement `{forbidden}` in `{rel_path}:{}`: use field-level `patch_config`, `patch_overlay_config`, or `patch_workspaces`",
                    idx + 1
                );
            }
        }
    }
    Ok(())
}

/// Require every production HTTP body consumption in `warmon-network` to go through
/// `read_response_bounded` / `read_text_bounded` / `read_json_bounded` so oversized or chunked
/// upstream payloads can never exhaust memory.
fn verify_network_bounded_http_guard(root: &Path) -> Result<()> {
    let net_src = root.join("crates/warmon-network/src");
    let mut rs_files = Vec::new();
    collect_rs_files(&net_src, &mut rs_files)?;
    for path in rs_files {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        check_file_bounded_http(&rel, &content)?;
    }
    Ok(())
}

fn check_file_bounded_http(rel_path: &str, content: &str) -> Result<()> {
    let prod = strip_cfg_test_modules(&strip_line_comments_preserving_newlines(content));
    for needle in [".bytes()", ".text()", ".json()", ".json::<"] {
        let mut pos = 0;
        while let Some(found) = prod[pos..].find(needle) {
            let abs = pos + found;
            let after = &prod[abs + needle.len()..];
            let tail = if needle == ".json::<" {
                let mut depth = 1usize;
                let mut end = None;
                for (i, ch) in after.char_indices() {
                    match ch {
                        '<' => depth += 1,
                        '>' => {
                            depth = depth.saturating_sub(1);
                            if depth == 0 {
                                end = Some(i + 1);
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                end.and_then(|i| after[i..].strip_prefix("()"))
            } else {
                Some(after)
            };
            if let Some(rest) = tail
                && rest.trim_start().starts_with(".await")
            {
                let line = prod[..abs].bytes().filter(|&b| b == b'\n').count() + 1;
                bail!(
                    "Unbounded HTTP body read `{needle}...await` in `{rel_path}:{line}`: use `crate::read_response_bounded`, `read_text_bounded`, or `read_json_bounded`"
                );
            }
            pos = abs + needle.len();
        }
    }
    Ok(())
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
    fn rejects_hardcoded_radii_outside_theme_module() {
        assert!(
            check_file_hardcoded_radii("crates/warmon-ui/src/shell.rs", "div().rounded(px(7.0))",)
                .is_err()
        );
        assert!(
            check_file_hardcoded_radii(
                "crates/warmon-ui/src/views/foundry.rs",
                "div().rounded_tr(px(3.0))",
            )
            .is_err()
        );
        assert!(
            check_file_hardcoded_radii(
                "crates/warmon-ui/src/shell.rs",
                "div().rounded(theme.radius_md())",
            )
            .is_ok()
        );
        assert!(
            check_file_hardcoded_radii(
                "crates/warmon-ui/src/primitives.rs",
                "div().rounded(px(RADIUS_XS))",
            )
            .is_ok()
        );
        assert!(
            check_file_hardcoded_radii(
                "crates/warmon-ui/src/views/relics.rs",
                "div().rounded_none()",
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

    #[test]
    fn rejects_stale_repo_paths_in_agents_md() {
        let existing = [
            "crates/warmon-storage/schema/cache.sql",
            "CODING_STANDARDS.md",
        ];
        let ok_doc = "Read `crates/warmon-storage/schema/cache.sql`, `.agents/rules/local-only.md`, and `CODING_STANDARDS.md` (ignore `target/xtask` and `cargo xtask check-all`).";
        assert!(check_agents_map_paths_with(ok_doc, |p| existing.contains(&p)).is_ok());

        let stale_doc = "Read `crates/warmon-storage/schema/user.sql` before querying.";
        assert!(check_agents_map_paths_with(stale_doc, |p| existing.contains(&p)).is_err());
    }

    #[test]
    fn rejects_direct_local_icon_for_outside_components_module() {
        assert!(
            check_file_direct_local_icon(
                "crates/warmon-ui/src/views/stats.rs",
                "if let Some(p) = catalog.local_icon_for(path) {}",
            )
            .is_err()
        );
        assert!(
            check_file_direct_local_icon(
                "crates/warmon-ui/src/views/stats.rs",
                "if let Some(p) = resolve_item_icon(catalog, path, &mut missing) {}",
            )
            .is_ok()
        );
        assert!(
            check_file_direct_local_icon(
                "crates/warmon-ui/src/components.rs",
                "if let Some(p) = catalog.local_icon_for(path) {}",
            )
            .is_ok()
        );
    }

    #[test]
    fn rejects_orphaned_game_icon_keys_but_allows_reserved_currencies() {
        let valid: HashSet<String> = ["platinum", "aya", "dead_key"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        assert!(check_orphaned_game_icon_keys(&valid, r#"game_icon(c, "platinum")"#).is_err());

        let clean: HashSet<String> = ["platinum", "aya"].into_iter().map(str::to_owned).collect();
        assert!(check_orphaned_game_icon_keys(&clean, r#"game_icon(c, "platinum")"#).is_ok());

        // Test-only references inside `#[cfg(test)] mod tests { ... }` must not satisfy the guard.
        let with_test_only = strip_cfg_test_modules(
            r#"
            fn prod() { game_icon(c, "platinum"); }
            #[cfg(test)]
            mod tests {
                #[test]
                fn t() { game_icon(c, "dead_key"); }
            }
            "#,
        );
        assert!(check_orphaned_game_icon_keys(&valid, &with_test_only).is_err());

        // Unrelated production string literals must NOT satisfy the orphan guard.
        let unrelated_prod = r#"
            fn prod() {
                let _ = "dead_key";
                game_icon(c, "platinum");
            }
        "#;
        assert!(check_orphaned_game_icon_keys(&valid, unrelated_prod).is_err());
    }

    #[test]
    fn rejects_unregistered_or_unreferenced_bundled_nav_assets() {
        let disk: HashSet<String> = ["world.png", "orphan.png"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let reg: HashSet<String> = ["world.png"].into_iter().map(str::to_owned).collect();
        assert!(check_nav_assets(&disk, &reg, r#"asset_path: "nav/world.png""#).is_err());

        let reg_all: HashSet<String> = ["world.png", "orphan.png"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        assert!(check_nav_assets(&disk, &reg_all, r#"asset_path: "nav/world.png""#).is_err());
        // Unrelated production string literal must NOT satisfy the nav asset guard.
        assert!(
            check_nav_assets(
                &disk,
                &reg_all,
                r#"asset_path: "nav/world.png" let _ = "nav/orphan.png";"#,
            )
            .is_err()
        );
        assert!(
            check_nav_assets(
                &disk,
                &reg_all,
                r#"asset_path: "nav/world.png" asset_path: "nav/orphan.png""#,
            )
            .is_ok()
        );
    }

    #[test]
    fn rejects_unused_workspace_dependencies() {
        let root = "[workspace.dependencies]\nserde = \"1\"\ntiny-skia = \"0.11\"\n";
        let members = vec!["[dependencies]\nserde = { workspace = true }\n".to_owned()];
        assert!(check_unused_workspace_deps(root, &members).is_err());

        let members_all = vec![
            "[dependencies]\nserde = { workspace = true }\n[dev-dependencies]\ntiny-skia = { workspace = true }\n"
                .to_owned(),
        ];
        assert!(check_unused_workspace_deps(root, &members_all).is_ok());
    }

    #[test]
    fn rejects_watch_clone_and_send_in_warmon_app() {
        assert!(
            check_file_watch_send(
                "crates/warmon-app/src/lib.rs",
                "fn bad() { let _ = mkt_tx.send(Arc::new(next)); }",
            )
            .is_err()
        );
        assert!(
            check_file_watch_send(
                "crates/warmon-app/src/lib.rs",
                "fn ok() { mkt_tx.send_modify(|arc| { *arc = Arc::new(next); }); }",
            )
            .is_ok()
        );
    }

    #[test]
    fn rejects_hardcoded_i18n_default_and_full_config_replace_in_ui() {
        assert!(
            check_file_ui_i18n_default(
                "crates/warmon-ui/src/kim_overlay.rs",
                "fn render() { let i = I18n::default(); }",
            )
            .is_err()
        );
        assert!(
            check_file_ui_i18n_default(
                "crates/warmon-ui/src/i18n.rs",
                "#[cfg(test)]\nmod tests { fn t() { let _ = I18n::default(); } }",
            )
            .is_ok()
        );
        assert!(
            check_file_ui_config_patch(
                "crates/warmon-ui/src/shell.rs",
                "fn finish() { app.dispatch(AppCommand::UpdateConfig(Box::new(cfg))); }",
            )
            .is_err()
        );
        assert!(
            check_file_ui_config_patch(
                "crates/warmon-ui/src/shell.rs",
                "fn finish() { app.patch_config(|c| c.setup_completed = true); }",
            )
            .is_ok()
        );
    }

    #[test]
    fn rejects_unbounded_http_response_reads_in_warmon_network() {
        assert!(
            check_file_bounded_http(
                "crates/warmon-network/src/world_state.rs",
                "async fn bad(resp: Response) { let _ = resp.json::<Value>().await; }",
            )
            .is_err()
        );
        assert!(
            check_file_bounded_http(
                "crates/warmon-network/src/catalog_sync.rs",
                "async fn bad(resp: Response) { let _ = resp.text().await; }",
            )
            .is_err()
        );
        assert!(
            check_file_bounded_http(
                "crates/warmon-network/src/catalog_sync.rs",
                "async fn ok(resp: Response) { let _ = crate::read_json_bounded::<Value>(resp, 1024, \"ok\").await; }",
            )
            .is_ok()
        );
    }
}
