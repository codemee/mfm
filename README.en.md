# mfm: a multi-pane file manager

[繁體中文](README.md) ｜ [Technical notes](docs/architecture.en.md)

A desktop replacement for File Explorer, Finder and the Linux Files app: split panes any way you like, keep multiple tabs in each pane, rearrange them by dragging, and exchange files with the rest of the system.

![mfm main window](docs/images/main.en.png)

> Runs on **Windows**, **macOS** (Apple silicon) and **Linux** (Wayland and X11). Screenshots are from the Windows version unless marked as Linux.
>
> Where the text says `Ctrl`, press `⌘` on macOS; keys that differ are listed separately. Linux uses the same keys as Windows.

## Installation

### Download

Get the latest version from [Releases](https://github.com/codemee/mfm/releases):

| System | File |
|---|---|
| Windows (x64) | `mfm-VERSION-windows-x64.zip` |
| macOS (Apple silicon) | `mfm-VERSION-macos-arm64.zip` |
| Linux (x64) | `mfm-VERSION-linux-x64.tar.gz` |
| Linux (ARM64) | `mfm-VERSION-linux-arm64.tar.gz` |

The Windows and macOS binaries are **not** signed by a registered developer, so the system cannot confirm who published them and blocks the first launch. Make sure the file came from the page above, then allow it as follows.

**Windows**

1. Extract the zip and run `mfm.exe`.
2. When "Windows protected your PC" appears, click "More info", then "Run anyway".

"Run anyway" may be unavailable on Windows 11 with Smart App Control turned on, or on a computer managed by your organization. In that case, [build from source](#build-from-source).

**macOS**

1. Extract the zip and drag `mfm.app` to the Applications folder.
2. Open `mfm.app`. When macOS warns that Apple could not verify it, click "Done", not "Move to Trash".
3. Go to System Settings → Privacy & Security, scroll down, click "Open Anyway", then "Open".

You may have to repeat this after each update.

**Linux**

Requires Ubuntu 24.04, or another distribution with glibc 2.39 or later. Extract the archive and run `mfm` inside it:

```bash
tar -xzf mfm-VERSION-linux-arm64.tar.gz
./mfm-VERSION-linux-arm64/mfm
```

To show mfm with its icon in the application menu and the dock:

1. Put `mfm` in a permanent place, such as `~/.local/bin`.
2. Open mfm, click `⋯` at the top right and tick "Add to the application menu".
3. Reopen mfm; the dock now shows its icon.

![Add to the application menu](docs/images/app-menu.en.png)

- If you move `mfm` later, this is updated the next time it starts.
- Untick the option to remove it.

To check a download, compare the output of these commands with `SHA256SUMS.txt` on the same page:

```powershell
Get-FileHash .\mfm-VERSION-windows-x64.zip
```

```bash
shasum -a 256 mfm-VERSION-macos-arm64.zip    # macOS
sha256sum mfm-VERSION-linux-arm64.tar.gz       # Linux
```

### Build from source

#### Windows

1. Install Rust (latest stable) and the Visual Studio Build Tools (C++):
   ```powershell
   scoop install rustup
   ```
2. Clone and build:
   ```powershell
   git clone https://github.com/codemee/mfm.git
   cd mfm
   cargo build --release
   ```
3. Run `target\release\mfm.exe`. Pass a folder to open it in an extra tab:
   ```powershell
   .\target\release\mfm.exe D:\Photos
   ```

#### macOS

1. Install the Xcode command line tools and Rust:
   ```bash
   xcode-select --install
   brew install rust
   ```
2. Clone and build:
   ```bash
   git clone https://github.com/codemee/mfm.git
   cd mfm
   cargo build --release
   ```
3. Run it, optionally with a folder:
   ```bash
   ./target/release/mfm ~/Pictures
   ```

macOS asks for permission the first time you browse folders such as Desktop, Documents or Downloads.

#### Linux

1. Install Rust and a C toolchain (Ubuntu shown here):
   ```bash
   sudo apt install build-essential
   brew install rust
   ```
2. Clone and build:
   ```bash
   git clone https://github.com/codemee/mfm.git
   cd mfm
   cargo build --release
   ```
3. Run it, optionally with a folder:
   ```bash
   ./target/release/mfm ~/Pictures
   ```

A few features use other programs on the system. Without them, only that feature is missing:

| Program | Used for |
|---|---|
| LibreOffice | Previewing Word, Excel and PowerPoint documents |
| `zip` | "Compress" in the context menu |
| The system's thumbnailers (usually included with the desktop) | Thumbnails and previews of PDF files, videos and more |

## Opening folders with mfm by default

On Windows and Linux, mfm can take over opening folders: click `⋯` at the top right and tick "Open folders with mfm". Untick it to go back. No administrator rights are needed. On macOS, mfm can take over only "Show in Finder"; see [below](#show-in-finder-on-macos).

| System | Opens in mfm | Stays the same |
|---|---|---|
| Windows | Folders, drives and folder shortcuts double-clicked on the desktop or in File Explorer; folders opened by other programs; `Win+E` (see below) | The desktop and taskbar, including the File Explorer icon on it; items that are not real folders, such as This PC and the Recycle Bin; programs that run `explorer.exe` directly, and commands that select a file, such as "Show in File Explorer" |
| Linux | Folders opened by other programs | Files itself; commands that select a file, such as "Show in folder" |

- If an mfm window is open, the folder opens in a new tab of the window you used last. Otherwise a new window opens.
- `Win+E` brings mfm to the front. On newer versions of Windows 11 this works only while mfm is open: with no mfm window, or when pressed in a program running as administrator, File Explorer still opens.
- On Linux this also adds mfm to the application menu, which is how the system finds it.
- After moving mfm, run it once so that it can update its location.
- Untick the option before deleting mfm. If you already deleted it on Windows, download mfm again, run it and untick the option.
- If another file manager has already taken over on Windows, mfm does not overwrite its settings. Turn it off in that program first.

### "Show in Finder" on macOS

Click `⋯` at the top right and tick "Use mfm for "Show in Finder"". From then on, "Show in Finder" in other programs ("Reveal in Finder" in some) opens the file's folder in mfm and selects the file. Untick it to go back to the program used before.

- Programs that have already used the command need a restart before they switch to mfm. After you untick it, files stop showing in mfm at once, but a program you have not restarted still shows folders in mfm.
- macOS does not let another program take over opening folders, so folders double-clicked on the desktop or opened directly by other programs still use Finder.
- To open a folder in mfm, right-click it in Finder and choose Services → Open in mfm, or drag it onto mfm in the Dock. Neither needs the option.
- Move `mfm.app` to the Applications folder first. The option is not offered when you run the bare `mfm` executable.
- If you delete mfm, macOS goes back to Finder by itself.
- This feature has been tested only on macOS 26.

## Toolbar

The title bar doubles as the toolbar. Drag an empty spot to move the window; double-click to maximize or restore. macOS keeps its red, yellow and green buttons on the left, and double-clicking follows your choice in System Settings → Desktop & Dock.

On Linux the window matches other GNOME programs: rounded corners, a shadow and window buttons from the system theme, placed and ordered according to the GNOME setting.

![the window on Linux](docs/images/linux.en.png)

| Button | Does | Windows | macOS |
|:-:|---|---|---|
| ![folder tree](docs/images/icon-tree.png) | Show or hide the sidebar | `Ctrl+B` | `⌘B` |
| ![preview](docs/images/icon-preview.png) | Show or hide the preview pane | `Alt+P` | `⇧⌘P` |
| ![more](docs/images/icon-more.png) | Interface language, appearance and colors | | |

## Panes and tabs

| To | Do this |
|---|---|
| Open a tab | ![add](docs/images/icon-add.png) on the tab bar, or `Ctrl+T` |
| Close a tab | × on the tab, or `Ctrl+W` |
| Split a pane | Drag a tab to the top, bottom, left or right of a pane; the new area is highlighted before you release |
| Merge into another pane | Drag a tab to the other pane's tab bar or center |
| Resize panes | Drag the separator |
| Zoom a pane / restore | Double-click its tab |

- Right-click a tab to color it, add to favorites, duplicate, split right or down, zoom, or close.
- The active pane has an outline; keyboard shortcuts act on it.
- Layout, tabs and window size are saved and restored.

### Several windows

Run mfm again to open another window. On macOS, run `open -n -a mfm` in a terminal.

- Each window remembers its own tabs, panes, size, sidebar and preview pane.
- Favorites and the settings under `⋯` are shared: a change in one window shows up in the others right away.
- After you close every window, the ones you closed together come back together the next time you start mfm.
- If you close one window and keep others open for more than a minute, that window is not restored. Running mfm within that minute brings it back.

### Grouping tabs by color

Give tabs in different panes the same color, then show just that group.

| To | Do this |
|---|---|
| Color a tab | Right-click the tab and pick one of 7 colors |
| Remove the color | Right-click the tab and press × next to the colors |
| Show only one color | Click that color's dot on the toolbar, or use the tab's context menu |
| Show only uncolored tabs | Click the hollow dot on the toolbar |
| Show all tabs again | Click the dot again, or press × next to the dots |

- The dot before a tab's name is its color; the toolbar lists only the colors in use.
- While filtering, panes without a matching tab are tucked away; the layout comes back unchanged.
- Tabs opened while filtering get the same color. Tabs cannot be dragged while filtering.
- Colors are saved; mfm always starts with all tabs shown.

## Browsing

| Button | Does | Windows | macOS |
|:-:|---|---|---|
| ![back](docs/images/icon-back.png) | Back | `Alt+←`, `Backspace` | `⌘[` |
| ![forward](docs/images/icon-forward.png) | Forward | `Alt+→` | `⌘]` |
| ![up](docs/images/icon-up.png) | Up one level | `Alt+↑` | `⌘↑` |
| ![refresh](docs/images/icon-refresh.png) | Refresh | `F5` | `⌘R` |

- Click any part of the path to jump there; click the empty part (or press `Ctrl+L`) to type a path.
- Double-click to open; `Ctrl`+double-click or middle-click a folder to open it in a new tab.
- Folders update automatically when their contents change.

## Selecting

| To | Do this |
|---|---|
| Select several items with a box | Drag from an empty spot |
| Box-select and keep the current selection | Hold `Ctrl` or `Shift` while dragging |
| Select all / none | `Ctrl+A` / `Esc` |
| Jump to a file or folder | Type the start of its name |

When you type to jump to a file:

- Case is ignored, and letters typed in a row are matched together: `re` jumps to `Report.txt`. After a 1-second pause, typing starts over.
- Press the same letter repeatedly to cycle through the items that start with it.
- Input methods are off here, so only characters on the keyboard work. To find names in Chinese and similar scripts, use the [instant filter](#instant-filter).

## Views and sorting

Press ![view](docs/images/icon-view.png) to choose the view and sort order. In the details list you can also click a column header. Each tab remembers its own.

Drag the dividers in the details list to resize columns; double-click a divider to fit the column on its left to its contents.

| View | Windows | macOS |
|---|---|---|
| Details | `Ctrl+1` | `⌘1` |
| Medium icons | `Ctrl+2` | `⌘2` |
| Large icons | `Ctrl+3` | `⌘3` |

"All shortcuts" in the same menu lists every key.

## Instant filter

![instant filter](docs/images/filter.png)

- Press ![filter](docs/images/icon-search.png) or `Ctrl+F` and type to filter the current folder (to include subfolders, see [Searching subfolders](#searching-subfolders)).
- With several words separated by spaces, all must match; case is ignored.
- `Enter` selects the first match, `Esc` clears the filter.
- Items filtered out are deselected, so deleting never touches files you cannot see.

## Searching subfolders

![searching subfolders](docs/images/search.en.png)

Press `Ctrl+Shift+F` (`⇧⌘F` on macOS), or ![include subfolders](docs/images/icon-subfolders.png) next to the filter box, and type a name to search subfolders as well.

| To | Do this |
|---|---|
| Go to the folder a file is in | Click its Location, or select it and press `Ctrl+Enter` |
| Return to the results | Back |
| Filter only the current folder again | Press ![include subfolders](docs/images/icon-subfolders.png) again, or `Ctrl+F` |
| End the search | `Esc` |

- Only file and folder names are searched, not file contents. Multiple words and letter case work as in the instant filter.
- Results can be opened, previewed, renamed, copied, deleted or dragged elsewhere.
- Hidden items are left out unless you show them with `Ctrl+H`.
- At most 10,000 items are listed. The status bar says so when there are more; type more to narrow the search.
- Results do not update when other programs add or delete files. Press `F5` to search again.
- Folders behind shortcuts or symbolic links are not entered.

## Sidebar

| Section | Contents |
|---|---|
| Quick access | The folders in File Explorer's Quick access or Finder's sidebar; on Linux, the common user folders and the bookmarks in Files |
| Favorites | Folders you pick |
| This PC | Drives and the folder tree. Each drive shows its free and total space; the bar turns red when less than a tenth is left |

| To | Do this |
|---|---|
| Show a folder in the active pane | Click it |
| Open in a new tab | `Ctrl`+click, middle-click, or the context menu |
| Expand the folder tree | Click the arrow or double-click |
| Eject a USB drive | Click the eject button next to the drive, or use the context menu |
| Collapse or expand Quick access or Favorites | Click the section title |
| Add a favorite | Drag a folder onto Favorites, press `Ctrl+D`, or use the context menu |
| Reorder or remove favorites | Right-click the favorite |

When you eject a USB drive:

- It is safe to unplug once the drive disappears from the sidebar. Tabs showing the drive go to your home folder.
- All partitions on the same USB drive are ejected together.
- If a program is still using the drive, it is not ejected and a message is shown.
- Memory cards can be ejected too, and so can disk images (`.dmg`) on macOS. On Windows, empty card reader slots are not listed in the sidebar.
- Linux needs UDisks2, which most desktops include. Without it there is no eject button.

The status bar also shows the free space on the current folder's drive, on the right. Narrow panes leave it out.

## Preview pane

![Markdown preview](docs/images/preview.en.png)

| Selection | Shows | "Source" button |
|---|---|:-:|
| Markdown (`.md`, `.markdown`, `.mdown`, `.mkd`) | The formatted document: tables, highlighted code, images, math, Mermaid and DOT diagrams | Yes |
| SVG (`.svg`) | The drawing | Yes |
| `.tex` made of formulas only | Typeset formulas | Yes |
| Diagram files (`.mmd`, `.mermaid`, `.dot`, `.gv`) | The diagram | Yes |
| Image | Large view | |
| Other text files | The first 64 KB (UTF-8, UTF-16, Big5), with syntax highlighting for code, including CSS and JavaScript inside HTML | |
| Video, PDF, Office documents, etc. | System thumbnail; on Linux, LibreOffice renders the first page of Office documents | |
| Folder or several items | File count and total size, including subfolders | |

- "Source" at the top right switches between the formatted view and the file's text.
- Full LaTeX documents are not typeset; a message says so and the source is shown.
- Markdown over 2 MB and SVG over 5 MB are not formatted.

### Copying and saving diagrams and formulas

Point at a diagram, formula or SVG and two buttons appear at its top right (right-click opens the same menu):

| Button | Offers |
|:-:|---|
| ![copy](docs/images/icon-copy.png) | Copy the source, picture or SVG (diagrams also offer the text inside them) |
| ![save](docs/images/icon-save.png) | Save as an SVG or PNG file |

### Links in a preview

| Link | Clicking it |
|---|---|
| Web page, e-mail | Opens the system browser or mail program |
| Local folder | The current pane goes to that folder |
| Local file | The current pane goes to its folder and selects it; **it is not run** |
| Heading in the document | Scrolls there |

### Background

The small swatch at the top right picks the background, handy for transparent images: From color scheme, 16 colors, or checkerboard. Dark backgrounds switch to light text.

![background swatches](docs/images/preview-colors.en.png)

### When only an icon can be shown

A line below it says why:

| Message | When |
|---|---|
| The file is empty | The file size is 0 |
| Not downloaded | The file is still in cloud storage; selecting it does not download it |
| Cannot create a preview | An image, PDF or video (MP4, M4V, MOV) is damaged or not supported by the system |

Items that normally have only an icon, such as folders, archives and programs, show no message.

## Language, appearance and colors

![settings panel](docs/images/settings.en.png)

| Setting | Options |
|---|---|
| Language | Follow system, 中文, English |
| Appearance | Follow system, light, dark. With Follow system, mfm changes as soon as the system switches between light and dark |
| Desktop | [Open folders with mfm](#opening-folders-with-mfm-by-default), or on macOS use mfm for "Show in Finder"; on Linux also add mfm and its icon to the application menu |
| Light / dark scheme | Built-in and custom schemes (dark defaults to EVA) |
| Use FEditor's schemes | With [FEditor](https://github.com/codemee/feditor) installed, use the schemes chosen there |

The bottom of the panel shows the current mfm version.

### Custom syntax and color schemes

FEditor is not required. The file formats are the same as FEditor's; "Syntax folder" and "Themes folder" in the panel open the locations.

Both live in mfm's settings folder:

| System | Settings folder |
|---|---|
| Windows | `%APPDATA%\mfm\config` |
| macOS | `~/Library/Application Support/mfm` |
| Linux | `~/.config/mfm` |

| Kind | Location |
|---|---|
| Syntax | `syntax/*.conf` |
| Schemes | `themes/*.conf` |

Syntax file example:

```ini
name = Test
extensions = mfmtest
keywords = hello world
```

Scheme file example (colors you leave out keep their defaults):

```ini
name = My dark
mode = dark
editor_bg = #10243a
text = #e8f0ff
syn_keyword = #ffb454
```

- With FEditor installed, its custom language files are loaded too; for the same extension mfm's file wins.
- A file with a format error is skipped entirely; the other files still load. The `⋯` button gets a small dot, and the bottom of the settings panel lists each file name with the reason (such as which line is wrong). Reopen the panel after fixing a file to refresh the list.
- Restart mfm to apply changes.

## File operations

### Context menu on Windows

Right-clicking a file opens **the system's own context menu**, including "Send to", "Open with" and third-party entries such as archivers. Right-clicking empty space gives the folder menu (including "New"). `Shift`+right-click shows more entries.

### Context menu on macOS

Finder's menu cannot be embedded in other programs, so mfm provides similar entries. `Control`-click works as a right-click.

| Where | Entries |
|---|---|
| Files, folders | Open, Open with, Show in Finder, Quick Look, Get Info, Rename, Copy, Cut, Copy path, Compress, Share, Services, Move to Trash |
| Empty space | New folder, Paste, Get Info, Copy path, Open in Finder or Terminal, Services |

- Hold `Shift` while opening the menu to add "Delete permanently".
- Copying or moving onto an existing name always asks first and never overwrites silently. Longer operations show progress and can be cancelled.

### Context menu on Linux

| Where | Entries |
|---|---|
| Files, folders | Open, Open with, Show in the system file manager, Properties, Rename, Copy, Cut, Copy path, Compress, Move to Trash |
| Empty space | New folder, Paste, Properties, Copy path, Open in the system file manager or a terminal |

- Hold `Shift` while opening the menu to add "Delete permanently".
- Copying or moving onto an existing name always asks first and never overwrites silently. Longer operations show progress and can be cancelled.

### Keys

| Action | Windows | macOS |
|---|---|---|
| Copy / cut / paste (works with File Explorer, Finder and Linux Files) | `Ctrl+C` / `Ctrl+X` / `Ctrl+V` | `⌘C` / `⌘X` / `⌘V` |
| Move to Recycle Bin / Trash | `Delete` | `⌘⌫` |
| Delete permanently | `Shift+Delete` | `⌥⌘⌫` |
| Rename | `F2` | `F2` |
| Undo a file operation | `Ctrl+Z` | `⌘Z` |
| New folder | `Ctrl+Shift+N` | `⇧⌘N` |
| Show hidden items | `Ctrl+H` | `⇧⌘.` |

### Undo

`Ctrl+Z` undoes moving, copying, renaming, deleting and creating folders. Press it again to go further back, up to 100 operations.

- Undoing a copy or a new folder moves the extra items to the Recycle Bin (Trash); nothing is deleted permanently.
- If something else now has the original name, it is never overwritten silently.
- Permanent deletion cannot be undone. On Windows, a file you chose to replace cannot be brought back either.
- Only operations done in mfm can be undone, and only until mfm is closed. Commands that other programs add to the context menu are not included.

### Recycle Bin

"Recycle Bin" at the bottom of the sidebar ("Trash" on macOS and Linux) lists deleted items from all disks, with their original location and the date they were deleted.

| To | Do this |
|---|---|
| Restore | Select items and click "Restore" above the list, or use the context menu |
| Delete permanently | Select items and click "Delete permanently…" or press `Delete` (`⌘⌫` on macOS) |
| Empty | Click "Empty", or right-click the Recycle Bin in the sidebar |
| Delete files | Drag them onto the Recycle Bin in the sidebar |

- mfm asks before deleting permanently and before emptying.
- After restoring, `Ctrl+Z` puts the items back in the Recycle Bin.
- An item with the same name at the original location is never overwritten silently: Windows lists the items that could not be restored; macOS and Linux ask.
- Files can be previewed, but must be restored before you can open them.
- **Windows**: changes in the Recycle Bin of an external drive do not show up by themselves. Press `F5`.
- **macOS**: programs cannot read the Trash by default. Before first use, add mfm in System Settings → Privacy & Security → Full Disk Access, then open mfm again.
- **macOS**: items whose original location was not recorded are shown as "Unknown" and are restored to the desktop.

### Drag and drop

Drop onto another pane, a folder, a tab, the path bar or the sidebar, or drag to and from File Explorer, Finder, Linux Files and other programs. Pause over a tab while dragging to switch to it, then drop into a folder inside.

| Situation | Result |
|---|---|
| Same drive | Move |
| Different drive | Copy |
| Holding `Ctrl` (`Option` on macOS) | Copy |
| Holding `Shift` (`⌘` on macOS) | Move |

## Known limitations

- Windows: the context menu is the classic one (Windows 11's "Show more options"); the system offers no way to embed the compact menu.
- Only left-button dragging is supported.
- macOS: cutting in mfm and pasting in Finder copies the files and leaves the originals; pasting in mfm moves them.
- macOS: the context menu has no Finder tags or third-party Finder extensions.
- Linux: when you drag from mfm to Files, Files decides what happens, usually a copy; dragging into mfm follows the table above.
- Linux: middle-click does not paste text.
- Linux: corners stay rounded when the window is tiled to half the screen, and there is no window shadow on X11.
- Linux: the sidebar lists mounted drives only, and a new system icon theme shows up after restarting mfm.
- Only names can be searched, not file contents.
- No browsing of FTP or archive contents.

## License

[GPL-3.0-or-later](LICENSE)
