// The Settings page. Every change saves right away; only the SMTP port has a button,
// because changing it restarts the mail catcher.
// Uses the helpers app.js defines ($, call, toast, escapeHtml, envBlock, mailEnvLines, state).

const Settings = window.SettingsLogic;

const settingsState = {
    view: null,
    openMenu: null,
    instructionsTimer: null,
};

const settingsIcons = {
    chevron: '<svg viewBox="0 0 24 24"><path d="m7 10 5 5 5-5"/></svg>',
    check: '<svg viewBox="0 0 24 24"><path d="m5 12 5 5L20 7"/></svg>',
    play: '<svg viewBox="0 0 24 24"><path d="M8 5v14l11-7Z"/></svg>',
    folder: '<svg viewBox="0 0 24 24"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/></svg>',
};

// ---- Controls ---------------------------------------------------------------------

function segmentedHtml(key, value, options) {
    return `
        <div class="segmented" role="radiogroup">
            ${options
                .map(
                    (option) =>
                        `<button role="radio" aria-checked="${option.value === value}" class="${option.value === value ? 'active' : ''}" data-pref="${key}" data-value="${escapeHtml(option.value)}">${escapeHtml(option.label)}</button>`,
                )
                .join('')}
        </div>`;
}

function toggleHtml(key, checked, extra = '') {
    return `<button class="toggle ${checked ? 'on' : ''}" role="switch" aria-checked="${checked}" data-toggle-pref="${key}" ${extra}><span></span></button>`;
}

function dropdownHtml(key, value, options) {
    const current = options.find((option) => option.value === value) ?? { label: value };
    const open = settingsState.openMenu === key;
    return `
        <div class="dropdown ${open ? 'open' : ''}">
            <button class="dropdown-button" data-dropdown="${key}" aria-haspopup="listbox" aria-expanded="${open}">
                <span>${escapeHtml(current.label)}</span>${settingsIcons.chevron}
            </button>
            ${
                open
                    ? `<div class="dropdown-menu" role="listbox">
                           ${options
                               .map(
                                   (option) => `
                                    <button role="option" aria-selected="${option.value === value}" class="dropdown-option ${option.value === value ? 'selected' : ''}" data-pref="${key}" data-value="${escapeHtml(option.value)}">
                                        <span>${escapeHtml(option.label)}</span>${option.value === value ? settingsIcons.check : ''}
                                    </button>`,
                               )
                               .join('')}
                       </div>`
                    : ''
            }
        </div>`;
}

function rowHtml(label, help, control, className = '') {
    return `
        <div class="settings-row ${className}">
            <div class="settings-text">
                <div class="settings-label">${label}</div>
                ${help ? `<div class="settings-help">${help}</div>` : ''}
            </div>
            <div class="settings-control">${control}</div>
        </div>`;
}

function sectionHtml(title, rows, id = '') {
    return `
        <section class="settings-section" ${id ? `id="${id}"` : ''}>
            <h2>${title}</h2>
            <div class="settings-card">${rows}</div>
        </section>`;
}

// ---- Page -------------------------------------------------------------------------

function mailSectionHtml() {
    const status = Settings.smtpStatus(state.smtp);
    return sectionHtml(
        'Mail',
        rowHtml(
            'Mail catcher',
            status.detail ? escapeHtml(status.detail) : 'Mail sent to this port is caught, never delivered.',
            `<span class="status-text ${status.tone}"><span class="dot"></span>${escapeHtml(status.label)}</span>`,
        ) +
            rowHtml(
                'SMTP port',
                'Point your apps at 127.0.0.1 on this port.',
                `<form class="inline-form" id="smtp-port-form">
                     <input type="text" inputmode="numeric" class="input input-port" id="smtp-port" value="${escapeHtml(state.smtp?.port ?? '')}" spellcheck="false">
                     <button class="button" type="submit">Apply</button>
                 </form>`,
            ) +
            `<div class="settings-row settings-row-stack">
                 <div class="settings-label">Laravel <code>.env</code></div>
                 ${envBlock(mailEnvLines())}
             </div>`,
        'settings-mail',
    );
}

