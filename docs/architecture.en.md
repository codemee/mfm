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
| macOS integration | the `objc2` crates (AppKit, Foundation, Quick Look) |
| Linux integration | `wayland-client`, `x11rb`, `zbus` |

## Modules

```
src/
├─ main.rs          startup
├─ launch.rs        command line arguments
├─ app.rs           layout, shortcuts, actions, background events
├─ chrome.rs        main toolbar that doubles as the title bar
├─ settings.rs      the "⋯" panel: language, appearance, desktop entry, colors, version
├─ i18n.rs          interface language and English table
├─ feditor/         FEditor-related parts: reading its settings, folder precedence
├─ tab.rs           one tab: path, history, sorting, filter, selection
├─ layout.rs        pane zoom and restore, filtering tabs by color
├─ fs.rs            background listing, watching, natural sort
├─ search.rs        background search of subfolders
├─ sidebar.rs       Quick access, favorites and folder tree
├─ preview.rs       preview pane
├─ thumbs.rs        thumbnail workers and cache
├─ dnd.rs           drag-and-drop rules and drop zones (portable)
├─ config.rs        settings, and keeping shared settings in sync between windows
├─ session.rs       one layout file per window, and which windows to restore
├─ theme.rs         applies color schemes, toolbar icons
├─ views/           details list, icon view, path bar, box selection
└─ platform/
   ├─ windows/      context menu, file operations, clipboard, drag and drop, icons,
   │                Quick access, window behavior for the custom title bar
   ├─ macos/        the same interface implemented for macOS (see below)
   ├─ linux/        Linux implementation (see below)
   ├─ transfer.rs, fileops.rs, compress.rs
   │                copy, move, delete, rename and compress shared by macOS and Linux
   ├─ undo.rs       undo history, shared by all platforms
   ├─ trash.rs      the Recycle Bin as a location in the interface, and its items
   ├─ ds_store.rs   original locations recorded by the macOS Trash
   └─ keys.rs       shortcuts and their labels on each platform
assets/             application icon and its generator (`uv run assets/make_icon.py`;
                    `uv run assets/make_macos_icon.py` for the macOS one),
                    macOS bundling script, Linux menu entry
build.rs            embeds the icon on Windows and Info.plist on macOS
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

## Markdown and diagram preview

- Parsing runs on a background thread and drawing uses `egui_kit_markdown::show`; `.mmd`, `.dot` and `.tex` become blocks that take the same path.
- At startup `egui_kit_markdown::set_host` supplies colors, button icons, fonts and a "may this file be read" rule (images not yet downloaded from cloud storage are skipped).
- Only `http`, `https` and `mailto` links are handed to the system; other protocols could launch arbitrary programs.
- SVG is drawn into a texture with `resvg`.
- `tex.rs` splits a formula-only `.tex` file into formulas.

## Data flow

```
 UI drawing ──Action──▶ App ──▶ platform (background threads / OS)
    ▲                                  │
    └───── Event, channels ◀───────────┘
```

Nothing changes the layout or does slow work while drawing: interactions are collected as `Action`s and handled afterwards.

## Filtering tabs by color

```
 full layout ──filtered──▶ layout of tab ids ──draw──▶ write_back ──▶ full layout
