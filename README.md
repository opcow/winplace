# winplace

Launch a Windows program and put its window at a fixed position and size, every time.

## Tools

### `winplace`

```
winplace --x X --y Y [--width W --height H] [--maximize] [options] -- PROGRAM [ARGS...]
```

- `--x`, `--y`: top-left corner of the window's visible frame, in physical pixels across the whole desktop. Monitors left of or above the main one have negative coordinates.
- `--width`, `--height`: window size. Leave both out to keep the app's own size.
- `--maximize`: maximize the window on the monitor that contains `--x`/`--y`. The window keeps the given size and position for when it is un-maximized.
- `--title TEXT`: choose the window whose title contains TEXT, for launchers and Store apps.
- `--timeout SECS`: how long to wait for the window to appear (default 20).
- `--settle MS`: how long to keep correcting the window if the app moves itself (default 2000).
- `--no-frame-fix`: position the raw window rectangle, including the invisible resize borders of Windows 10 and 11.

The program has no console window, so you can use it as a shortcut target without a console flashing. Errors and `--help` appear in a message box.

It also handles apps that allow only one copy, like Discord. If that app is already running, `winplace` moves the window that is already open.

### `winplace-capture`

Prints the `winplace` command that puts a window back where it is now. Run it from a terminal:

```
winplace-capture                 # 5 seconds to click the window you want
winplace-capture --exe discord   # all windows of a program
winplace-capture --title "Visual Studio"
winplace-capture --list          # every normal window
```

## Build

```
cargo build --release
```

The programs are written to `target\release\winplace.exe` and `target\release\winplace-capture.exe`. Windows only.
