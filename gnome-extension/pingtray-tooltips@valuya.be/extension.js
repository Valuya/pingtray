// Tooltips for pingtray's icons in the top bar. They are published on D-Bus
// (StatusNotifierItem's ToolTip), but the AppIndicator extension does not show
// them. This one watches the mouse over its icons and asks pingtray for the
// text then: nothing runs while the mouse is elsewhere.

import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import St from 'gi://St';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const ITEM = 'org.kde.StatusNotifierItem';
const DELAY_MS = 350;
// pingtray refreshes its figures every 5 s
const REFRESH_MS = 2000;
const GAP = 6;

export default class PingtrayTooltips extends Extension {
    enable() {
        this._watched = new Map();
        this._boxes = [Main.panel._leftBox, Main.panel._centerBox, Main.panel._rightBox].map(box => {
            const id = box.connect('child-added', (_box, container) => this._watch(container.child));
            for (const container of box.get_children())
                this._watch(container.child);
            return [box, id];
        });
    }

    disable() {
        this._hide();
        for (const [box, id] of this._boxes)
            box.disconnect(id);
        for (const [button, ids] of this._watched)
            ids.forEach(id => button.disconnect(id));
        this._boxes = null;
        this._watched = null;
    }

    _watch(button) {
        // only AppIndicator's own buttons have an indicator with a bus name
        if (!button?._indicator?.busName || this._watched.has(button))
            return;
        this._watched.set(button, [
            button.connect('notify::hover', () => button.hover ? this._schedule(button) : this._hide()),
            button.connect('button-press-event', () => {
                this._hide();
                return Clutter.EVENT_PROPAGATE;
            }),
            button.connect('destroy', () => {
                if (this._button === button)
                    this._hide();
                this._watched.delete(button);
            }),
        ]);
    }

    _schedule(button) {
        this._hide();
        if (!button._indicator.id?.startsWith('pingtray'))
            return;
        this._button = button;
        this._cancellable = new Gio.Cancellable();
        this._wait(DELAY_MS);
    }

    _wait(ms) {
        this._timer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
            this._timer = 0;
            this._ask(this._button, this._cancellable);
            return GLib.SOURCE_REMOVE;
        });
    }

    _ask(button, cancellable) {
        const {busName, _proxy: proxy} = button._indicator;
        Gio.DBus.session.call(busName, proxy?.g_object_path ?? '/StatusNotifierItem',
            'org.freedesktop.DBus.Properties', 'Get', new GLib.Variant('(ss)', [ITEM, 'ToolTip']),
            new GLib.VariantType('(v)'), Gio.DBusCallFlags.NONE, 1000, cancellable, (bus, result) => {
                let title, text;
                try {
                    [, , title, text] = bus.call_finish(result).recursiveUnpack()[0];
                } catch (e) {
                    if (!e.matches?.(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED))
                        console.debug(`pingtray tooltip: ${e.message}`);
                    return;
                }
                if (cancellable.is_cancelled() || button.menu?.isOpen)
                    return;
                this._show(button, title, text);
                this._wait(REFRESH_MS);
            });
    }

    _show(button, title, text) {
        if (!this._label) {
            this._label = new St.Label({style_class: 'dash-label', style: 'text-align: left; padding: 10px 14px; border-radius: 12px;'});
            this._label.clutter_text.line_wrap = false;
            Main.layoutManager.uiGroup.add_child(this._label);
        }
        const esc = s => GLib.markup_escape_text(s, -1);
        this._label.clutter_text.set_markup(text ? `<b>${esc(title)}</b>\n${esc(text)}` : `<b>${esc(title)}</b>`);
        // under the icon, kept inside its screen
        const [x, y] = button.get_transformed_position();
        const [w, h] = button.get_transformed_size();
        const [, width] = this._label.get_preferred_width(-1);
        const monitor = Main.layoutManager.findMonitorForActor(button) ?? Main.layoutManager.primaryMonitor;
        const left = Math.min(x + (w - width) / 2, monitor.x + monitor.width - width - GAP);
        this._label.set_position(Math.round(Math.max(left, monitor.x + GAP)), Math.round(y + h + GAP));
    }

    _hide() {
        if (this._timer)
            GLib.source_remove(this._timer);
        this._timer = 0;
        this._cancellable?.cancel();
        this._cancellable = null;
        this._button = null;
        if (this._label) {
            this._label.destroy();
            this._label = null;
        }
    }
}