function renderSettings() {
    const view = settingsState.view;
    const root = $('#settings');
    if (!view || !root) return;
    const preferences = view.preferences;
    const options = (values) => values.map((value) => ({ value, label: value }));

    root.innerHTML =
        sectionHtml(
            'General',
            rowHtml('Appearance', '', segmentedHtml('appearance', preferences.appearance, Settings.appearances)) +
                rowHtml('Open at login', 'Start Vixen in the menu bar when you log in, so mail and services are always ready.', toggleHtml('open_at_login', view.open_at_login)),
        ) +
        sectionHtml(
            'Agents',
            rowHtml('Model', 'Default uses whatever Claude Code is set to.', segmentedHtml('model', preferences.model, Settings.models)) +
                rowHtml('Permissions', escapeHtml(Settings.permissionHelp(preferences.permission_mode)), segmentedHtml('permission_mode', preferences.permission_mode, Settings.permissionModes)) +
                `<div class="settings-row settings-row-stack">
                     <div class="settings-text">
                         <div class="settings-label">Your instructions <span class="saved-hint" id="instructions-saved" hidden>Saved</span></div>
                         <div class="settings-help">Added to every agent's system prompt, on top of the project's CLAUDE.md.</div>
                     </div>
                     <textarea class="input settings-textarea" id="settings-instructions" rows="4" spellcheck="false" placeholder="For example: run the affected tests before you finish, and keep commits small.">${escapeHtml(preferences.instructions)}</textarea>
                 </div>` +
                rowHtml('Editor', 'Used by “Open in editor”.', dropdownHtml('editor', preferences.editor, options(view.editors))) +
                rowHtml('Terminal', 'Used by “Open in Terminal”.', dropdownHtml('terminal', preferences.terminal, options(view.terminals))) +
                rowHtml(
                    'Claude Code',
                    'Found through your login shell.',
                    `<span class="mono settings-path" id="claude-path" title="${escapeHtml(view.claude_path ?? '')}">${escapeHtml(view.claude_path ?? 'Looking…')}</span>`,
                ),
        ) +
        sectionHtml(
            'Notifications',
            rowHtml('Banners', 'Show a macOS notification when an agent needs you or finishes while Vixen is in the background.', toggleHtml('banners', preferences.banners)) +
                rowHtml(
                    'Sound',
                    '',
                    `<div class="control-group">
                         <button class="icon-button" data-action="preview-sound" title="Play" ${preferences.sound ? '' : 'disabled'}>${settingsIcons.play}</button>
                         ${dropdownHtml('sound', preferences.sound, view.sounds.map((sound) => ({ value: sound, label: Settings.soundLabel(sound) })))}
                     </div>`,
                ) +
                rowHtml('New mail', 'Also notify when a mail is caught.', toggleHtml('mail_notifications', preferences.mail_notifications)),
        ) +
        mailSectionHtml() +
        sectionHtml(
            'Storage',
            rowHtml('Worktrees', `<span class="mono">${escapeHtml(view.worktree_root)}</span>`, `<button class="button" data-reveal="worktrees">${settingsIcons.folder} Show</button>`) +
                rowHtml('App data', `<span class="mono">${escapeHtml(view.data_dir)}</span>`, `<button class="button" data-reveal="data">${settingsIcons.folder} Show</button>`),
        ) +
        `<p class="settings-footnote">Vixen ${escapeHtml(view.version)} · Closing the window keeps Vixen running in the menu bar. Quit it from there to stop every service.</p>`;
}

/** The SMTP status changed: refresh only the mail section, so nothing else loses focus. */
function renderSettingsMail() {
    const section = $('#settings-mail');
    if (section) section.outerHTML = mailSectionHtml();
}

// ---- Saving -----------------------------------------------------------------------

async function savePreference(key, value) {
    const previous = settingsState.view.preferences;
    if (previous[key] === value) return;
    settingsState.view.preferences = Settings.withPreference(previous, key, value);
    renderSettings();
    try {
        await call('save_preferences', { preferences: settingsState.view.preferences });
    } catch {
        settingsState.view.preferences = previous;
        renderSettings();
    }
}

