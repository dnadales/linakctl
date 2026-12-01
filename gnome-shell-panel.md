# GNOME Shell panel buttons from an extension

The specification of record for the shell half of this project, the same role
`linak-ble-protocol.md` holds for the desk. It carries the facts an extension needs and
the code cannot state. Read it before you write or debug extension code.

Any shell API constant in the extension carries a reference back to this note.

Verified 2026-09-17 against GNOME Shell 49.4 on Wayland, GJS 1.86.0.
"The menu" and "A local icon" were read 2026-11-19 from the 49.4 tag, and not yet run in
the VM.

## Where the shell source is

The shell JavaScript is not on disk on NixOS. The `gnome-shell-49.4` store path holds no
`panelMenu.js`, and `gresource list` over both `bin/gnome-shell` and
`lib/gnome-shell/libshell-17.so` lists no `.js` file. So every citation below points at
the upstream tag:

```
https://gitlab.gnome.org/GNOME/gnome-shell/-/raw/49.4/<path>
```

Cite the tag and not the `gnome-49` branch. On 2026-09-17 the branch and the tag were
identical for `js/ui/panel.js`, `js/ui/panelMenu.js`, `js/misc/util.js` and
`src/st/st-button.c`, and they differed for `js/ui/main.js` and `js/ui/popupMenu.js`.

The second source is any extension that runs on 49, for example
`Bluetooth-Battery-Meter@maniacx.github.com`.

## The extension shape

An extension is one default-export class with `enable` and `disable`:

```js
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

export default class Example extends Extension {
    enable() {}
    disable() {}
}
```

Read from `Bluetooth-Battery-Meter/extension.js:3` and `:13` to `:27`.

The import paths that extension uses, and that this one needs:

| Module | Path |
|---|---|
| `Extension` | `resource:///org/gnome/shell/extensions/extension.js` |
| `Main` | `resource:///org/gnome/shell/ui/main.js` |
| `PanelMenu` | `resource:///org/gnome/shell/ui/panelMenu.js` |
| `PopupMenu` | `resource:///org/gnome/shell/ui/popupMenu.js` |

`metadata.json` needs `uuid`, `name`, `description`, and `shell-version` with `"49"` in
it. The directory name under `~/.local/share/gnome-shell/extensions` must equal the
`uuid`.

## The panel button

`Main.panel.addToStatusArea(role, indicator, position, box)` is at `js/ui/panel.js:726`.

- The indicator must be an instance of `PanelMenu.Button`. Anything else throws a
  `TypeError`. See `panel.js:730`.
- `position` defaults to 0. See `panel.js:733`.
- `box` is `left`, `center` or `right`. An unknown value falls back to the right box, so
  a typo puts the indicator in the right place by accident. See `panel.js:739`.

`PanelMenu.Button._init(menuAlignment, nameText, dontCreateMenu)` is at
`js/ui/panelMenu.js:96`. A truthy `dontCreateMenu` gives the button a
`PopupMenu.PopupDummyMenu` instead of a real menu. See `panelMenu.js:105`.

`PanelMenu.Button.setSensitive(sensitive)` sets `reactive`, `can_focus` and
`track_hover`. It changes no style. See `panelMenu.js:114`.

## The menu

The panel button opens its menu on a press. `vfunc_event` calls `this.menu.toggle()` on
`BUTTON_PRESS` and on `TOUCH_BEGIN`, then returns `Clutter.EVENT_PROPAGATE`. See
`panelMenu.js:136`.

Without `dontCreateMenu`, `_init` gives the button a `PopupMenu.PopupMenu` on the top
side. See `panelMenu.js:108`. A truthy `dontCreateMenu` gives a `PopupDummyMenu`, whose
`toggle()` is empty. See `js/ui/popupMenu.js:1195`.

`PopupMenu.PopupMenuItem(text)` is an item with one label. See `popupMenu.js:284`.
`menu.addMenuItem(item)` adds it. See `popupMenu.js:907`.

An item emits `activate` on a click. The menu connects to the same signal with
`ConnectFlags.AFTER` and closes the top menu. See `popupMenu.js:840` to `:843`, and
`itemActivated` at `:801`. So the handler in the extension runs first, and the menu is
closed while a move runs.

