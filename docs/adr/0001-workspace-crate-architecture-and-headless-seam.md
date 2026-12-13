# 7-Crate Workspace DAG and Headless Tokio-to-GPUI Seam

We partition WarMon into a strict unidirectional 7-crate Cargo workspace (`warmon-domain` ← `warmon-storage`, `warmon-network`, `warmon-ocr`, `warmon-platform` ← `warmon-app` ← `warmon-ui` + `warmon` binary) where only `warmon-ui` may depend on `gpui` / `gpui-kit`. All headless background IO runs on a dedicated Tokio runtime owned by `warmon-app` and bridges into GPUI's foreground (`smol`) executor via a narrow `AppHandle` (`dispatch(AppCommand)`, `tokio::sync::watch`-published `Arc<State>` snapshots, and a bounded `AppEvent` channel), while OS hooks bound to the GUI message loop (`tray-icon`, `global-hotkey`, Win32 `HWND` click-through, Wayland `LayerShell`, X11 XShape) live inside `warmon-ui`'s OS-cfg shell module rather than `warmon-platform`.

## Considered Options

- **3–4 coarse crates (`warmon-core`, `warmon-platform`, `warmon-ui`):** Rejected because every pure-math/parser test would pull in `rusqlite`, `reqwest`, and `ort`, and zero-IO domain boundaries would rely on convention instead of Cargo compile-time enforcement.
- **12+ micro-crates:** Rejected due to boilerplate, orphan-rule friction, and shallow pass-through interfaces.
- **Pure `smol` / runtime-agnostic async everywhere:** Rejected because `reqwest`, `tokio-tungstenite`, `ashpd`, and scheduler/test tooling assume Tokio; isolating Tokio inside `warmon-app` keeps headless crates natively `#[tokio::test]`-able without leaking Tokio into GPUI rendering.
- **Repository traits over `warmon-storage`:** Rejected as a hypothetical seam (SQLite is the only database engine); testing against real `SQLite :memory:` with production migrations provides higher fidelity and zero mock drift.
- **Placing tray/hotkeys/overlay-handle hooks in `warmon-platform`:** Rejected because `tray-icon` and `global-hotkey` must run on GPUI's Win32 message-loop thread inside `Application::run`, and overlay click-through needs GPUI's `HasWindowHandle` / `WindowKind::LayerShell`; keeping them in `warmon-ui` preserves a 100% `gpui`-free headless stack.

## Consequences

- `cargo test-headless` (`cargo test --workspace --exclude warmon-ui`) compiles and runs all domain, storage, network, OCR-logic, platform-fake, and full `warmon-app` integration tests without a GPU, display server, Windows SDK `fxc.exe`, Linux `libpipewire-0.3-dev`, or ONNX Runtime dylib.
- `#![deny(unsafe_code)]` is enforced by default across the workspace, with explicit crate-level opt-in confined to documented FFI submodules in `warmon-platform`, `warmon-ocr`, and `warmon-ui::platform_window`.
- `warmon-ui` never blocks the render thread on SQLite or HTTP; every view reads cheap `Arc` snapshots and dispatches typed `AppCommand` intents.
- A single `warmon` binary handles pre-GPUI CLI subcommands (such as Linux Sway/wlroots `warmon trigger <action>` over a Unix socket) before initializing GPUI.
