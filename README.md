<img src="assets/icon.svg" width="64" height="64" alt="WarMon">

# WarMon

**WarMon** is a standalone, clean-room Rust/GPUI desktop companion for Warframe targeting **Windows** and **Linux**.

## Architecture & Specification

The full architecture, domain language, subsystem specifications, and ordered implementation milestones are locked and ready for execution:

- **[docs/SPEC.md](docs/SPEC.md)** — Master specification index, architectural invariants, asset packaging policy (`xtask`), and prototype salvage map.
- **[docs/MILESTONES.md](docs/MILESTONES.md)** — Ordered 7-milestone (`M0`–`M6`) implementation plan with PR-sized sub-slices (`Mx.y`) and Windows+Linux parity gates.
- **[docs/VERIFICATION_CHECKLIST.md](docs/VERIFICATION_CHECKLIST.md)** — Milestone-gated live-game manual verification checklist for Windows and Linux.
- **[GLOSSARY.md](GLOSSARY.md)** — Canonical ubiquitous language for the WarMon domain.
- **[docs/adr/](docs/adr/)** — Architecture Decision Records (`ADR-0001` through `ADR-0007`).
- **[docs/spec/](docs/spec/)** — Detailed subsystem specifications (`01-workspace-architecture.md` through `12-testing-and-verification.md`).

## Status

Specification phase complete (`M0` workspace scaffolding is the next step — see [docs/MILESTONES.md](docs/MILESTONES.md#m0--workspace-scaffold-tooling-ci--asset-pipeline)).

## Credits

- Digital Extremes' Public Export, the official [Warframe Wiki](https://wiki.warframe.com) and [browse.wf](https://browse.wf): item data and game icons
- [WFHelper](https://github.com/WFHelper/wfhelper): the **Sidebar** nav icons, taken from WFHelper and resized for WarMon. WFHelper's code is MIT-licensed, but the icon artwork is Warframe interface art owned by Digital Extremes and is not covered by that licence (see `crates/warmon-ui/assets/nav/NOTICE.md`)
- [warframe.market](https://warframe.market): prices and order data

## Disclaimer

Unofficial fan project, not affiliated with or endorsed by Digital Extremes. "Warframe" and related assets are property of Digital Extremes Ltd.