`setOrnament(PopupMenu.Ornament.CHECK)` puts a check before the label, and
`Ornament.NONE` takes it away. The enum is at `popupMenu.js:15`, and `setOrnament` at
`:251`.

`PopupMenuItem(text, {style_class})` adds the class to the item. See `popupMenu.js:122`.
The extension stylesheet uses it for the item padding.

Do not call `item.setSensitive` on a click. After a click on one item, with a
`setSensitive(false)` and then a `setSensitive(true)`, all four items looked hovered the
next time the menu opened. Seen 2026-11-19 in the VM. The likely path, read from the
source and not yet confirmed: `syncSensitive` sets `reactive` (`popupMenu.js:224`), a
`reactive` change makes St set `hover` from its count of pointer entries
(`src/st/st-widget.c:1489` and `:1864`), and the item binds `hover` to `active`, which adds
the `:selected` pseudo class (`popupMenu.js:126` and `:205`). The menu closes under the
pointer at the same time, so that count goes stale.

## The lock screen

An extension stays enabled on the lock screen when `metadata.json` lists `unlock-dialog`
in `session-modes`. The default is `['user']`, so without the key the shell disables the
extension on a lock. See `js/ui/extensionSystem.js:394` for the default, and `:175` for
the check against the current mode.

The `unlock-dialog` mode lists only `dwellClick`, `a11y`, `keyboard` and `quickSettings`
in its panel. See `js/ui/sessionMode.js:67` to `:77`. `_hideIndicators` hides only the
roles in `PANEL_ITEM_IMPLEMENTATIONS`, so an indicator that an extension adds stays
visible. See `js/ui/panel.js:671`.

Read 2026-11-19 from the 49.4 tag, and not yet run in the VM. Whether the menu opens
on the lock screen: did not verify.

## A local icon

`Gio.icon_new_for_string(path)` with an absolute path gives a `GFileIcon`. St loads it
with `st_icon_info_new_for_file`. See `src/st/st-icon-theme.c:4242`.

St paints a file icon in the text colour of the theme only when the file URI ends in
`-symbolic.svg`. See `icon_uri_is_symbolic` at `st-icon-theme.c:1240`, called from
`st_icon_info_is_symbolic` at `:2965`. A file without that suffix keeps the colours in the
SVG. So the desk icon is `desk-symbolic.svg`, and its path carries no `fill`.

The shell's own status icons use the class `system-status-icon` on the icon and
`panel-status-indicators-box` on the box that holds them. See `js/ui/quickSettings.js:864`
and `:877`. The theme gives the icon its size and padding, and the box its spacing. See
`data/theme/gnome-shell-sass/widgets/_panel.scss:32` to `:45`. The battery percentage is an
`St.Label` with `y_expand` and `y_align: CENTER` next to the icon. See
`js/ui/status/system.js:321`. The desk number copies that label, so the extension needs no
stylesheet.

The extension directory is `this.path` on the `Extension` object. See
`js/extensions/sharedInternals.js:79`. The icon sits flat
in `gnome-extension/`, because the flake installs that directory with a `*` glob and no
subdirectory.

## Notifications

`Main.notify(msg, details)` is at `js/ui/main.js:650`. It builds a
`MessageTray.Notification` over `MessageTray.getSystemSource()`, and marks it transient.
See `main.js:651`.

`Main.notifyError(msg, details)` is at `main.js:667`. It writes the same text to the
journal with `console.warn`, then calls `notify`. Use it for a failure, so the message
lands in both places.

## Spawning linakctl

`Gio.Subprocess` searches `PATH`. Verified 2026-09-17 with GJS 1.86.0: a spawn of
`['id', '-un']` by bare name returned `ok=true exit=0 stdout="<user>\n"`.

`communicate_utf8_async` with `communicate_utf8_finish` gives `[ok, stdout, stderr]`, and
the process then answers `get_successful()` and `get_exit_status()`. That is the call that
reads a `linakctl` exit code and its stderr without blocking the shell.

The gnome-shell process environment carries `~/.nix-profile/bin` and
`/etc/profiles/per-user/<user>/bin` on `PATH`. Read 2026-09-17 from
`/proc/<gnome-shell pid>/environ`. So `nix profile install` is enough to make `linakctl`
reachable, and the session needs no restart, because `PATH` names the directory and not
the file.

