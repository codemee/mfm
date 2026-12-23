# Technical notes

[繁體中文](architecture.md) ｜ [User guide](../README.en.md)

## Stack

| Purpose | Crate |
|---|---|
| UI | `eframe` / `egui` 0.38 (DX12 on Windows) |
| Panes and tabs | `egui_dock` 0.23 |
| Virtualized list | `egui_extras::TableBuilder` |
| Folder watching | `notify` |
| Syntax highlighting, color schemes | [`egui-kit`](https://github.com/codemee/egui-kit), shared with FEditor |
| Settings | `serde` + `ron` |
| Windows integration | `windows` crate |

## Modules

```
src/
├─ main.rs          startup
├─ app.rs           layout, shortcuts, actions, background events
├─ chrome.rs        main toolbar that doubles as the title bar
├─ settings.rs      the "⋯" panel: language, appearance, colors
├─ i18n.rs          interface language and English table
├─ feditor/         FEditor-related parts: reading its settings, folder precedence
├─ tab.rs           one tab: path, history, sorting, filter, selection
├─ layout.rs        pane zoom and restore
├─ fs.rs            background listing, watching, natural sort
├─ sidebar.rs       Quick access, favorites and folder tree
├─ preview.rs       preview pane
├─ thumbs.rs        thumbnail workers and cache
├─ dnd.rs           drag-and-drop rules and drop zones (portable)
├─ config.rs        settings
├─ theme.rs         applies color schemes, toolbar icons
├─ views/           details list, icon view, path bar, box selection
└─ platform/
   ├─ windows/      context menu, file operations, clipboard, drag and drop, icons,
   │                Quick access, window behavior for the custom title bar
   └─ other.rs      placeholders for other platforms
assets/             application icon and its generator (`uv run assets/make_icon.py`)
build.rs            embeds the icon in the exe
```

Upper layers use only what `platform` exports and never check the OS themselves.

## Modules shared with FEditor

```
            ┌─ egui-kit-syntax   tokenizer, built-in languages, user language files
  egui-kit ─┼─ egui-kit-scheme   scheme format, built-in schemes
            └─ egui-kit-tr       translation hook
                 ▲          ▲
                mfm      FEditor
```

- Referenced by git tag; the version is in `Cargo.toml`.
- The translation table lives in mfm and is connected at startup with `egui_kit_tr::set_translator`.
- mfm chooses the language and scheme folders: its own first, then FEditor's.
- To change both repositories together, see the `egui-kit` README.

## Data flow

```
 UI drawing ──Action──▶ App ──▶ platform (background threads / OS)
    ▲                                  │
    └───── Event, channels ◀───────────┘
```

Nothing changes the layout or does slow work while drawing: interactions are collected as `Action`s and handled afterwards.

## Threads

| Work | Where | Why |
|---|---|---|
| Listing folders, querying drives and display names | Separate background threads | An unresponsive network drive must not freeze the UI |
| Context menu | Dedicated STA thread with a hidden window | The menu is a modal loop and shell extensions may hang |
| Copy, move, delete, rename | One thread each, running `IFileOperation` | System progress dialog, conflict handling, Recycle Bin |
| Dragging files out | Main thread's message loop | `SHDoDragDrop` needs the window thread and must not run inside an egui frame |
| Thumbnails | 3 workers, newest request first | Visible items appear first while scrolling |

## Windows notes

- **Context menu**: `IContextMenu2/3` messages are forwarded so submenus work; "rename" is intercepted and edited inline.
- **Clipboard**: `CF_HDROP` plus `Preferred DropEffect`, compatible with File Explorer.
- **Keyboard**: egui emits no event for `Ctrl+V` when the clipboard holds only files, so a window subclass catches it.
- **Drag and drop**: winit's handling is disabled in favor of our own `IDropTarget`. Each frame the UI publishes which areas stand for which folders.
- **Cloud files**: content is not read for files marked "recall on data access".

## Settings file

`%APPDATA%\mfm\config\layout.ron`, saved every 5 seconds and on exit (temporary file, then rename).

RON is used instead of JSON because the layout data contains infinite coordinates, which JSON cannot round-trip.

## Development

```powershell
cargo test
cargo clippy --all-targets
cargo run
```

Some tests call the real Windows shell (copying and moving files in a temporary folder, building menus and thumbnails).

## Syntax and scheme files

- Location: `%APPDATA%\mfm\config\syntax\` and `themes\`.
- Order: mfm's folders first, then FEditor's under `%APPDATA%\feditor\`.
