# SimpleClip for Linux

A port of SimpleClip for Windows (`~/dv/simpleclip-windows`, GitHub `whoevenisxeno/simpleclip-windows`).

## Rules

- **Never edit the Windows repo.** Read it for reference only.
- **Tell Windows what to change.** Whenever a change here fixes or improves code that Windows shares (anything outside Linux-only capture, portal, PipeWire, VA-API, Hyprland or tray code), add an entry to `docs/FOR-WINDOWS.md` in the same commit: the files, the bug, and the fix. First check the Windows code still has the problem. Leave Linux-only changes out, or note them under "Linux only, skip".
- No em dashes anywhere. No Claude or Anthropic credit in commits or files.
- Test the GUI with GhostDesk (`gd`, skill `ghostdesk`) and always `--sandbox`, so the real config, clips and running recorder are never touched.
- `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` must pass before pushing.