To stop a spawned `linakctl`, the extension calls `force_exit()`, which sends SIGKILL on
Unix. The `communicate_utf8_async` call takes no cancellable. On success it returns only
after the process has exited, so the next spawn waits on it and cannot overlap the killed
process. A cancelled call returns an error and makes no such promise. Read 2026-11-19
from the `g_subprocess_force_exit` and `g_subprocess_communicate` docs in
`Gio-2.0.gir` of glib 2.86.3, and not yet run in the VM.

The extension does not use a `Gio.Cancellable` to carry the stop. The GIR exposes
`g_cancellable_connect` as a `connect` method, which has the same name as the GObject
signal `connect`. Which one GJS calls: did not verify.

Do not use `Util.trySpawn`. It exists at `js/misc/util.js:118`, and it reports neither the
exit status nor stderr.

## The development loop

The loop is the virtual machine in `devvm.nix`. Do not start a GNOME Shell on the host.
Three facts leave no other way.

A nested shell does not exist. This build of mutter carries no X11 nested backend.
`gnome-shell --nested` answers `Failed to configure: Unknown option --nested`, because
mutter guards that option with `HAVE_X11`. See mutter `src/core/meta-context-main.c:653`
at tag 49.4. `gnome-shell --wayland` on its own takes the native backend and fails with
`Failed to take control of the session: EBUSY`, because the real session holds the seat.

A headless shell does start, and it costs the host the machine. Measured 2026-09-17.
The shell starts `ibus-daemon`, and `ibus-daemon` forks to daemonise, so it
leaves the process tree of the `dbus-run-session` that started it. `dbus-run-session`
kills the bus at exit, and it does not kill a daemon that forked away. The orphan then
spins on a bus socket that no longer exists. One orphan reached 13.1 GB of private
anonymous memory and 97% of one core in 10 minutes, and it grew until a `kill`. A
`--headless` shell with its own `XDG_DATA_HOME` does not contain this, because the
leak leaves through the process tree and not through the file system.

The VM contains it. `virtualisation.memorySize` is 4096 MB, so a guest leak stops at the
guest. See `devvm.nix`.

Wayland has no in-session shell reload, so the real panel needs a log out and a log in.

A disable and enable cycle does not pick up a change to `extension.js`. The shell imports
the file once per process, with `import(extensionJs.get_uri())` and no cache-busting
query. See `js/ui/extensionSystem.js:503`, and the comment at `:505` which states that an
extension can only be imported once. `_canLoad` at `:401` then refuses a second load when
`metadata.version` changed, which is why a new version needs a new shell process.

So every change to the extension code costs a new shell process. Two things follow.
Iterate in the VM, where `systemctl restart display-manager` gives that process over ssh.
Keep the extension thin, and put anything that needs refinement in `linakctl`, which the
extension spawns fresh on every click.

Do not enable the extension in the real session to test it. `gnome-extensions enable`
answers `Extension does not exist` for a symlink the running shell has not seen. A
`gsettings` write to the real key works, and it is drift: a home-manager configuration
that declares `enabled-extensions` reverts the key on the next switch, which disables the
extension again. The declarative install carries the uuid in that list and the extension
in the user packages.

Read 2026-09-17: `org.gnome.shell disable-user-extensions` is `false`.

## What the VM answers

The guest holds a real screen and a real pointer, so a click is a click and a picture is a
screenshot. Read the click log in the terminal the session opens, which runs
`journalctl --user -f -o cat --grep=linakctl`. See `devvm.nix`.

Actor geometry needs a temporary `console.log` in the extension, because a picture carries
no coordinates.

## Checks

`esbuild <file> --format=esm` parses a file that imports `gi://Gio` and exits 1 on a
syntax error. Verified 2026-09-17. It resolves no import, because bundling is off by
default, so the `gi://` and `resource://` schemes cost nothing.

The shell itself is the only check for behaviour. A panel button that builds cleanly still
lands in the wrong box or swallows a click. A click in the VM covers both.

## Not answered

- Whether the spawned `linakctl` reaches `org.bluez` from inside the shell process tree.
  Did not verify.
