# Rapid Notes (GPUI)

Lightweight, translucent Windows 11 Markdown scratchpad and local note-taking app built with Rust, GPUI, and `gpui_glass_ui`.

## Features

- Frameless Windows 11 DWM Acrylic glass window with `Dark`, `Light`, and `System` themes, customizable opacity, colors, and background patterns
- System tray integration, Always on Top pin, and global summon/hide hotkey (`Win+Shift+A` by default)
- Live Markdown syntax highlighting, smart list continuation, and clickable checklists
- Live inline math evaluation (arithmetic, variables, percentages, currencies, and `sum`/`avg`)
- Horizontal note switching (`Alt + Scroll`, `Alt+Left`/`Alt+Right`), quick search (`Ctrl+F`), and At-a-Glance grid (`Alt+A`)
- Dedicated glass Settings window (`Ctrl+,`) for editor, appearance, keybinds, and system options

## Building & Running

Requires Windows 11 and a Rust toolchain supporting the 2024 edition. Place `gpui_glass_ui` and `rapid_notes_gpui` side by side (`../gpui_glass_ui` path dependency), then run:

```powershell
cargo run --release
```

Run unit tests with:

```powershell
cargo test
```

## Storage

- Notes are saved as plain `.md` files in `notes/` next to the executable (or a custom folder set in Settings).
- Settings are stored in `rapid_notes_config.json` next to the executable.

## License

Licensed under the [MIT License](LICENSE).
