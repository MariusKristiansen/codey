import GObject from 'gi://GObject';
import GLib from 'gi://GLib';
import Gio from 'gi://Gio';
import St from 'gi://St';
import Clutter from 'gi://Clutter';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';

const APP_ID = 'io.github.codey';
const POLL_SECONDS = 4;

function codeyPath() {
    return GLib.find_program_in_path('codey')
        ?? GLib.build_filenamev([GLib.get_home_dir(), '.cargo', 'bin', 'codey']);
}

function listing() {
    return new Promise((resolve, reject) => {
        try {
            const proc = Gio.Subprocess.new([codeyPath(), '--list-json'],
                Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_SILENCE);
            proc.communicate_utf8_async(null, null, (p, res) => {
                try {
                    const [, out] = p.communicate_utf8_finish(res);
                    resolve(JSON.parse(out));
                } catch (e) {
                    reject(e);
                }
            });
        } catch (e) {
            reject(e);
        }
    });
}

function codeyWindow() {
    return global.get_window_actors()
        .map(a => a.meta_window)
        .find(w => w.get_gtk_application_id?.() === APP_ID || w.get_wm_class() === APP_ID);
}

function run(args) {
    try {
        Gio.Subprocess.new([codeyPath(), ...args], Gio.SubprocessFlags.NONE);
    } catch (e) {
        Main.notify('codey', `Could not start codey: ${e.message}`);
        return;
    }
    let tries = 0;
    GLib.timeout_add(GLib.PRIORITY_DEFAULT, 150, () => {
        const win = codeyWindow();
        if (win) {
            Main.activateWindow(win);
            return GLib.SOURCE_REMOVE;
        }
        return ++tries < 20 ? GLib.SOURCE_CONTINUE : GLib.SOURCE_REMOVE;
    });
}

function focusElsewhere(pids, title) {
    const win = global.get_window_actors()
        .map(a => a.meta_window)
        .find(w => pids.includes(w.get_pid()));
    if (win)
        Main.activateWindow(win);
    else
        Main.notify('codey', `"${title}" is running in another terminal (claude pid ${pids[0]}). Close it there to open it in codey.`);
}

function openSession(sessionId, pids, title) {
    if (pids)
        focusElsewhere(pids, title);
    else
        run(sessionId ? ['--session', sessionId] : []);
}

function ago(seconds) {
    const d = Math.max(0, Date.now() / 1000 - seconds);
    if (d < 60)
        return 'now';
    if (d < 3600)
        return `${Math.floor(d / 60)} min`;
    if (d < 86400)
        return `${Math.floor(d / 3600)} h`;
    return `${Math.floor(d / 86400)} d`;
}

function folder(path) {
    if (!path)
        return '';
    const home = GLib.get_home_dir();
    if (path === home)
        return '~';
    return path.startsWith(`${home}/`) ? `~/${path.slice(home.length + 1)}` : path;
}

const SessionItem = GObject.registerClass(
class SessionItem extends PopupMenu.PopupBaseMenuItem {
    _init(title, detail, busy) {
        super._init();
        const box = new St.BoxLayout({vertical: true, x_expand: true});
        box.add_child(new St.Label({text: title, style: 'font-weight: bold;'}));
        if (detail)
            box.add_child(new St.Label({text: detail, style: 'font-size: 0.85em; color: #9a9a9a;'}));
        this.add_child(box);
        if (busy) {
            this.add_child(new St.Label({
                text: 'working…',
                y_align: Clutter.ActorAlign.CENTER,
                style: 'font-size: 0.85em; color: #e7c547;',
            }));
        }
    }
});

const Indicator = GObject.registerClass(
class Indicator extends PanelMenu.Button {
    _init() {
        super._init(0.0, 'codey');
        const box = new St.BoxLayout({style_class: 'panel-status-menu-box'});
        const iconFile = GLib.build_filenamev([GLib.path_get_dirname(GLib.filename_from_uri(import.meta.url)[0]), 'codey-symbolic.svg']);
        box.add_child(new St.Icon({gicon: Gio.icon_new_for_string(iconFile), style_class: 'system-status-icon'}));
        this._count = new St.Label({text: '', y_align: Clutter.ActorAlign.CENTER, visible: false});
        box.add_child(this._count);
        this.add_child(box);

        this._data = null;
        this.menu.connect('open-state-changed', (_m, open) => {
            if (open)
                this._refresh(true);
        });
        this._build();
        this._refresh(false);
        this._timer = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, POLL_SECONDS, () => {
            this._refresh(false);
            return GLib.SOURCE_CONTINUE;
        });
    }

    async _refresh(rebuild) {
        try {
            this._data = await listing();
        } catch (e) {
            this._data = {error: e.message};
        }
        const busy = (this._data.open ?? []).filter(t => t.status === 'busy').length;
        this._count.text = busy ? `${busy}` : '';
        this._count.visible = busy > 0;
        if (rebuild)
            this._build();
    }

    _section(title) {
        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem(title));
    }

    _build() {
        this.menu.removeAll();
        const data = this._data;
        if (!data) {
            this.menu.addMenuItem(new PopupMenu.PopupMenuItem('Loading…', {reactive: false}));
            return;
        }
        if (data.error) {
            this.menu.addMenuItem(new PopupMenu.PopupMenuItem(`codey not available: ${data.error}`, {reactive: false}));
            return;
        }

        if (data.problems?.length) {
            const warn = new PopupMenu.PopupMenuItem(`⚠ codey: ${data.problems.length} problem${data.problems.length === 1 ? '' : 's'} with Claude Code internals (run codey doctor)`, {reactive: false});
            this.menu.addMenuItem(warn);
        }

        if (data.open.length) {
            this._section(data.codey_running ? 'Open tabs' : 'Tabs (reopen with codey)');
            for (const tab of data.open) {
                const detail = [folder(tab.cwd), tab.elsewhere_pids ? 'open in another terminal' : '']
                    .filter(Boolean).join(' · ');
                const item = new SessionItem(tab.title, detail, tab.status === 'busy');
                item.connect('activate', () => openSession(tab.session_id, tab.elsewhere_pids, tab.title));
                this.menu.addMenuItem(item);
            }
        }

        if (data.recent.length) {
            this._section('Recent sessions');
            for (const s of data.recent) {
                const title = s.title ?? 'untitled';
                const detail = [folder(s.cwd), ago(s.modified), s.elsewhere_pids ? 'open in another terminal' : '']
                    .filter(Boolean).join(' · ');
                const item = new SessionItem(title, detail, false);
                item.connect('activate', () => openSession(s.session_id, s.elsewhere_pids, title));
                this.menu.addMenuItem(item);
            }
        }

        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        const fresh = new PopupMenu.PopupMenuItem('New session');
        fresh.connect('activate', () => run(['--new', GLib.get_home_dir()]));
        this.menu.addMenuItem(fresh);
        const show = new PopupMenu.PopupMenuItem(data.codey_running ? 'Show codey' : 'Start codey');
        show.connect('activate', () => run([]));
        this.menu.addMenuItem(show);
    }

    destroy() {
        if (this._timer)
            GLib.source_remove(this._timer);
        this._timer = null;
        super.destroy();
    }
});

export class Codey {
    constructor() {
        this._indicator = new Indicator();
        Main.panel.addToStatusArea('codey', this._indicator);
    }

    destroy() {
        this._indicator?.destroy();
        this._indicator = null;
    }
}
