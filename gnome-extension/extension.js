import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GObject from 'gi://GObject';
import St from 'gi://St';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';

// The handset memory slots. The desk holds four and no more.
// See linak-ble-protocol.md, "Presets".
const SLOTS = [1, 2, 3, 4];

// The desk ignores a target closer than 15 raw units, so a desk that close to a slot
// stands at that slot. See linak-ble-protocol.md, "Frame formats".
const NEAR = 15;

/// Runs linakctl and answers [ok, stdout, stderr]. The spawn searches PATH, and a
/// missing binary rejects. The promise settles only when the process has exited. A
/// non-null `run` gets the process in `run.proc`, so a stop can kill it.
/// See gnome-shell-panel.md, "Spawning linakctl".
function linakctl(run, ...args) {
    return new Promise((resolve, reject) => {
        try {
            const proc = Gio.Subprocess.new(['linakctl', ...args],
                Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_PIPE);
            if (run)
                run.proc = proc;
            proc.communicate_utf8_async(null, null, (process, result) => {
                try {
                    const [, stdout, stderr] = process.communicate_utf8_finish(result);
                    resolve([process.get_successful(), stdout, stderr]);
                } catch (error) {
                    reject(error);
                }
            });
        } catch (error) {
            reject(error);
        }
    });
}

const Presets = GObject.registerClass(
class Presets extends PanelMenu.Button {
    _init(path) {
        // No third argument, so the button gets a real menu and opens it on a press.
        // See gnome-shell-panel.md, "The menu".
        super._init(0.0, 'linakctl desk presets');

        // Which slot the desk stands at, or null. The read at start sets it, then every
        // move sets it.
        this._selected = null;
        // The move in flight as {stopped, proc}, and its promise, or null. One move at a
        // time, because two linakctl processes would write movement frames to the same
        // desk. See linak-ble-protocol.md, "The client-ID gate".
        this._run = null;
        this._move = null;
        // The `linakctl height` that the menu open started, or null. A move waits for
        // it, because two processes that connect the desk at once can fail.
        this._connecting = null;
        this._items = new Map();

        // The same box and classes as the shell's own battery icon and percentage.
        // See gnome-shell-panel.md, "A local icon".
        const box = new St.BoxLayout({style_class: 'panel-status-indicators-box'});
        box.add_child(new St.Icon({
            gicon: Gio.icon_new_for_string(`${path}/desk-symbolic.svg`),
            style_class: 'system-status-icon',
        }));
        this._label = new St.Label({y_expand: true, y_align: Clutter.ActorAlign.CENTER});
        box.add_child(this._label);
        this.add_child(box);

        for (const slot of SLOTS) {
            const item = new PopupMenu.PopupMenuItem(`Preset ${slot}`,
                {style_class: 'linakctl-preset'});
            item.connect('activate', () => this._activate(slot));
            this.menu.addMenuItem(item);
            this._items.set(slot, item);
        }
        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        this._stopItem = new PopupMenu.PopupMenuItem('Stop', {style_class: 'linakctl-preset'});
        this._stopItem.connect('activate', () => this._stop());
        this.menu.addMenuItem(this._stopItem);
        this.menu.connect('open-state-changed', (_menu, open) => {
            if (open)
                this._connect();
        });

        this._paint();
        this._read();
    }

    /// Reads the slots and the height once at start, so the slot the desk stands at
    /// shows before the first move. It holds `_connecting`, so a click waits for it and
    /// the move result wins.
    _read() {
        // A failure stays silent, because the user did nothing. A move reports its own
        // error.
        this._connecting = linakctl(null, 'presets').then(async ([ok, presets]) => {
            if (!ok)
                return;
            const [found, height] = await linakctl(null, 'height');
            if (!found)
                return;
            // `height` prints `<raw> raw, ...`, and `presets` prints `<n> <raw> raw, ...`
            // per slot. See README.md, "Commands".
            const raw = parseInt(height);
            const slot = presets.trim().split('\n')
                .map(line => line.split(' ').map(n => parseInt(n)))
                .find(([, slotRaw]) => Math.abs(slotRaw - raw) < NEAR);
            this._selected = slot?.[0] ?? null;
            this._paint();
        }).catch(() => {}).finally(() => {
            this._connecting = null;
        });
    }

    /// Brings the link up while the user picks a preset. From a down link, the connect
    /// and the GATT service discovery cost about 2.3s before the first read.
    /// See linak-ble-protocol.md, "Latency".
    _connect() {
        if (this._run !== null || this._connecting !== null)
            return;

        // A failure stays silent, because the user only opened the menu. The move
        // connects again and reports its own error.
        this._connecting = linakctl(null, 'height').catch(() => {}).finally(() => {
            this._connecting = null;
        });
    }

    /// Answers one click. The move runs out of process, because a move takes seconds and
    /// the shell must not wait for it. A click during a move stops that move and then
    /// starts its own, so the last click wins.
    _activate(slot) {
        this._stop();
        const run = {stopped: false, proc: null};
        this._run = run;
        this._paint();

        // Wait for the menu-open connect and for the stopped move to exit, because two
        // linakctl processes on the desk at once can fail. A later click can cancel this
        // move before it spawns.
        this._move = Promise.all([this._connecting, this._move]).then(
            () => run.stopped ? null : linakctl(run, 'move', '--preset', `${slot}`)
        ).then(result => {
            // The desk stops when the movement writes stop, so after a cancel it stands
            // between slots. See linak-ble-protocol.md, "Frame formats".
            if (run.stopped) {
                this._selected = null;
                return;
            }
            const [ok, , stderr] = result;
            if (ok) {
                this._selected = slot;
                return;
            }
            // Every linakctl error on stderr names the next action, so the message the
            // user reads is the one the command wrote. notifyError also writes it to the
            // journal. See README.md, "Commands", and gnome-shell-panel.md,
            // "Notifications".
            Main.notifyError(`Desk preset ${slot} failed`,
                stderr.trim().replace(/^error: /, ''));
        }).catch(error => {
            Main.notifyError('Cannot run linakctl',
                `${error.message}. Install it with 'nix profile install .' in the linakctl checkout`);
        }).finally(() => {
            if (this._run === run) {
                this._run = null;
                this._move = null;
            }
            this._paint();
        });
    }

    /// Stops the move in flight, if any. A move that has not spawned yet never spawns.
    _stop() {
        if (this._run === null)
            return;
        this._run.stopped = true;
        this._run.proc?.force_exit();
    }

    /// Shows the slot the desk stands at, as the number next to the icon and as the check
    /// in the menu, and shows Stop only during a move. Stop is hidden and not made
    /// insensitive, because a sensitivity change leaves the items looking hovered.
    /// See gnome-shell-panel.md, "The menu".
    _paint() {
        // A move can outlive the extension, because a disable during a move destroys
        // the button before the move settles.
        if (this._items === null)
            return;

        this._label.text = this._selected === null ? '' : `${this._selected}`;
        this._stopItem.visible = this._run !== null;

        for (const [slot, item] of this._items) {
            item.setOrnament(slot === this._selected
                ? PopupMenu.Ornament.CHECK : PopupMenu.Ornament.NONE);
        }
    }

    destroy() {
        this._items = null;
        super.destroy();
    }
});

export default class LinakctlExtension extends Extension {
    enable() {
        this._presets = new Presets(this.path);
        // The role must be unique in the status area, so it takes the uuid. Position 0
        // in the right box puts the icon at the right end of the top bar.
        // See gnome-shell-panel.md, "The panel button".
        Main.panel.addToStatusArea(this.uuid, this._presets, 0, 'right');
    }

    disable() {
        this._presets.destroy();
        this._presets = null;
    }
}
