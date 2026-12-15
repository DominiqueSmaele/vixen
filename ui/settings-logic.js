// Pure helpers for the navigation rail and the Settings page: no DOM, no Tauri, so Node can test them.
(function (root, factory) {
    const api = factory();
    if (typeof module === 'object' && module.exports) {
        module.exports = api;
    } else {
        root.SettingsLogic = api;
    }
})(typeof self !== 'undefined' ? self : this, function () {
    const appearances = [
        { value: 'system', label: 'System' },
        { value: 'light', label: 'Light' },
        { value: 'dark', label: 'Dark' },
    ];

    const models = [
        { value: '', label: 'Default' },
        { value: 'opus', label: 'Opus' },
        { value: 'sonnet', label: 'Sonnet' },
        { value: 'haiku', label: 'Haiku' },
    ];

    const permissionModes = [
        { value: 'auto', label: 'Auto', help: 'Claude Code decides what is safe to run and only asks for risky actions.' },
        { value: 'acceptEdits', label: 'Accept edits', help: 'File edits go through. Commands and other tools ask you first.' },
        { value: 'default', label: 'Ask first', help: 'Every edit and command waits for your approval.' },
    ];

    /** The text for a count badge: nothing for zero, and 99+ when it gets silly. */
    function badgeText(count) {
        if (!count || count < 0) return '';
        return count > 99 ? '99+' : String(count);
    }

    /** How the mail catcher is doing, for the rail and the Settings page. */
    function smtpStatus(smtp) {
        if (smtp?.running) return { tone: 'ok', label: `Catching mail on 127.0.0.1:${smtp.port}`, detail: '' };
        if (smtp?.error) return { tone: 'error', label: `Port ${smtp.port} isn't available`, detail: smtp.error };
        return { tone: 'pending', label: 'Starting the mail catcher…', detail: '' };
    }

    function soundLabel(sound) {
        return sound ? sound : 'None';
    }

    function permissionHelp(mode) {
        return permissionModes.find((option) => option.value === mode)?.help ?? '';
    }

    /** A copy of the preferences with one value changed. */
    function withPreference(preferences, key, value) {
        if (!(key in preferences)) throw new Error(`Unknown preference: ${key}`);
        return { ...preferences, [key]: value };
    }

    /** A valid SMTP port, or null. Ports below 1024 need root on macOS. */
    function parsePort(value) {
        const text = String(value ?? '').trim();
        if (!/^\d+$/.test(text)) return null;
        const port = Number(text);
        return port >= 1024 && port <= 65535 ? port : null;
    }

    return { appearances, models, permissionModes, badgeText, smtpStatus, soundLabel, permissionHelp, withPreference, parsePort };
});