async function setOpenAtLogin(enabled) {
    settingsState.view.open_at_login = enabled;
    renderSettings();
    try {
        await call('set_open_at_login', { enabled });
    } catch {
        settingsState.view.open_at_login = !enabled;
        renderSettings();
    }
}

function saveInstructionsSoon(text) {
    clearTimeout(settingsState.instructionsTimer);
    settingsState.instructionsTimer = setTimeout(async () => {
        settingsState.view.preferences = Settings.withPreference(settingsState.view.preferences, 'instructions', text);
        await call('save_preferences', { preferences: settingsState.view.preferences }).catch(() => {});
        const hint = $('#instructions-saved');
        if (hint) {
            hint.hidden = false;
            setTimeout(() => (hint.hidden = true), 1400);
        }
    }, 600);
}

async function applySmtpPort() {
    const port = Settings.parsePort($('#smtp-port').value);
    if (port == null) {
        toast('Use a port between 1024 and 65535', 'error');
        return;
    }
    const status = await call('set_smtp_port', { port });
    state.smtp = status;
    renderSmtp();
    toast(status.running ? `Catching mail on port ${status.port}` : status.error, status.running ? 'success' : 'error');
}

// ---- Events -----------------------------------------------------------------------

function bindSettingsEvents() {
    const root = $('#settings');

    root.addEventListener('click', (event) => {
        const button = event.target.closest('button');
        if (!button || button.disabled) return;

        if (button.dataset.dropdown) {
            settingsState.openMenu = settingsState.openMenu === button.dataset.dropdown ? null : button.dataset.dropdown;
            renderSettings();
            root.querySelector('.dropdown.open .dropdown-option.selected')?.scrollIntoView({ block: 'nearest' });
            return;
        }
        if (button.dataset.pref) {
            settingsState.openMenu = null;
            savePreference(button.dataset.pref, button.dataset.value);
            return;
        }
        if (button.dataset.togglePref) {
            const key = button.dataset.togglePref;
            if (key === 'open_at_login') setOpenAtLogin(!settingsState.view.open_at_login);
            else savePreference(key, !settingsState.view.preferences[key]);
            return;
        }
        if (button.dataset.reveal) call('reveal_folder', { which: button.dataset.reveal });
        if (button.dataset.action === 'preview-sound') call('play_sound', { name: settingsState.view.preferences.sound });
    });

    root.addEventListener('submit', (event) => {
        event.preventDefault();
        if (event.target.id === 'smtp-port-form') applySmtpPort().catch(() => {});
    });

    root.addEventListener('input', (event) => {
        if (event.target.id === 'settings-instructions') saveInstructionsSoon(event.target.value);
    });

    // Close an open dropdown on a click elsewhere or Escape.
    document.addEventListener('click', (event) => {
        if (settingsState.openMenu && !event.target.closest('.dropdown')) {
            settingsState.openMenu = null;
            renderSettings();
        }
    });
    document.addEventListener('keydown', (event) => {
        if (event.key === 'Escape' && settingsState.openMenu) {
            settingsState.openMenu = null;
            renderSettings();
        }
    });

    // The Claude Code path is found in the background; refresh when the page is opened.
    document.querySelectorAll('.nav-item[data-view="settings"]').forEach((item) =>
        item.addEventListener('click', async () => {
            if (document.activeElement?.id === 'settings-instructions') return;
            settingsState.view = await invoke('get_settings');
            renderSettings();
        }),
    );
}

/** Claude Code is found in the background at launch; fill its path in once it's known. */
async function waitForClaudePath(attempt = 0) {
    if (settingsState.view.claude_path || attempt > 20) return;
    await new Promise((resolve) => setTimeout(resolve, 1000));
    const { claude_path } = await invoke('get_settings');
    if (!claude_path) return waitForClaudePath(attempt + 1);
    settingsState.view.claude_path = claude_path;
    const path = $('#claude-path');
    if (path) path.textContent = claude_path;
}

async function initSettings() {
    bindSettingsEvents();
    settingsState.view = await invoke('get_settings');
    renderSettings();
    waitForClaudePath();
}

initSettings();
