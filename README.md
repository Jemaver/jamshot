# JamShot

A fast, Lightshot-style screenshot tool for the [COSMIC](https://system76.com/cosmic) desktop.
Press a shortcut, the screen freezes, drag a region, draw on it right where it is, and copy.

![JamShot overlay with a selection, annotations, toolbar and color picker](assets/screenshot.jpg)

JamShot talks to the compositor directly over Wayland and renders everything on the CPU, so there is no
GUI toolkit to load. The overlay is on screen about 0.1 s after you press the key, and only the parts of the
screen that changed are redrawn, so drawing stays smooth on 4K monitors too.

## Features

- Frozen, dimmed screen with a resizable selection: drag the corners or edges, and move the whole frame
- Annotations drawn in place: pen, line, arrow, rectangle, highlighter, text and pixelate
- 8 colors and 3 stroke sizes; scroll the mouse wheel to change the size
- Unlimited undo and redo
- Copy to the clipboard as PNG, or save to the `Screenshots` folder in your pictures folder, with a
  desktop notification
- Follows your COSMIC accent color and light/dark theme
- Multi-monitor: every screen freezes and you select on whichever one you like, with mixed scales and rotation
- Shortcuts work on any keyboard layout: QWERTY, QWERTZ, AZERTY, Cyrillic and others
- English and Ukrainian interface

## Keys

| Key | Action |
| --- | --- |
| Drag | Select a region |
| `V` | Move or resize the selection |
| `P` / `L` / `A` / `R` | Pen / line / arrow / rectangle |
| `M` / `T` / `B` | Highlighter / text / pixelate |
| `C` or mouse wheel | Color and size |
| `Shift` while drawing | Snap lines to 45°, keep rectangles square |
| `Ctrl+Z` | Undo |
| `Ctrl+Shift+Z` or `Ctrl+Y` | Redo |
| `Enter` or `Ctrl+C` | Copy to clipboard and close |
| `Ctrl+S` | Save to `Pictures/Screenshots` and close |
| `Esc` or right click | Close without saving |

While typing text, `Enter` finishes the label and `Shift+Enter` starts a new line.
`Enter` with nothing selected copies the whole screen under the cursor.

## Install

### Pop!_OS, Ubuntu, Debian

Download the `.deb` from [Releases](https://github.com/Jemaver/jamshot/releases) and install it:

```bash
sudo apt install ./jamshot_*_amd64.deb
```

### CachyOS, Arch Linux

```bash
git clone https://github.com/Jemaver/jamshot
cd jamshot/packaging/arch
makepkg -si
```

### Other distributions

Install `wl-clipboard` (copying), `fontconfig` (finding a font) and `libnotify` (notifications), then take the
`.tar.gz` from [Releases](https://github.com/Jemaver/jamshot/releases) and put `jamshot` in `~/.local/bin`.

### From source

You need Rust 1.86 or newer, `pkg-config` and the libxkbcommon headers (`libxkbcommon-dev` on Debian and Ubuntu,
`libxkbcommon-devel` on Fedora), plus the runtime packages above.

```bash
git clone https://github.com/Jemaver/jamshot
cd jamshot
cargo build --release
install -Dm755 target/release/jamshot ~/.local/bin/jamshot
```

Fira Sans is used when it is installed; otherwise your default sans-serif font is used.

### Set the shortcut

Open the keyboard shortcuts page in COSMIC Settings and add a custom shortcut with the command `jamshot` (or the
full path to it, if you installed it in `~/.local/bin`). `Print` is a good choice; remove or rebind the built-in
screenshot shortcut first.

### Compositor support

JamShot needs `ext-image-copy-capture-v1`, `wlr-layer-shell` and `wp-viewporter`. It is built and tested on
COSMIC, and also runs on Sway 1.11. Other compositors that implement these protocols should work but have not been
tested.

## Language

The interface follows `LANG`. To pick a language explicitly, set `JAMSHOT_LANG=uk` or `JAMSHOT_LANG=en`, or
write `uk` or `en` to `~/.config/jamshot/lang`.

## How it works

1. Captures every output with `ext-image-copy-capture-v1` into shared memory.
2. Opens one fullscreen `wlr-layer-shell` overlay per output and shows the frozen frame, dimmed.
3. Draws the selection, annotations and toolbar with [tiny-skia](https://github.com/linebender/tiny-skia).
   The toolbar's frosted glass is a pre-blurred copy of the captured screen, so it costs nothing per frame.
4. Keeps finished annotations in a full-resolution copy of the capture. Copy or save crops that copy and encodes a
   PNG.

`jamshot --test-render <input.png> <out-dir>` renders a sample scene without a display. It is handy for
checking UI changes. `JAMSHOT_TIMING=1` prints startup and frame timings.

## Credits

- Icons: [Lucide](https://lucide.dev) (ISC and MIT, see [data/LICENSE-lucide](data/LICENSE-lucide))
- Screenshot background: "Otherworldly Earth", NASA ISS064-E-29444 (public domain), from the COSMIC wallpapers

## License

[MIT](LICENSE)
