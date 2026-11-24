// GNOME Shell caches ES modules by URL for the whole session, so this loader
// imports from build/<id>/ (written by tools/deploy.sh) to hot-reload without
// a logout. Changes to this file or metadata.json still need a login.

import GLib from 'gi://GLib';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

export default class CodeyExtension extends Extension {
    enable() {
        const token = {};
        this._token = token;
        import(this._modulePath())
            .then(({Codey}) => {
                if (this._token !== token)
                    return;
                this._codey = new Codey();
            })
            .catch(e => logError(e, 'codey: failed to load'));
    }

    disable() {
        this._token = null;
        this._codey?.destroy();
        this._codey = null;
    }

    _modulePath() {
        try {
            const [, bytes] = GLib.file_get_contents(
                GLib.build_filenamev([this.path, 'build', 'CURRENT']));
            const id = new TextDecoder().decode(bytes).trim();
            if (/^[0-9]+$/.test(id))
                return `./build/${id}/codey.js`;
        } catch {
        }
        return './src/codey.js';
    }
}
