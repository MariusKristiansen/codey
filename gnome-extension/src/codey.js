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
    return runJson(['--list-json']);
}

function runJson(args) {
    return new Promise((resolve, reject) => {
        try {
            const proc = Gio.Subprocess.new([codeyPath(), ...args],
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
        return 'just now';
    if (d < 3600)
        return `${Math.floor(d / 60)} min ago`;
    if (d < 86400)
        return `${Math.floor(d / 3600)} h ago`;
    return `${Math.floor(d / 86400)} d ago`;
}

function folder(path) {
    if (!path)
        return '';
    const home = GLib.get_home_dir();
    if (path === home)
        return '';
    const display = path.startsWith(`${home}/`) ? `~/${path.slice(home.length + 1)}` : path;
    const parts = display.split('/').filter(Boolean);
    return parts.length > 3 ? `…/${parts.slice(-2).join('/')}` : display;
}

const STATUS_COLOR = {busy: '#f0c674', attention: '#e8875f', idle: 'rgba(255,255,255,0.3)'};

const SessionItem = GObject.registerClass(
class SessionItem extends PopupMenu.PopupBaseMenuItem {
    _init(title, detail, {status = null, current = false, pill = null, pillAttention = false} = {}) {
        super._init();
        this.style = 'padding-top: 6px; padding-bottom: 6px;';
        if (status) {
            this.add_child(new St.Label({
                text: '●',
                y_align: Clutter.ActorAlign.CENTER,
                style: `font-size: 0.7em; margin-right: 4px; color: ${STATUS_COLOR[status]};`,
            }));
        }
        const box = new St.BoxLayout({vertical: true, x_expand: true, y_align: Clutter.ActorAlign.CENTER});
        box.add_child(new St.Label({text: title}));
        if (detail) {
            const d = new St.Label({text: detail, style: 'font-size: 0.85em; color: rgba(255,255,255,0.55);'});
            d.clutter_text.line_wrap = true;
            box.add_child(d);
        }
        this.add_child(box);
        if (pill) {
            this.add_child(new St.Label({
                text: pill,
                y_align: Clutter.ActorAlign.CENTER,
                style: `font-size: 0.8em; padding: 1px 8px; border-radius: 999px; margin-left: 8px; background-color: ${pillAttention ? 'rgba(232,135,95,0.3)' : 'rgba(255,255,255,0.1)'};`,
            }));
        }
        if (current) {
            this.add_child(new St.Icon({icon_name: 'object-select-symbolic', icon_size: 14, y_align: Clutter.ActorAlign.CENTER, style: 'margin-left: 8px;'}));
        }
    }
});

class Chips {
    constructor() {
        this.box = new St.BoxLayout({style: 'spacing: 6px; margin-right: 4px;', y_align: Clutter.ActorAlign.CENTER});
        this._key = '';
    }

    placeBefore(indicator) {
        const container = indicator.container;
        const parent = container.get_parent();
        parent.insert_child_below(this.box, container);
    }

    update(data) {
        const tabs = data?.codey_running ? (data.open ?? []) : [];
        const key = JSON.stringify(tabs.map(t => [t.session_id, t.title, t.status, t.attention, t.selected]));
        if (key === this._key)
            return;
        this._key = key;
        this.box.destroy_all_children();
        for (const t of tabs) {
            const color = t.attention ? '#e8875f' : t.status === 'busy' ? '#f0c674' : '#8d93a1';
            const chip = new St.Button({
                style: `border-radius: 10px; padding: 1px 9px; background-color: ${t.selected ? 'rgba(255,255,255,0.18)' : 'rgba(255,255,255,0.07)'};`,
                reactive: true,
                can_focus: true,
                track_hover: true,
            });
            const inner = new St.BoxLayout({style: 'spacing: 6px;'});
            inner.add_child(new St.Widget({style: `width: 7px; height: 7px; border-radius: 4px; background-color: ${color};`, y_align: Clutter.ActorAlign.CENTER}));
            inner.add_child(new St.Label({text: t.title, y_align: Clutter.ActorAlign.CENTER, style: 'font-size: 0.9em;'}));
            chip.set_child(inner);
            chip.connect('clicked', () => openSession(t.session_id, t.elsewhere_pids, t.title));
            this.box.add_child(chip);
        }
    }

    destroy() {
        this.box.destroy();
    }
}

const Indicator = GObject.registerClass(
class Indicator extends PanelMenu.Button {
    _init(onData) {
        super._init(0.0, 'codey');
        this._onData = onData;
        const box = new St.BoxLayout({style_class: 'panel-status-menu-box'});
        const iconFile = GLib.build_filenamev([GLib.path_get_dirname(GLib.filename_from_uri(import.meta.url)[0]), 'codey-symbolic.svg']);
        box.add_child(new St.Icon({gicon: Gio.icon_new_for_string(iconFile), style_class: 'system-status-icon'}));
        this._count = new St.Label({text: '', y_align: Clutter.ActorAlign.CENTER, visible: false});
        box.add_child(this._count);
        this.add_child(box);

        this._data = null;
        this._hits = null;
        this._query = '';
        this._deep = false;
        this._searchGen = 0;

        const searchItem = new PopupMenu.PopupBaseMenuItem({reactive: false, can_focus: false});
        this._entry = new St.Entry({hint_text: 'Search sessions', x_expand: true, can_focus: true, track_hover: true, style_class: 'search-entry'});
        this._entry.clutter_text.connect('text-changed', () => this._onQuery());
        this._entry.clutter_text.connect('activate', () => this._firstResult?.activate(Clutter.get_current_event()));
        searchItem.add_child(this._entry);
        this.menu.addMenuItem(searchItem);
        this._deepItem = new PopupMenu.PopupSwitchMenuItem('Deep search (what was said)', false);
        this._deepItem.connect('toggled', (_i, state) => {
            this._deep = state;
            this._runSearch();
        });
        this.menu.addMenuItem(this._deepItem);
        this._sections = new PopupMenu.PopupMenuSection();
        this.menu.addMenuItem(this._sections);
        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        const fresh = new PopupMenu.PopupMenuItem('New session');
        fresh.connect('activate', () => run(['--new', GLib.get_home_dir()]));
        this.menu.addMenuItem(fresh);
        this._show = new PopupMenu.PopupMenuItem('Show codey');
        this._show.connect('activate', () => run([]));
        this.menu.addMenuItem(this._show);

        this.menu.connect('open-state-changed', (_m, open) => {
            if (open) {
                this._refresh(true);
                GLib.idle_add(GLib.PRIORITY_DEFAULT, () => {
                    global.stage.set_key_focus(this._entry);
                    return GLib.SOURCE_REMOVE;
                });
            }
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
            await this._refreshInner(rebuild);
        } catch (e) {
            logError(e, 'codey: menu refresh failed');
        }
    }

    async _refreshInner(rebuild) {
        try {
            this._data = await listing();
        } catch (e) {
            this._data = {error: e.message};
        }
        this._onData?.(this._data);
        const busy = (this._data.open ?? []).filter(t => t.status === 'busy').length;
        this._count.text = busy ? `${busy}` : '';
        this._count.visible = busy > 0;
        if (rebuild)
            this._build();
    }

    _onQuery() {
        this._query = this._entry.get_text().trim();
        if (this._debounce)
            GLib.source_remove(this._debounce);
        this._debounce = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 200, () => {
            this._debounce = null;
            this._runSearch();
            return GLib.SOURCE_REMOVE;
        });
    }

    async _runSearch() {
        const gen = ++this._searchGen;
        if (!this._query) {
            this._hits = null;
            this._build();
            return;
        }
        const args = ['search', '--json', ...(this._deep ? ['--deep'] : []), ...this._query.split(/\s+/)];
        let hits;
        try {
            hits = await runJson(args);
        } catch (e) {
            hits = [];
        }
        if (gen !== this._searchGen)
            return;
        this._hits = hits;
        this._build();
    }

    _section(title) {
        this._sections.addMenuItem(new PopupMenu.PopupSeparatorMenuItem(title));
    }

    _add(item) {
        this._firstResult ??= item;
        this._sections.addMenuItem(item);
    }

    _build() {
        this._sections.removeAll();
        this._firstResult = null;
        const data = this._data;
        if (!data) {
            this._sections.addMenuItem(new PopupMenu.PopupMenuItem('Loading…', {reactive: false}));
            return;
        }
        if (data.error) {
            this._sections.addMenuItem(new PopupMenu.PopupMenuItem(`codey not available: ${data.error}`, {reactive: false}));
            return;
        }
        this._show.label.text = data.codey_running ? 'Show codey' : 'Start codey';

        if (data.problems?.length) {
            const warn = new PopupMenu.PopupMenuItem(`⚠ codey: ${data.problems.length} problem${data.problems.length === 1 ? '' : 's'} with Claude Code internals (run codey doctor)`, {reactive: false});
            this._sections.addMenuItem(warn);
        }

        const q = this._query.toLowerCase();
        const deepSearch = this._deep && q;
        const openTabs = data.open.filter(t => !q || deepSearch ? !deepSearch : `${t.title} ${t.cwd}`.toLowerCase().includes(q));
        if (openTabs.length) {
            this._section(data.codey_running ? 'Open tabs' : 'Tabs (reopen with codey)');
            for (const tab of openTabs) {
                const status = tab.attention ? 'attention' : tab.status === 'busy' ? 'busy' : 'idle';
                const pill = tab.elsewhere_pids ? 'in another terminal' : status === 'attention' ? 'needs you' : status === 'busy' ? 'working…' : null;
                const item = new SessionItem(tab.title, folder(tab.cwd), {status, current: tab.selected, pill, pillAttention: status === 'attention'});
                item.connect('activate', () => openSession(tab.session_id, tab.elsewhere_pids, tab.title));
                this._add(item);
            }
        }

        const openIds = new Set(data.open.map(t => t.session_id));
        const list = this._hits
            ? this._hits.filter(h => deepSearch || !openIds.has(h.session_id)).slice(0, 25)
            : data.recent;
        this._section(!q ? 'Recent sessions' : deepSearch ? `Sessions mentioning “${this._query}”` : `Sessions matching “${this._query}”`);
        if (!list.length)
            this._sections.addMenuItem(new PopupMenu.PopupMenuItem(this._hits ? 'No sessions found' : 'Searching…', {reactive: false}));
        for (const s of list) {
            const title = s.title ?? 'Untitled session';
            const parts = [folder(s.cwd), ago(s.modified)];
            if (deepSearch && s.matches)
                parts.push(`${s.matches} match${s.matches === 1 ? '' : 'es'}`);
            let detail = parts.filter(Boolean).join(' · ');
            if (s.snippet)
                detail += `\n${s.snippet.length > 110 ? s.snippet.slice(0, 110) + '…' : s.snippet}`;
            const pill = s.elsewhere_pids ? 'in another terminal' : openIds.has(s.session_id) ? 'open' : null;
            const item = new SessionItem(title, detail, {pill});
            item.connect('activate', () => openSession(s.session_id, s.elsewhere_pids, title));
            this._add(item);
        }
    }

    destroy() {
        if (this._timer)
            GLib.source_remove(this._timer);
        if (this._debounce)
            GLib.source_remove(this._debounce);
        this._timer = null;
        super.destroy();
    }
});

export class Codey {
    constructor() {
        this._chips = new Chips();
        this._indicator = new Indicator(data => this._chips?.update(data));
        Main.panel.addToStatusArea('codey', this._indicator);
        this._chips.placeBefore(this._indicator);
    }

    destroy() {
        this._indicator?.destroy();
        this._indicator = null;
        this._chips?.destroy();
        this._chips = null;
    }
}
