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
- `--quiet`: show no message box when something goes wrong, for example when the window never appears.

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

### `winplace-menu`

Places windows without a terminal, from an icon in the notification area.

**Install.** Double-click `winplace-menu.exe` and answer **Yes**. It is the only file you need. It installs itself for your account only, in `%LOCALAPPDATA%\Programs\winplace`, with no administrator rights needed. It also copies itself there as `winplace.exe`, which the placed shortcuts start: under that name it runs as `winplace`. It appears in **Settings → Apps → Installed apps**.

- **Update**: double-click a newer `winplace-menu.exe`. It closes the icon, replaces the installed files and starts the icon again. Placed apps keep working, including one that is starting at that moment.
- **Moving from an older copy**: if placed apps use a `winplace.exe` somewhere else, such as a copy from before there was an installer, installing points them at the installed copy and tells you which folder you can delete. All-users shortcuts need administrator rights for this, so Windows asks once.
- **Uninstall**: in **Settings → Apps → Installed apps**, or with `winplace-menu --uninstall`. It first puts every placed app's shortcuts and startup entries back the way they were. If some can't be put back, it lists them and asks before going on, because they won't work without winplace. Then it removes the icon, the menu items and the installed files.

The exe isn't code-signed, so the first time you run a download Windows may say "Windows protected your PC": choose **More info**, then **Run anyway**.

**The icon.** Click it (left or right) for its menu. On Windows 11 it may be hidden behind the **^** arrow by the clock; drag it onto the taskbar to keep it in view.

- **Place a window…**: click any window. winplace brings it to the front and asks you to move and size it, then click OK. From then on, the app's shortcuts open it there.
- **Placed apps**: one submenu per placed app, showing where it opens and which shortcuts were changed, with **Open**, **Change position…** and **Undo**.
- **Start with Windows**: on after setup.
- **How winplace works** and **Quit**.

**Right-click menu.** Every shortcut (`.lnk` file) also gets **Place window (winplace)** and **Undo placement (winplace)**, under **Show more options** on Windows 11. They do the same as the icon's menu, for the app that shortcut opens; if the app isn't running, it's opened first.

How it works:

- **Which shortcuts**: winplace finds the app's shortcuts on the taskbar, in both Start menus and on both desktops: those with the window's taskbar ID (AppUserModelID), or else those that start the window's program. All of them are changed together, and the prompt lists them first. If it finds none, pin the app to the taskbar and try again.
- **Changed, not copied**: each shortcut keeps its name, icon, working folder and taskbar ID, and its target becomes `winplace.exe`. That's why it works for apps like Discord: a second shortcut with the same taskbar ID would be hidden in the Start menu. If the shortcut had no taskbar ID and the window has one, it's added. The shortcut's tooltip says where the window opens.
- **All-users shortcuts**: changing shortcuts in the all-users Start menu needs administrator rights. Windows asks once for all of them. A few shortcuts that come with Windows, such as Character Map and Registry Editor, are kept open by the system and can't be changed even then. winplace lists them as not changed; pin the app to the taskbar to get a shortcut of your own.
- **Starting with Windows**: if the app starts at sign-in from a registry Run entry, that entry is changed too, so the window opens in its place at startup as well. A Run entry is the kind of entry Discord, Spotify and Steam use, and it is listed as "Starts with Windows". It then waits up to 120 seconds for the window and shows no error, because startup can be slow. Entries that start the app minimized or in the tray (`--minimized`, `-silent` and similar) are left alone, and the prompt lists them as not changed. Entries for all users need administrator rights, like all-users shortcuts. Apps in the Startup folder are covered by the shortcut rules.
- **App updates**: some apps, Discord among them, rewrite their own shortcut or startup entry when they update or when you change their "open at startup" setting. If the window stops opening in its place, choose **Change position…** again.
- **Backups**: the original shortcuts and startup commands are kept in `%LOCALAPPDATA%\winplace\backups` until you undo.
- **Old taskbar menus**: earlier versions added items to pinned apps' jump lists. Installing removes them.

## Build

```text
cargo build --release
```

The programs are written to `target\release\`: `winplace.exe`, `winplace-capture.exe` and `winplace-menu.exe`. Windows only. To hand winplace to someone, `winplace-menu.exe` is all they need: it includes `winplace`.

The build gives the programs winplace's icon and version details with the Windows SDK's resource compiler (`rc.exe`). Without the SDK they build without them, with a warning.
