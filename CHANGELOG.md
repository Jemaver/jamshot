# Changelog

## 1.0.0

### Added

- Redo with `Ctrl+Shift+Z` or `Ctrl+Y`
- `Shift` snaps lines and arrows to 45° and keeps rectangles square
- `--help` and `--version`
- A `.deb` package, a `PKGBUILD` for Arch-based systems, a desktop entry and an app icon

### Fixed

- Toolbar icons were drawn too small at 100 % and were cut off on scaled monitors
- Rotated and mirrored monitors were captured sideways
- Holding a key while typing text now repeats it
- A stray click outside the selection no longer drops the selection and annotations
- Clicking between toolbar buttons no longer starts a new selection
- Shortcuts follow the key labels on QWERTZ, AZERTY and other Latin layouts
- Touchpad scrolling no longer jumps straight to the largest or smallest size
- Pressing the shortcut again while JamShot is open no longer opens a second overlay
- Two screenshots saved within a second no longer overwrite each other
- If copying fails, the screenshot is saved to a file instead of being lost
- A monitor that is asleep no longer keeps JamShot from opening
- Errors are shown as notifications, so they are visible when JamShot is started by a shortcut

### Changed

- Screenshots go to the `Screenshots` folder inside your configured pictures folder (`XDG_PICTURES_DIR`), which may
  have a translated name. It is still `~/Pictures/Screenshots` when nothing is configured.
- Only the changed parts of the screen are redrawn, and startup work runs in parallel

## 0.1.0

- First version