```

- The full layout stays the only source of truth: saving, shortcuts, and opening or closing tabs all act on it directly.
- The filtered layout is rebuilt every frame; afterwards only the active tab, focus, tab bar scroll and separator positions are written back.
- `egui_dock`'s `filter_map_tabs` is not used: when it removes a pane next to a nested split, it does not move the child nodes along.

## Searching subfolders

- During a search `Tab::entries` holds the results, so selection, views and file operations need no special handling. The folder's own contents wait in `Search::listing` and are put back afterwards.
- Folders are visited level by level. Symbolic links and junctions are not entered, which avoids loops.
- A search starts 0.25 s after typing stops. Size and date are read only for items whose names match.
- After a file operation in mfm the same search runs again: items that no longer exist go first, and the rest is replaced only when the search has finished, so the scroll position stays put.
- Results can come from different folders. When a folder and items inside it are both selected, only the outer folder is processed. On Windows the menu then comes from the desktop folder, given absolute PIDLs, because an ordinary folder's `IShellFolder::GetUIObjectOf` only accepts its own items.

## Recycle Bin

- It is represented by a path that does not exist (`platform::trash_path`), written the way the system writes it, so tab history, saving and restoring need no special handling.
- `Entry::path` is where the item really is inside the bin, so previews and thumbnails work as usual. `Entry::trashed` holds the original location, and `modified` holds the deletion time.
- A restore is recorded as newly created items, so undoing it puts them back in the bin. After restoring, deleting permanently or emptying, items no longer in the bin are dropped from the undo history.

| System | Listing | Original location |
|---|---|---|
| Windows | The Shell's Recycle Bin folder | The matching `$I…` file |
| macOS | `~/.Trash` and `.Trashes/<user id>` on each disk; needs Full Disk Access | The Trash's `.DS_Store` (`platform/ds_store.rs`), or the undo history until Finder writes it |
| Linux | The Trash in the home folder and on each mount point | `.trashinfo`; records on other disks cannot point outside that disk |

## Threads

| Work | Where | Why |
|---|---|---|
| Listing folders, querying drives and display names | Separate background threads | An unresponsive network drive must not freeze the UI |
| Free space, ejecting | Separate background threads; the sidebar leaves the drive alone while it is being ejected | Ejecting waits until all data is written, which can take long |
| Searching subfolders | Background thread that delivers matches every 0.15 s; changing the query cancels the old one | Early matches show at once and large folders do not freeze the UI |
| Context menu | Dedicated STA thread with a hidden window | The menu is a modal loop and shell extensions may hang |
| Copy, move, delete, rename | One thread each, running `IFileOperation` | System progress dialog, conflict handling, Recycle Bin |
| Dragging files out | Main thread's message loop | `SHDoDragDrop` needs the window thread and must not run inside an egui frame |
| Thumbnails | 3 workers, newest request first | Visible items appear first while scrolling |

The rows for the menu, file operations and dragging describe Windows. On macOS:

| Work | Where | Why |
|---|---|---|
| Menus, dialogs, starting a drag | Main thread, queued outside event handling with `main_loop::on_main` | AppKit is main-thread only and winit's event handler cannot be re-entered |
| Copy, move, delete, compress | One thread each; questions wait for the main thread through `ask_main` | Many files must not freeze the UI |

## Windows notes

- **Context menu**: `IContextMenu2/3` messages are forwarded so submenus work; "rename" is intercepted and edited inline. Delete, Paste and New folder are also intercepted and run by mfm so that they can be undone.
- **Undo**: the system does not expose File Explorer's undo, so an `IFileOperationProgressSink` records where each item ended up and mfm moves them back in reverse. Items in the Recycle Bin are renamed back into place with `MoveFileExW`.
- **Clipboard**: `CF_HDROP` plus `Preferred DropEffect`, compatible with File Explorer.
- **Keyboard**: egui emits no event for `Ctrl+V` when the clipboard holds only files, so a window subclass catches it.
- **Drag and drop**: winit's handling is disabled in favor of our own `IDropTarget`. Each frame the UI publishes which areas stand for which folders.
- **Cloud files**: content is not read for files marked "recall on data access".
- **Thumbnails**: by default the shell silently returns an icon when there is no thumbnail. The preview pane has to say why, so it asks with `SIIGBF_THUMBNAILONLY` first and fetches the icon only if that fails.
- **Default folder program** (`folder_handler.rs`): writes only to `HKEY_CURRENT_USER\Software\Classes`; deleting the keys brings File Explorer back.

  | Key | Purpose |
  |---|---|
  | `Directory\shell\open`, `Drive\shell\open` | Folders and drives. Also set as the default verb, so they apply whether or not a program asks for `open` by name |
  | `CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow` | `Win+E`; starts mfm with `--show`. The File Explorer icon on the taskbar is not affected |

  - The `MfmManaged` marker in the key tells whether the option is on. A key without it belongs to another program and is left alone.
  - The previous default verb is kept in `MfmPrevious` and put back when the option is turned off.
  - At startup the location is updated only if the registered program no longer exists, so running another copy of mfm does not change the setting.
- **`Win+E`** (`win_e.rs`): newer versions of Windows 11 (confirmed on build 26300) open File Explorer directly and ignore the key above. While mfm is open and the option is on, a low-level keyboard hook intercepts the shortcut. The hook has its own thread so that a busy interface does not slow down the keyboard system-wide. mfm then sends an unassigned key registered as a hotkey: only a program that receives a hotkey may bring a window to the front, and releasing Win does not open the Start menu. The raw keyboard input registered by winit would disable the hook while mfm is in front, so mfm removes that registration.
- **Ejecting USB drives** (`eject.rs`): finds the physical disk behind the drive letter and calls `CM_Request_Device_EjectW` on its USB device, the same as "Safely Remove Hardware" on the taskbar. For memory cards in built-in slots or multi-slot readers only the media is ejected, so the reader stays: lock, dismount, then `IOCTL_STORAGE_EJECT_MEDIA`.
- **Letting go of a drive being removed** (`removal.rs`): watching a folder keeps it open, which stops the drive from being ejected. Watched USB drives are registered with `RegisterDeviceNotification`, and watching stops when the system asks whether the drive can go. This also works when it is ejected from another window, File Explorer or the taskbar. If the drive stays, watching resumes once there has been no new attempt for 2 seconds.
- **Handing over to an open window** (`handoff.rs`): when started with a folder or `--show`, mfm looks for its main windows from top to bottom by a window property, sends the path with `WM_COPYDATA` and exits. A mutex is held during startup so that opening several folders at once does not open several windows. `--window`, used to restore windows, is never handed over.

## macOS notes

| File (`platform/macos/`) | Contents |
|---|---|
| `main_loop.rs` | Queues work on the main thread |
| `copy.rs`, `fileops.rs` | Copying a single file, plus the Trash and new folders; the core is in `platform/transfer.rs` and `platform/fileops.rs`, shared with Linux |
| `archive.rs` | The `ditto` and `tar` commands for compressing; the flow is in `platform/compress.rs`, shared with Linux |
| `dialogs.rs` | Questions, errors and the progress window |
| `clipboard.rs`, `dragdrop.rs` | Clipboard, drag and drop |
| `context_menu.rs`, `responder.rs` | Context menu, and the responder-chain object that Services and Quick Look need |
| `hook.rs` | Event hook for the main window |
| `folder_handler.rs`, `open_event.rs` | Using mfm for "Show in Finder", and receiving folders and files from the system |
| `title_bar.rs` | Toolbar that doubles as the title bar |
| `eject.rs` | Free space and ejecting disks |
| `icons.rs`, `thumbnail.rs`, `places.rs`, `text.rs` | Icons, thumbnails, drives and sidebar, legacy text encodings |

- **File operations**: files are copied with `copyfile` (a clone on APFS) to a temporary `.mfm-*.partial` file, then renamed with `renamex_np` and `RENAME_EXCL`, which fails instead of overwriting an existing file.
- **Clipboard**: file URLs, compatible with Finder. "Cut" is mfm's own marker; other programs do not see it and paste a copy.
- **Keyboard**: egui may emit no event for `⌘V` when the clipboard holds only files, so an `NSEvent` local monitor catches it. It also turns `Control`-click into a right-click.
- **Services**: `NSWindow` does not pass service queries on to its next responder, so `Responder` sits between winit's view and the window.
- **Get Info**: calls Finder's own `Finder/Show Info` service, which needs no automation permission.
- **"Show in Finder"** (`folder_handler.rs`): sets `NSFileViewer` in the global preferences to mfm's identifier. The previous value is kept in mfm's own preferences and restored when the option is turned off. A running program keeps using whichever app it had the first time it showed a file, so mfm still receives files after the option is turned off and passes them on to Finder. If mfm was started only for that, it exits without opening a window. The system refuses to change the default program for `public.folder` (`LSSetDefaultRoleHandlerForContentType` returns -50). mfm's own "Show in Finder" uses the `Finder/Reveal` service, or it would come back to mfm.
- **Receiving folders and files** (`open_event.rs`): they arrive as an "open documents" Apple event, which winit does not handle, so mfm installs its own handler on `NSApplicationWillFinishLaunchingNotification`. `CFBundleDocumentTypes` in `Info.plist` lets folders be dragged onto mfm in the Dock. Finder has no Open With in the context menu of folders, so `NSServices` adds "Open in mfm" under Services. With several mfm windows open, the system decides which one receives the event.
- **Drag and drop**: a transparent view on top receives drops; its `hitTest:` returns nil so mouse events pass through. A drag swallows the mouse-up event, so one is sent to egui afterwards. As a source mfm never deletes files; the receiver performs the move.
- **Title bar**: the same approach as [FEditor](https://github.com/codemee/feditor/blob/main/docs/macos-titlebar.en.md). The system title bar is transparent and carries an empty `NSToolbar` (`unifiedCompact`), so the system centers the red, yellow and green buttons 20 points below the top edge; the toolbar's vertical margins are derived from that, with 78 points left free. In full screen the gap closes and the `NSToolbar` is removed, or it would slide out over our toolbar. Double-clicking reads `AppleActionOnDoubleClick`; "Fill" has no public API and is treated as zoom.
- **Thumbnails**: `QLThumbnailGenerator` is asked for content thumbnails only; on failure the file icon is used and the error code goes to stderr.
- **Free space and ejecting**: free space matches Finder and includes what the system can purge by itself. Ejecting uses `unmountVolumeAtURL` of `NSFileManager` and covers the other partitions too.
- **Same drive**: compares device numbers. If they cannot be read, the drives count as different, which means copy.
- **System folder names**: the embedded `Info.plist` sets `CFBundleAllowMixedLocalizations`, so names such as Downloads follow the system language.

## Linux notes

Some features rely on external programs; if one is not installed, only that feature is lost.

| File (`platform/linux/`) | Contents |
|---|---|
| `copy.rs` | Copying a single file, and renaming without overwriting |
| `trash.rs` | Moving to the Trash and listing it |
| `thumbnail.rs` | Thumbnails and preview images |
| `dialogs.rs` | Questions, errors and progress, drawn inside mfm |
| `clipboard.rs` | Clipboard formats and current contents |
| `dragdrop.rs` | Drag and drop shared by both window systems |
| `wayland.rs` | Clipboard and drag and drop on Wayland |
| `x11.rs`, `xdnd.rs` | Clipboard, and drag and drop, on X11 |
| `plugin.rs` | egui plugin: copying and pasting text, and the input fixes drag and drop needs |
| `text.rs` | Text files in Big5 and other legacy encodings |
| `context_menu.rs` | Context menu, drawn inside mfm |
| `launch.rs` | Opening files, finding suitable applications, calling the system file manager and terminal |
| `archive.rs` | The `zip` command for compressing; the flow is in `platform/compress.rs`, shared with macOS |
| `icons.rs` | Desktop icon theme, and the icons and placement of the window buttons |
| `shadow.rs` | Window shadow |
| `appearance.rs` | Whether the system is light or dark |
| `desktop_entry.rs` | Application menu entry and icon, default folder program |
| `handoff.rs` | Handing folders to an open window |
| `places.rs` | Disks and common folders |
| `eject.rs` | Ejecting USB drives |
| `xdg.rs` | freedesktop.org file types, folder locations and URI encoding |

- **File operations**: same flow as macOS, with `renameat2` and `RENAME_NOREPLACE` for renaming. Blocks are shared on btrfs and XFS, and sparse files stay sparse. Permissions, times and extended attributes are kept where the target disk can store them.
- **Trash**: follows the freedesktop.org Trash specification, shared with the GNOME and KDE file managers. Contents never move across disks; where a disk cannot have a Trash, items are deleted permanently only after confirmation.
- **Clipboard**: shared with GNOME Files and Dolphin, keeping copy and cut apart.

  | Format | Purpose |
  |---|---|
  | `x-special/gnome-copied-files` | GNOME family, includes copy or cut |
  | `text/uri-list` | File list understood by most programs |
  | `application/x-kde-cutselection` | How KDE marks a cut |
  | `text/plain` and others | Paths, when pasted into a text editor |

  - Wayland only lets the focused connection use the clipboard, so mfm shares winit's connection and queues events separately. `platform::shutdown` must stop the background thread before the connection closes.
  - On X11 mfm opens its own connection and learns about changes through XFixes.
  - Contents are read in the background as soon as they change; pasting waits at most 2 seconds.
- **Text clipboard**: eframe's `clipboard` feature is off and `plugin.rs` takes over. That feature creates a second Wayland data device, and GNOME sends drag events to only one device per connection, so drags would work only some of the time. As a result there is no middle-click paste.
- **Drag and drop**: as a source mfm never deletes files; whoever receives the drop does the moving.

  | | Wayland | X11 |
  |---|---|---|
  | Dragging out | `wl_data_device.start_drag`; the system takes over the pointer, so a button release is sent to egui afterwards | winit holds the pointer, so mfm polls its position and notifies the window below it through XDND |
  | Dragging in | Received directly; the file list is read in the background and the drag is accepted until it arrives | winit receives the files, mfm looks up the pointer position and handles them |
  | Move or copy | Chosen by the system from the keys held; mfm supplies the default | Chosen by mfm from the keys held |

  On X11, `XdndProxy` cannot redirect the messages to a window of mfm's own: GTK 4 ignores it from the second message on.
- **Legacy encodings**: Linux has no system code page, so the interface language decides. Traditional Chinese tries Big5, then GB18030; the rules are the same as on macOS.
- **Context menu**: Linux has no file menu common to all desktops, so it is drawn with egui.

  | Item | How |
  |---|---|
  | Open with | Reads `mimeapps.list`, `mimeinfo.cache` and `.desktop` files; terminal programs are not listed |
  | Other… | `org.freedesktop.portal.OpenURI` |
  | Open / show in the system file manager, Properties | `org.freedesktop.FileManager1` |
  | Open in Terminal | Tries `xdg-terminal-exec`, Ptyxis, GNOME Terminal, Konsole and others in order |
  | Compress | The `zip` program |

- **Icons**: found through the icon theme specification, in the current theme first and then in the themes it inherits. The theme name comes from `gsettings`; restart mfm after changing it.
- **System appearance** (`appearance.rs`): winit cannot tell light from dark on Linux, so mfm asks the XDG Desktop Portal and subscribes to changes, falling back to `gsettings` when there is no answer.
- **Ejecting USB drives**: through the D-Bus interface of UDisks2: unmount every partition, lock encrypted ones, then power the drive off. Multi-slot card readers only eject the media. Disks that UDisks2 marks as system disks cannot be ejected.
- **Sidebar**: disks come from `/proc/self/mounts`. Only the root, `/media`, `/mnt` and other user disks are listed, plus network disks connected in GNOME Files (`$XDG_RUNTIME_DIR/gvfs`); disks that are not mounted are left out. Quick access is the home folder, the XDG user folders and the GNOME Files bookmarks.
- **Diagram fonts**: DejaVu Sans Mono and Noto Sans CJK first, otherwise `fc-match` is asked.
- **Title bar**: on Wayland, GNOME does not draw window frames for programs; the buttons, rounded corners and shadows of GTK programs are drawn by GTK itself. mfm draws the same look:

  | Part | How |
  |---|---|
  | Rounded corners | The window is transparent and its background is a rounded rectangle with a 12-point radius (`chrome::window_background`); corners are square when maximized or full screen |
  | Shadow | On Wayland, a subsurface below the main window (`shadow.rs`); none on X11 |
  | Button icons | `window-*-symbolic` from the icon theme, otherwise drawn by mfm |
  | Button placement | GNOME's `button-layout` setting, read at startup; always on the right on other desktops |
  | Resizing | A 5-point zone around the window hands over to the window manager (`chrome::resize_edges`) |

  - No area may paint its own full background, or it would cover the rounded corners. The dialog backdrop is drawn by mfm for the same reason.
  - winit does not report when a window is tiled to half the screen, so its corners stay rounded.
- **Application menu** (`desktop_entry.rs`): a Linux program cannot contain its own icon, so the menu and dock icons come from these files, as in FEditor.

  | Location (under `~/.local/share`) | Contents |
  |---|---|
  | `applications/mfm.desktop` | Based on `assets/mfm.desktop`, with `Exec` set to the program's location and an `X-Mfm-Managed=true` marker |
  | `icons/hicolor/256x256/apps/mfm.png` | `assets/icon.png` |

  - The files themselves tell whether mfm is in the menu; nothing is stored in the settings. Each start updates them to the program's current location.
  - Only marked files, and files installed by hand following the instructions for 0.2.1 and earlier, are updated or removed. A file of the same name written by the user is left alone.
  - `gio` also sets the program's icon in the file manager.
- **Default folder program**: puts `mfm.desktop` first for `inode/directory` in `~/.config/mimeapps.list`. The previous programs stay behind it, so removing mfm restores them.
- **Handing over to an open window** (`handoff.rs`): each mfm has a socket in `$XDG_RUNTIME_DIR/mfm` and updates its time on focus; a new mfm tries them from newest to oldest. `startup.lock` is held during startup, like the mutex on Windows.
  - On Wayland a window can come to the front only with the token given by the launching program (`XDG_ACTIVATION_TOKEN`), which is sent along with the path; `StartupNotify=true` in the menu entry makes the desktop provide it. winit cannot take focus on Wayland, so mfm calls `xdg_activation_v1` itself.
- **Thumbnails and previews**:

  | Type | Produced by |
  |---|---|
  | PNG, JPEG, GIF, WebP, BMP, TIFF, ICO | Decoded with `image`, rotated to the camera orientation |
  | PDF, video, HEIC, SVG and others | Thumbnailers installed on the system (`/usr/share/thumbnailers`) |
  | Word, Excel, PowerPoint, OpenDocument | First page converted by LibreOffice |

  LibreOffice runs with mfm's own profile, so open windows are not affected. It converts one document at a time and results are kept in `~/.cache/mfm/documents` (at most 200). Without LibreOffice there is no preview image. External programs are stopped after 20 seconds.

## Settings file

Location: `%APPDATA%\mfm\config` on Windows, `~/Library/Application Support/mfm` on macOS, `~/.config/mfm` on Linux. Files are written to a temporary file, then renamed.

Each window is a separate process, and windows communicate only through this folder:

| File | Contents | Written |
|---|---|---|
| `settings.ron` | Shared by all windows: favorites and the `⋯` settings | As soon as something changes |
| `windows/N.ron` | An open window: layout, size, sidebar and preview pane | Every 5 seconds if changed |
| `windows/N.closed.ron` | A closed window; its modification time is when it was closed | Renamed from the file above on closing |
| `windows/N.lock` | Locked by the window's process while it is open | |
| `lock` | Lock taken while changing the files above | |
| `layout.ron` | Settings from 0.2.3 and earlier; read only, used until the files above exist | |

- **Sync**: every window watches `settings.ron` and also reads it every 5 seconds, which covers network drives without notifications. Before writing, a window reads the file and applies only what it changed, so simultaneous changes in two windows are both kept.
- **Restore**: when mfm starts and no other window is open, it restores every window in `windows`: the latest one itself, and the others by starting `mfm --window N` for each. Windows that did not close normally (crash, shutdown) are included.
- **What is not restored**: windows can only be closed one at a time, so time tells closing one window from closing them all. When a window has been closed for more than a minute while others are open, those windows delete its file.
- **Starting mfm while windows are open**: it reopens a window that was just closed, or else copies the layout of the window that changed last.

RON is used instead of JSON because the layout data contains infinite coordinates, which JSON cannot round-trip.

## Development

```powershell
cargo test
cargo clippy --all-targets
cargo run
```

Some tests call the real system (copying and moving files in a temporary folder, making thumbnails, and on Windows building menus).

The Windows code can be checked from macOS:

```bash
rustup target add x86_64-pc-windows-msvc
cargo clippy --all-targets --target x86_64-pc-windows-msvc
```

## Releasing

`.github/workflows/release.yml` builds the Windows (x64), macOS (Apple silicon) and Linux (x64, ARM64) binaries:

- Pushing a version tag builds them and publishes a GitHub release. The tag must be `v` plus the version in `Cargo.toml`, or the run stops.
- Pull requests (when they touch build-related files) and manual runs only build; the files are in that run's artifacts.

```bash
# First update the version in Cargo.toml and Cargo.lock and merge to main
git tag v0.1.0
git push origin v0.1.0
```

`assets/bundle_macos.sh` packs the macOS build into `mfm.app` with an ad-hoc signature only and no notarization; the Windows build is unsigned. The Linux builds are made on Ubuntu 24.04 and therefore need glibc 2.39 or later.

## Syntax and scheme files

- Location: `syntax` and `themes` in mfm's settings folder.
- Order: mfm's folders first, then FEditor's (`%APPDATA%\feditor\` on Windows, `~/Library/Application Support/feditor/` on macOS, `~/.config/feditor/` on Linux).
