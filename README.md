# winplace

Launch a Windows program and put its window at a fixed position and size, every time.

## Tools

### `winplace`

```text
winplace --x X --y Y [--width W --height H] [--maximize] [options] -- PROGRAM [ARGS...]
```

- `--x`, `--y`: top-left corner of the window's visible frame, in physical pixels across the whole desktop. Monitors left of or above the main one have negative coordinates.
- `--width`, `--height`: window size. Leave both out to keep the app's own size.
- `--maximize`: maximize the window on the monitor that contains `--x`/`--y`. The window keeps the given size and position for when it is un-maximized.
- `--title TEXT`: choose the window whose title contains TEXT, for launchers and Store apps.
- `--exe NAME`: the window belongs to program NAME, not to the program that was launched. Use this for launchers that start the real app and then exit, such as Discord's `Discord.exe --processStart Discord.exe`.
- `--timeout SECS`: how long to wait for the window to appear (default 20).
- `--settle MS`: how long to keep correcting the window if the app moves itself (default 2000).
- `--no-frame-fix`: position the raw window rectangle, including the invisible resize borders of Windows 10 and 11.

The program has no console window, so you can use it as a shortcut target without a console flashing. Errors and `--help` appear in a message box.

It also handles apps that allow only one copy, like Discord. If that app is already running, `winplace` moves the window that is already open.

### `winplace-capture`

Prints the `winplace` command that puts a window back where it is now. Run it from a terminal:

```text
winplace-capture                 # 5 seconds to click the window you want
winplace-capture --exe discord   # all windows of a program
winplace-capture --title "Visual Studio"
winplace-capture --list          # every normal window
```

When the app has its own Start menu shortcut, the command launches the app through that shortcut's target. Apps like Discord keep the real program in a versioned folder, and the shortcut target keeps working after updates.

#### Taskbar shortcuts

```text
winplace-capture --exe discord --shortcut "Discord (placed)"
```

This saves the command as a Start menu shortcut with the app's icon and the app's taskbar ID (AppUserModelID). When you pin the shortcut, it shares a taskbar button with the app's windows, so you don't get two icons. To pin it, open Start, search for the shortcut's name, right-click it and choose **Pin to taskbar**. If the app is already pinned, unpin it first.

The Start menu shows only one entry per taskbar ID. If the app's own Start menu shortcut already uses the ID, as Discord's does, the new shortcut would be hidden there, so it's saved to the Desktop instead. To pin it from there, right-click it, choose **Show more options**, then **Pin to taskbar**. You can delete the file afterwards.

The taskbar ID comes from the window itself, or from the app's package for Store-installed apps, or from the app's existing Start menu shortcut. Other options:

- `--shortcut PATH.lnk`: write the shortcut to that path instead of the Start menu.
- `--force`: replace an existing shortcut.
- `--program PATH`, `--args "ARGS"`: change what gets launched.
- `--icon PATH[,N]`, `--aumid ID`: set the icon or the taskbar ID yourself.

`winplace-capture` expects `winplace.exe` to be in the same folder.

## Build

```text
cargo build --release
```

The programs are written to `target\release\winplace.exe` and `target\release\winplace-capture.exe`. Windows only.
