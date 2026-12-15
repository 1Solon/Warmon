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
    println!(
        "[xtask] check-deps passed: 7-crate DAG, zero gpui leakage, audited unsafe boundaries, and SVG tint guard verified."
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
        if has_raw_svg_call(code) {
            bail!(
                "Direct `gpui::svg()` call in `{rel_path}:{}`: use `ui_icon(...)`, `tinted_svg(...)` from `components.rs`, or render `IconName` directly so SVGs always receive an explicit color",
                idx + 1
            );
        }
    }
    Ok(())
}

fn has_raw_svg_call(code: &str) -> bool {
    let bytes = code.as_bytes();
    let needle = b"svg(";
    let mut pos = 0;
    while let Some(found) = code[pos..].find("svg(") {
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
}
