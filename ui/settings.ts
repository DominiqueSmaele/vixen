// The Settings page: a sub-navigation on the left, one section at a time on the right.
// Every change saves right away; only the SMTP port and API keys have a button.
// Uses the helpers app.ts defines ($, need, closest, call, toast, escapeHtml, state, showDialog,
// relativeTime, choiceMenuHtml, stackEnvHtml).

import { agentState } from './agents.ts';
import type { BrowserStatus } from './rust/BrowserStatus.ts';
import type { ClientStatus } from './rust/ClientStatus.ts';
import type { CliView } from './rust/CliView.ts';
import type { DictationLanguage } from './rust/DictationLanguage.ts';
import type { CodingToolView } from './rust/CodingToolView.ts';
import type { Kind } from './rust/Kind.ts';
import type { MailServerStatus } from './rust/MailServerStatus.ts';
import type { Model } from './rust/Model.ts';
import type { PhoneView } from './rust/PhoneView.ts';
import type { Preferences } from './rust/Preferences.ts';
import type { Provider } from './rust/Provider.ts';
import type { ProvidersView } from './rust/ProvidersView.ts';
import type { SearchService } from './rust/SearchService.ts';
import type { SettingsView } from './rust/SettingsView.ts';
import type { Template } from './rust/Template.ts';
import type { AgentView } from './rust/AgentView.ts';
import type { ScheduleView } from './rust/ScheduleView.ts';
import type { TriggerView } from './rust/TriggerView.ts';
import { draftSchedule } from './schedules-logic.ts';
import { bindScheduleDialog, editSchedule, inputOf, schedulesHtml } from './schedules.ts';
import { draftTrigger } from './triggers-logic.ts';
import { bindTriggerDialog, editTrigger, triggerInputOf, triggersHtml } from './triggers.ts';
import type { TaskSize } from './rust/TaskSize.ts';
import type { CleanUp } from './rust/CleanUp.ts';
import type { CleanUpPreview } from './rust/CleanUpPreview.ts';
import { Archive } from './archive-logic.ts';
import { sizeText } from './database-logic.ts';
import type { KindInfo } from './settings-logic.ts';
import { bindSettingsSearch, closeSettingsSearch, searchFieldHtml, settingsRedrawn } from './settings-search.ts';
import { openSetup } from './setup.ts';
import type { SavedShortcuts } from './shortcuts-logic.ts';
import { showShortcuts, takeShortcuts } from './shortcuts.ts';
import {
    $,
    call,
    choiceMenuHtml,
    closest,
    need,
    copyText,
    escapeHtml,
    invoke,
    listen,
    redrawKeepingTyped,
    relativeTime,
    renderSmtp,
    setView,
    showDialog,
    stackEnvHtml,
    state,
    takeMailsKept,
    toast,
} from './app.ts';
import { ContextMenu } from './context-menu.ts';
import * as Look from './look-logic.ts';
import { applyLook } from './look.ts';
import { sendKeys, sendWithFrom, sendWithHelp } from './sending-logic.ts';
import { takeSendWith } from './sending.ts';
import * as Settings from './settings-logic.ts';
import * as Limits from './spending-limit-logic.ts';
import { checkResult } from './updates-logic.ts';
import { refreshUpdateStatus, restartToUpdate, updateState } from './updates.ts';
import { claudeAccountsHtml, refreshSignIns } from './claude-accounts.ts';
import { localHttpsSectionHtml, refreshLocalHttps } from './local-https.ts';
import { projectAppsSectionHtml, refreshProjectApps } from './project-apps.ts';
import { takeWebhooksKept, webhooksSectionHtml } from './webhooks.ts';

type SettingsState = {
    view: SettingsView | null;
    section: string;
    openMenu: string | null;
    instructionsTimer: number | undefined;
    openProvider: string | null;
    modelQuery: Record<string, string>;
    modelFilter: Record<string, string>;
    expandedGroups: Set<string>;
    refreshing: string | null;
    saving: Promise<void>;
    entering: { section: boolean; provider: string | null };
    updateCheck: { checking: boolean; result: string };
    sizes: TaskSize[] | null;
    measuring: boolean;
    cleaningUp: boolean;
    askingAge: boolean;
    /** Counting what keeping fewer mails or webhooks deletes, or asking whether to. */
    askingKept: boolean;
    cleanUpPreview: CleanUpPreview | null;
    /** What macOS can dictate in; empty until it has said. */
    dictationLanguages: DictationLanguage[];
    /** The fonts on this Mac that suit code; empty until they are known. */
    codeFonts: string[];
    /** The spending limit the user types an amount of their own for. */
    customLimit: Limits.LimitKey | null;
};

/** A choice in a dropdown or segmented control. One the user once typed, `own`, is left out of the search. */
type Option = { value: string; label: string; own?: boolean };

const settingsState: SettingsState = {
    view: null,
    section: Settings.sectionOrDefault(localStorage.getItem('vixen.settings.section')),
    openMenu: null,
    instructionsTimer: undefined,
    /** The provider card that is open. */
    openProvider: null,
    /** Per provider: the model search text and the All/On filter. */
    modelQuery: {},
    modelFilter: {},
    /** `${providerId}:${base}` of model groups showing their versions. */
    expandedGroups: new Set(),
    /** The provider whose models are being listed. */
    refreshing: null,
    /** Provider saves go out one at a time, in order. */
    saving: Promise.resolve(),
    /** Fade in on the next draw only: a section was switched to, or a provider card opened. */
    entering: { section: true, provider: null },
    /** Check Now: running, and what it found last. */
    updateCheck: { checking: false, result: '' },
    /** What each task takes on disk, once measured for Storage. */
    sizes: null,
    measuring: false,
    cleaningUp: false,
    /** Counting what a newly picked age deletes, or asking whether to. */
    askingAge: false,
    askingKept: false,
    /** What Vixen deletes by itself, and which old tasks it keeps; null while it never does. */
    cleanUpPreview: null,
    dictationLanguages: [],
    codeFonts: [],
    customLimit: null,
};

const MAX_MODEL_GROUPS = 150;

/** Whether a section is being drawn whole for the search to read: every menu and provider card open. */
let drawingWhole = false;

/** Whether the menu `key` is drawn open. */
const menuOpen = (key: string) => drawingWhole || settingsState.openMenu === key;

/** The settings, for code that runs once they're loaded: event handlers and saves. */
function loaded(): SettingsView {
    if (!settingsState.view) throw new Error('The settings are still loading. Try again in a moment.');
    return settingsState.view;
}

/** The editor and terminal the user picked; empty until the settings are loaded. */
export function chosenApps(): { editor?: string; terminal?: string } {
    const { editor, terminal } = settingsState.view?.preferences ?? {};
    return { editor, terminal };
}

const settingsIcons = {
    chevron: '<svg viewBox="0 0 24 24"><path d="m7 10 5 5 5-5"/></svg>',
    chevronRight: '<svg viewBox="0 0 24 24"><path d="m9 6 6 6-6 6"/></svg>',
    check: '<svg viewBox="0 0 24 24"><path d="m5 12 5 5L20 7"/></svg>',
    play: '<svg viewBox="0 0 24 24"><path d="M8 5v14l11-7Z"/></svg>',
    folder: '<svg viewBox="0 0 24 24"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/></svg>',
    plus: '<svg viewBox="0 0 24 24"><path d="M12 5v14M5 12h14"/></svg>',
    refresh: '<svg viewBox="0 0 24 24"><path d="M20 11a8 8 0 0 0-14.3-4.9L4 8"/><path d="M4 4v4h4"/><path d="M4 13a8 8 0 0 0 14.3 4.9L20 16"/><path d="M20 20v-4h-4"/></svg>',
    trash: '<svg viewBox="0 0 24 24"><path d="M4 7h16M10 11v6M14 11v6M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12M9 7V4h6v3"/></svg>',
    external: '<svg viewBox="0 0 24 24"><path d="M14 4h6v6M20 4l-9 9"/><path d="M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5"/></svg>',
    search: '<svg viewBox="0 0 24 24"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg>',
    sections: {
        look: '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="8.5"/><path d="M12 3.5v17M12 7h6.9M12 12h8.5M12 17h6.9"/></svg>',
        general: '<svg viewBox="0 0 24 24"><path d="M4 7h10M18 7h2M4 17h4M12 17h8"/><circle cx="16" cy="7" r="2"/><circle cx="10" cy="17" r="2"/></svg>',
        agents: '<svg viewBox="0 0 24 24"><path d="M12 3v3"/><rect x="4" y="7" width="16" height="13" rx="4"/><circle cx="9.5" cy="13.5" r="1.2"/><circle cx="14.5" cy="13.5" r="1.2"/></svg>',
        apps: '<svg viewBox="0 0 24 24"><rect x="3.5" y="5" width="17" height="14" rx="3"/><path d="M3.5 9.5h17M6.8 7.3h.01M9.3 7.3h.01"/></svg>',
        git: '<svg viewBox="0 0 24 24"><circle cx="7" cy="6" r="2.2"/><circle cx="7" cy="18" r="2.2"/><circle cx="17" cy="8" r="2.2"/><path d="M7 8.2v7.6M17 10.2c0 3.8-5 3-9.2 5.8"/></svg>',
        schedules: '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/></svg>',
        providers:
            '<svg viewBox="0 0 24 24"><path d="M12 3l1.9 4.6L18.5 9.5 13.9 11.4 12 16l-1.9-4.6L5.5 9.5l4.6-1.9Z"/><path d="M18.5 15.5l.8 1.9 1.9.8-1.9.8-.8 1.9-.8-1.9-1.9-.8 1.9-.8Z"/></svg>',
        notifications: '<svg viewBox="0 0 24 24"><path d="M6 16V11a6 6 0 1 1 12 0v5l1.5 2h-15Z"/><path d="M10 20a2 2 0 0 0 4 0"/></svg>',
        mail: '<svg viewBox="0 0 24 24"><rect x="3" y="5" width="18" height="14" rx="3"/><path d="m4 7 8 6 8-6"/></svg>',
        tools: '<svg viewBox="0 0 24 24"><path d="M14.7 6.3a4 4 0 0 0-5.4 5.2L4 16.8V20h3.2l5.3-5.3a4 4 0 0 0 5.2-5.4l-2.5 2.5-2.3-.6-.6-2.3Z"/></svg>',
        webhooks:
            '<svg viewBox="0 0 24 24"><path d="M9 17a3 3 0 1 1-4.5-2.6L8 8.5"/><path d="M15 17h-6"/><path d="M12 4.5a3 3 0 1 1 3.4 4.8L19 15.5"/><circle cx="18" cy="17" r="3"/></svg>',
        storage:
            '<svg viewBox="0 0 24 24"><rect x="3" y="4" width="18" height="7" rx="2"/><rect x="3" y="13" width="18" height="7" rx="2"/><path d="M7 7.5h.01M7 16.5h.01"/></svg>',
    },
};

const providerColors: Record<string, string> = {
    claude_code: '#c96442',
    anthropic: '#d97757',
    openai: '#10a37f',
    codex: '#10a37f',
    gemini_cli: '#4285f4',
    google: '#4285f4',
    mistral: '#fa520f',
    xai: '#6b6b76',
    deepseek: '#4d6bfe',
    moonshot: '#16191e',
    groq: '#f55036',
    openrouter: '#6566f1',
    ollama: '#3b3b44',
    custom_anthropic: '#9333ea',
    custom_openai: '#0d9488',
};

// ---- Controls ---------------------------------------------------------------------

function segmentedHtml(key: string, value: string, options: Option[]): string {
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

/** A text size with − and + beside it, and a way back once it isn't the default. */
function sizeHtml(key: Look.SizeKey, saved: number | undefined, label: string): string {
    const size = Look.clampSize(key, saved);
    const { min, max, standard } = Look.SIZES[key];
    const step = (direction: number, sign: string, name: string, end: boolean) =>
        `<button type="button" data-size="${key}" data-step="${direction}" aria-label="${name} ${escapeHtml(label)}" title="${name}" ${end ? 'disabled' : ''}>${sign}</button>`;
    return `
        <div class="control-group">
            ${size === standard ? '' : `<button type="button" class="link-button" data-size="${key}" data-step="0">Reset</button>`}
            <div class="stepper">
                ${step(-1, '−', 'Smaller', size <= min)}
                <span class="stepper-value" aria-live="polite">${size} px</span>
                ${step(1, '+', 'Larger', size >= max)}
            </div>
        </div>`;
}

function toggleHtml(key: string, checked: boolean, extra = ''): string {
    return `<button class="toggle ${checked ? 'on' : ''}" role="switch" aria-checked="${checked}" data-toggle-pref="${key}" ${extra}><span></span></button>`;
}

function dropdownHtml(key: string, value: string, options: Option[]): string {
    const current = options.find((option) => option.value === value) ?? { label: value };
    const open = menuOpen(key);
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
                                        <span ${option.own ? 'data-unsearched' : ''}>${escapeHtml(option.label)}</span>${option.value === value ? settingsIcons.check : ''}
                                    </button>`,
                               )
                               .join('')}
                       </div>`
                    : ''
            }
        </div>`;
}

/** A spending limit for all agents: a menu of amounts, or a field for the user's own once they pick Custom. */
function limitHtml(key: Limits.LimitKey, value: string): string {
    if (settingsState.customLimit !== key || drawingWhole) return dropdownHtml(key, value, Limits.limitOptions(key, value));
    const label = key === 'daily_limit' ? 'Daily limit' : 'Weekly limit';
    return `
        <form class="inline-form" data-limit-form="${key}">
            <input type="text" class="input input-port" id="custom-limit-${key}" name="amount" inputmode="decimal" aria-label="${label} in dollars" value="${escapeHtml(value)}" placeholder="$25" autocomplete="off" spellcheck="false">
            <button class="button" type="submit">Save</button>
            <button class="link-button" type="button" data-cancel-limit>Cancel</button>
        </form>`;
}

/** What a row can have besides its text and control. */
type RowExtra = {
    className?: string;
    /** Other words people search for it with, such as "dark mode" for Theme. */
    words?: string;
    /** What it's known by when its label changes, such as with a version. */
    key?: string;
};

/** A setting. The search finds it by its label, its help, its choices and its extra words. */
function rowHtml(label: string, help: string, control: string, { className = '', words = '', key = '' }: RowExtra = {}): string {
    return `
        <div class="settings-row ${className}" ${key ? `data-row="${escapeHtml(key)}"` : ''} ${words ? `data-words="${escapeHtml(words)}"` : ''}>
            <div class="settings-text">
                <div class="settings-label">${label}</div>
                ${help ? `<div class="settings-help">${help}</div>` : ''}
            </div>
            <div class="settings-control">${control}</div>
        </div>`;
}

/** Help that shows something of the user's own, such as an address or a prompt: the search leaves it out. */
const ownHelpHtml = (help: string) => `<span data-unsearched>${escapeHtml(help)}</span>`;

/** Hides a group's title that repeats its section's. It stays in the page, as what the search reads. */
const titleClass = (title: string) => (Settings.sections.some((section) => section.label === title) ? 'class="repeated"' : '');

/** A group of settings under its title, which isn't said again when the page's own title says it. */
function sectionHtml(title: string, rows: string, id = '', intro = ''): string {
    return `
        <section class="settings-section" ${id ? `id="${id}"` : ''}>
            <h2 ${titleClass(title)}>${title}</h2>
            ${intro ? `<p class="settings-intro">${intro}</p>` : ''}
            <div class="settings-card">${rows}</div>
        </section>`;
}

// ---- Sections ---------------------------------------------------------------------

/** The running version, with Check Now, the download of a newer one, or Restart to Update once it has downloaded. */
function versionRowHtml(view: SettingsView): string {
    const label = `Vixen ${escapeHtml(view.version)}`;
    const extra = { key: 'version', words: 'version update upgrade' };
    const status = updateState.status;
    if (status && !status.supported) return rowHtml(label, 'This development build doesn’t update itself.', '', extra);
    if (status?.ready) {
        return rowHtml(
            label,
            `Vixen ${escapeHtml(status.ready.version)} is ready.`,
            `<button class="button button-primary" type="button" data-settings-restart ${updateState.restarting ? 'disabled' : ''}>Restart to Update</button>`,
            extra,
        );
    }
    if (status?.downloading) {
        return rowHtml(label, `Downloading Vixen ${escapeHtml(status.downloading)}…`, '<button class="button" type="button" disabled>Downloading…</button>', extra);
    }
    const { checking, result } = settingsState.updateCheck;
    return rowHtml(
        label,
        escapeHtml(result),
        `<button class="button" type="button" data-check-updates ${checking ? 'disabled' : ''}>${checking ? 'Checking…' : 'Check Now'}</button>`,
        extra,
    );
}

/** Each installed coding CLI's version and how its last update went, with Update Now. */
function codingToolsHtml(view: SettingsView): string {
    return Settings.codingToolRows(view.coding_tools, view.preferences.update_coding_tools ?? true)
        .map((row) =>
            rowHtml(
                escapeHtml(row.label),
                escapeHtml(row.help),
                row.button
                    ? `<button class="button" type="button" data-update-tool="${escapeHtml(row.program)}" ${row.button.disabled ? 'disabled' : ''}>${escapeHtml(row.button.label)}</button>`
                    : '',
                { className: row.failed ? 'settings-row-failed' : '', key: `tool:${row.program}` },
            ),
        )
        .join('');
}

/** Text sizes, the code font, how changes are drawn and which tool calls show. */
/** How Vixen looks: its colours and text, then what it shows of code and conversations. */
function lookSectionHtml({ preferences }: SettingsView): string {
    const text =
        rowHtml('Theme', '', segmentedHtml('appearance', preferences.appearance, Settings.appearances), { words: 'appearance dark mode light mode night' }) +
        rowHtml('Interface text', '', sizeHtml('interface_size', preferences.interface_size, 'interface text'), { words: 'font size zoom bigger smaller' }) +
        rowHtml('Code text', 'Changes, code blocks and files.', sizeHtml('code_size', preferences.code_size, 'code text'), { words: 'font size zoom bigger smaller' }) +
        rowHtml('Terminal text', '', sizeHtml('terminal_size', preferences.terminal_size, 'terminal text'), { words: 'font size zoom bigger smaller' }) +
        rowHtml(
            'Code font',
            'For code and the terminal.',
            dropdownHtml('code_font', preferences.code_font ?? '', Look.codeFonts(settingsState.codeFonts, preferences.code_font ?? '')),
            { words: 'monospace typeface family' },
        );
    const shown =
        rowHtml('Changes', 'Side by side needs a wide window.', segmentedHtml('diff_layout', preferences.diff_layout ?? 'stacked', Look.diffLayouts), {
            words: 'diff layout split unified',
        }) +
        rowHtml('Colours of changes', '', segmentedHtml('diff_colors', preferences.diff_colors ?? 'red_green', Look.diffColors), {
            words: 'diff colors color blind colour-blind',
        }) +
        rowHtml('Hide whitespace changes', 'Vixen says how many are hidden.', toggleHtml('diff_hide_whitespace', preferences.diff_hide_whitespace ?? false), {
            words: 'diff spaces indentation',
        }) +
        rowHtml('Tool calls', 'Questions and plans in conversations always show.', segmentedHtml('tool_calls', preferences.tool_calls ?? 'all', Look.toolCalls), {
            words: 'transcript commands output',
        });
    return sectionHtml('Theme and text', text) + sectionHtml('Code and conversations', shown);
}

function dictationRowsHtml(preferences: Preferences): string {
    const on = preferences.dictation ?? true;
    const language = preferences.dictation_language ?? '';
    const words = 'microphone voice speech speak talk transcribe';
    return (
        rowHtml('Dictate messages', 'What you say stays on this Mac.', toggleHtml('dictation', on), { words }) +
        (on
            ? rowHtml('Language', '', dropdownHtml('dictation_language', language, Settings.dictationLanguages(settingsState.dictationLanguages, language)), {
                  key: 'dictation-language',
                  words,
              })
            : '')
    );
}

function generalSectionHtml(view: SettingsView): string {
    const options = (values: string[]): Option[] => values.map((value) => ({ value, label: value }));
    return (
        sectionHtml(
            'General',
            rowHtml(
                'Terminal position',
                'Where the built-in terminal opens in a task.',
                segmentedHtml('terminal_position', view.preferences.terminal_position ?? 'side', Settings.terminalPositions),
                { words: 'shell console panel' },
            ) +
                rowHtml('Open at login', 'Start Vixen in the menu bar.', toggleHtml('open_at_login', view.open_at_login), { words: 'startup launch boot autostart' }) +
                rowHtml('Plan limits in the menu bar', 'Claude and Codex, as last reported.', toggleHtml('usage_in_menu_bar', view.preferences.usage_in_menu_bar ?? true), {
                    words: 'usage plan session weekly percent tray',
                }) +
                rowHtml('Keyboard shortcuts', 'See them all, and change any.', '<button class="button" type="button" data-show-shortcuts>Change</button>', {
                    words: 'keybinding keybindings key bindings hotkey hotkeys',
                }) +
                rowHtml(
                    'Send messages with',
                    escapeHtml(sendWithHelp(sendWithFrom(view.preferences.send_with))),
                    segmentedHtml('send_with', sendWithFrom(view.preferences.send_with), sendKeys),
                    { words: 'return key new line newline submit command cmd' },
                ) +
                rowHtml('Setup', 'See what Vixen found on this Mac.', '<button class="button" type="button" data-open-setup>Open Setup</button>', {
                    words: 'onboarding welcome wizard install',
                }),
        ) +
        sectionHtml(
            'Apps',
            rowHtml('Editor', 'Used by “Open in editor”.', dropdownHtml('editor', view.preferences.editor, options(view.editors)), { words: 'ide code editor' }) +
                rowHtml('Terminal', 'Used by “Open in Terminal”.', dropdownHtml('terminal', view.preferences.terminal, options(view.terminals)), { words: 'shell console' }),
        ) +
        sectionHtml('Dictation', dictationRowsHtml(view.preferences)) +
        sectionHtml(
            'Updates',
            rowHtml('Check automatically', 'Download new versions in the background.', toggleHtml('check_for_updates', view.preferences.check_for_updates ?? true), {
                words: 'auto update upgrade',
            }) +
                versionRowHtml(view) +
                rowHtml(
                    'Keep coding tools up to date',
                    'Claude Code, Codex and Gemini, while no agent uses them.',
                    toggleHtml('update_coding_tools', view.preferences.update_coding_tools ?? true),
                    { words: 'auto update upgrade cli' },
                ) +
                codingToolsHtml(view),
        ) +
        sectionHtml(
            'Privacy',
            rowHtml('Error reports', 'Without code, prompts or keys.', toggleHtml('error_reports', view.preferences.error_reports ?? true), {
                words: 'crash telemetry sentry analytics',
            }),
        )
    );
}

function defaultModelHtml(view: SettingsView): string {
    const groups = Settings.modelChoices(view.providers, view.provider_kinds, view.clis);
    const value = Settings.choiceValue({ provider: view.preferences.provider, model: view.preferences.model });
    return choiceMenuHtml({
        toggle: 'dropdown-model',
        option: 'model-choice',
        value,
        label: Settings.choiceLabel(value, groups) ?? 'Claude Code default',
        groups,
        open: menuOpen('model'),
        className: 'dropdown-wide',
    });
}

function reviewerModelHtml(view: SettingsView): string {
    const groups = Settings.modelChoices(view.providers, view.provider_kinds, view.clis);
    const reviewer = view.preferences.reviewer;
    return choiceMenuHtml({
        toggle: 'dropdown-reviewer',
        option: 'reviewer-choice',
        value: Settings.reviewerValue(reviewer),
        label: Settings.reviewerLabel(reviewer, groups),
        groups: Settings.reviewerChoices(groups),
        open: menuOpen('reviewer'),
        className: 'dropdown-wide',
    });
}

/** Saved prompts to start agents with, each to change or remove, then one to add another. */
function templatesHtml(templates: Template[]): string {
    const words = 'saved prompts snippets templates';
    const rows = templates.map((template) =>
        rowHtml(
            escapeHtml(template.name),
            ownHelpHtml(Settings.templatePreview(template.text)),
            `<button class="button" type="button" data-edit-template="${escapeHtml(template.name)}" aria-label="${escapeHtml(`Edit “${template.name}”`)}">Edit</button>
             <button class="button" type="button" data-delete-template="${escapeHtml(template.name)}" aria-label="${escapeHtml(`Remove “${template.name}”`)}">Remove</button>`,
            { words, key: `template:${template.name}` },
        ),
    );
    const add = rowHtml(
        templates.length ? 'Another template' : 'Templates',
        'Prompts to start agents from, in the composer’s + menu.',
        '<button class="button" type="button" data-new-template>New Template</button>',
        { words, key: 'new-template' },
    );
    return rows.join('') + add;
}

/** Show the templates as saved now, here and in the composer. */
function takeTemplates(templates: Template[]): void {
    agentState.templates = templates;
    if (!settingsState.view) return;
    settingsState.view.templates = templates;
    redrawSettings();
}

/** Make a template, or change the one called `original`, in a dialog that asks again until it can be saved. */
async function editTemplate(original: string | null, typed: Template): Promise<void> {
    const asked = showDialog({
        title: original === null ? 'New template' : 'Edit template',
        body: `
            <div class="form-stack">
                <label class="field">
                    <span class="field-label">Name</span>
                    <input class="input" id="template-name" value="${escapeHtml(typed.name)}" placeholder="Upgrade dependencies">
                </label>
                <label class="field">
                    <span class="field-label">Prompt</span>
                    <textarea class="input" id="template-text" rows="8" placeholder="Update the dependencies, run the tests and fix what breaks.">${escapeHtml(typed.text)}</textarea>
                </label>
            </div>`,
        actions: [
            { label: 'Cancel', value: null },
            { label: original === null ? 'Add Template' : 'Save', value: 'save', className: 'button-primary' },
        ],
    });
    $('#template-name')?.focus();
    const result = await asked;
    if (!result) return;
    const template = { name: $<HTMLInputElement>('#template-name')?.value ?? '', text: $<HTMLTextAreaElement>('#template-text')?.value ?? '' };
    try {
        takeTemplates(await call<Template[]>('edit_template', { original, ...template }));
    } catch {
        // `call` said why, such as a name another template has: nothing typed is lost.
        await editTemplate(original, template);
    }
}

/** Show the schedules as saved now. */
function takeSchedules(schedules: ScheduleView[]): void {
    if (!settingsState.view) return;
    settingsState.view.schedules = schedules;
    // Only its own section: a schedule that ran on its own mustn't take the caret from a field.
    const section = $('#settings-schedules');
    if (section) section.outerHTML = schedulesSectionHtml(schedules);
    settingsRedrawn();
}

/** Schedules ran on their own: show when they ran and when they next start. */
async function refreshSchedules(): Promise<void> {
    if (settingsState.view) takeSchedules(await invoke<ScheduleView[]>('list_schedules'));
}

/** Show the triggers as saved now. */
function takeTriggers(triggers: TriggerView[]): void {
    if (!settingsState.view) return;
    settingsState.view.triggers = triggers;
    const section = $('#settings-triggers');
    if (section) section.outerHTML = triggersSectionHtml(triggers);
    settingsRedrawn();
}

function agentsSectionHtml(view: SettingsView): string {
    const preferences = view.preferences;
    const usable = view.providers.some((provider) => provider.id !== Settings.CLAUDE_CODE);
    return (
        sectionHtml(
            'Model',
            rowHtml(
                'Default model',
                usable
                    ? 'New agents start on this model.'
                    : `New agents start on this model. <button class="link-button" data-section-link="providers">Add a provider</button> for more.`,
                defaultModelHtml(view),
                { words: 'llm ai' },
            ) +
                rowHtml('Effort', escapeHtml(Settings.effortHelp(preferences.effort)), dropdownHtml('effort', preferences.effort, Settings.efforts), {
                    words: 'thinking reasoning',
                }) +
                rowHtml(
                    'Subagent model',
                    escapeHtml(Settings.subagentModelHelp(preferences.subagent_model ?? '')),
                    dropdownHtml('subagent_model', preferences.subagent_model ?? '', Settings.subagentModels),
                ) +
                rowHtml('Reviewer model', 'Another model may catch what the task’s own misses.', reviewerModelHtml(view), { words: 'code review' }),
        ) +
        sectionHtml(
            'Permissions',
            rowHtml(
                'Mode',
                escapeHtml(Settings.permissionHelp(preferences.permission_mode)),
                segmentedHtml('permission_mode', preferences.permission_mode, Settings.permissionModes),
                { words: 'permission approve approval yolo' },
            ) +
                rowHtml('Sandbox commands', 'On Vixen’s tools, commands can only write inside the worktree.', toggleHtml('sandbox', preferences.sandbox ?? true), {
                    words: 'security isolation',
                }) +
                rowHtml(
                    'Claude Code’s tools',
                    escapeHtml(Settings.claudeCodeToolsHelp(preferences.claude_code_tools)),
                    segmentedHtml('claude_code_tools', preferences.claude_code_tools ?? 'vixen', Settings.claudeCodeTools),
                ),
        ) +
        sectionHtml(
            'Starting tasks',
            rowHtml(
                'Worktrees when needed',
                'Set up a worktree only once an agent changes something.',
                toggleHtml('worktree_when_needed', preferences.worktree_when_needed ?? true),
            ) +
                rowHtml(
                    'Pull before starting',
                    'When your base branch is behind, new tasks and merges pull it first.',
                    toggleHtml('pull_base_branch', preferences.pull_base_branch ?? true),
                ) +
                rowHtml(
                    'Auto-start dev servers',
                    'When a task’s worktree is ready, and when you open it.',
                    toggleHtml('auto_start_dev_servers', preferences.auto_start_dev_servers ?? false),
                    { words: 'preview run app automatically' },
                ) +
                rowHtml('Split big requests', 'Agents suggest one task per feature you ask for.', toggleHtml('split_requests', preferences.split_requests ?? true)),
        ) +
        sectionHtml(
            'While tasks work',
            rowHtml('Code map', 'Agents look up your code instead of reading whole files.', toggleHtml('code_map', preferences.code_map ?? true), { words: 'index codebase' }) +
                rowHtml('Runtime context', 'You and your agents see what apps do on each request.', toggleHtml('runtime_context', preferences.runtime_context ?? false)) +
                rowHtml('Tell agents about conflicts', 'When another task changes the same lines.', toggleHtml('tell_conflicts', preferences.tell_conflicts ?? true), {
                    words: 'merge conflict overlap',
                }) +
                rowHtml(
                    'Offer to save corrections',
                    'When one sounds like a rule for the whole project.',
                    toggleHtml('offer_instructions', preferences.offer_instructions ?? true),
                    {
                        words: 'memory remember project instructions learn',
                    },
                ) +
                rowHtml(
                    'Keep the Mac awake',
                    'Also while waiting for the Claude limit. A closed lid on battery still sleeps.',
                    toggleHtml('keep_awake', preferences.keep_awake ?? true),
                    { words: 'sleep caffeinate' },
                ),
        ) +
        sectionHtml(
            'Limits',
            rowHtml('Agents at once', escapeHtml(Settings.maxAgentsHelp(preferences.max_agents)), dropdownHtml('max_agents', preferences.max_agents ?? '', Settings.maxAgents), {
                words: 'parallel concurrent maximum queue limit',
            }) +
                rowHtml(
                    'Spending limit',
                    escapeHtml(Settings.agentBudgetHelp(preferences.agent_budget)),
                    dropdownHtml('agent_budget', preferences.agent_budget ?? '', Settings.agentBudgets(preferences.agent_budget ?? '')),
                    { words: 'budget cost money price amount' },
                ) +
                rowHtml('Daily limit', 'Stops all agents until midnight, then they go on by themselves.', limitHtml('daily_limit', preferences.daily_limit ?? ''), {
                    words: 'spending budget cost money price total all agents day',
                }) +
                rowHtml('Weekly limit', 'Last 7 days. Claude plans count at API prices, Codex and Gemini not at all.', limitHtml('weekly_limit', preferences.weekly_limit ?? ''), {
                    words: 'spending budget cost money price total all agents week',
                }) +
                rowHtml('Checks at once', 'The rest wait. They share the Mac’s cores.', dropdownHtml('checks_at_once', preferences.checks_at_once ?? '2', Settings.checksAtOnce), {
                    words: 'parallel concurrent maximum tests cpu queue limit',
                }) +
                rowHtml(
                    'Time limit for scripts',
                    'Setup scripts and checks that take longer are stopped.',
                    dropdownHtml('script_timeout', preferences.script_timeout ?? '15', Settings.scriptTimeouts),
                    { words: 'timeout minutes tests maximum' },
                ) +
                rowHtml(
                    'Summarize long chats at',
                    'Smaller models do so sooner. Gemini decides itself.',
                    dropdownHtml('compact_at', preferences.compact_at ?? '400000', Settings.compactAt),
                    { words: 'compact context window summary' },
                ) +
                rowHtml(
                    'Go on after the Claude limit',
                    'Stopped and queued tasks continue once it resets.',
                    toggleHtml('continue_after_limit', preferences.continue_after_limit ?? true),
                    { words: 'resume rate usage' },
                ),
        ) +
        sectionHtml(
            'When tasks finish',
            rowHtml('Review rounds', 'After this many, the merge is left to you.', dropdownHtml('review_rounds', preferences.review_rounds ?? '3', Settings.reviewRounds), {
                words: 'code review merge when ready maximum reviewer',
            }) +
                rowHtml(
                    'Keep tasks merged in Vixen',
                    'In the archive, with their conversation. Otherwise they’re deleted.',
                    toggleHtml('archive_merged', preferences.archive_merged ?? true),
                ) +
                rowHtml(
                    'Auto-archive tasks merged on GitHub',
                    'Once idle. Needs “GitHub pull requests” switched on.',
                    toggleHtml('archive_merged_on_github', preferences.archive_merged_on_github ?? false),
                ),
        ) +
        sectionHtml(
            'Instructions',
            `<div class="settings-row settings-row-stack" data-words="prompt rules custom claude.md agents.md">
                 <div class="settings-text">
                     <div class="settings-label">Your instructions <span class="saved-hint" data-unsearched id="instructions-saved" hidden>Saved</span></div>
                     <div class="settings-help">Added to every agent’s instructions.</div>
                 </div>
                 <textarea class="input settings-textarea" id="settings-instructions" rows="4" spellcheck="false" placeholder="For example: run the affected tests before you finish, and keep commits small.">${escapeHtml(preferences.instructions)}</textarea>
             </div>`,
        ) +
        sectionHtml('Templates', templatesHtml(view.templates ?? []))
    );
}

/** How commits and pull requests are written, how pull requests merge, and what branches are called. */
function gitSectionHtml({ preferences }: SettingsView): string {
    const style = preferences.writing_style ?? 'repository';
    const method = preferences.merge_method ?? 'automatic';
    const prefix = preferences.branch_prefix ?? 'vixen/';
    const instructions = `
        <div class="settings-row settings-row-stack">
            <div class="settings-text">
                <div class="settings-label">Writing instructions <span class="saved-hint" data-unsearched id="writing-instructions-saved" hidden>Saved</span></div>
                <div class="settings-help">Up to ${Settings.MAX_WRITING_INSTRUCTIONS.toLocaleString('en-US')} characters.</div>
            </div>
            <textarea class="input settings-textarea" id="settings-writing-instructions" aria-label="Writing instructions" rows="4" maxlength="${Settings.MAX_WRITING_INSTRUCTIONS}" spellcheck="false" placeholder="For example: start with the ticket number, and keep the body to one sentence.">${escapeHtml(preferences.writing_instructions ?? '')}</textarea>
        </div>`;
    return (
        sectionHtml(
            'Commits and pull requests',
            rowHtml('Writing style', escapeHtml(Settings.writingStyleHelp(style)), dropdownHtml('writing_style', style, Settings.writingStyles), {
                words: 'commit message pull request title description pr',
            }) +
                (style === 'own' ? instructions : '') +
                rowHtml(
                    'Follow the pull request template',
                    'When the repository has one.',
                    toggleHtml('follow_pull_request_template', preferences.follow_pull_request_template ?? true),
                    { words: 'pr' },
                ) +
                rowHtml('Merge pull requests', escapeHtml(Settings.mergeMethodHelp(method)), dropdownHtml('merge_method', method, Settings.mergeMethods), {
                    words: 'pr merge method',
                }),
            'settings-git',
        ) +
        sectionHtml(
            'Branches',
            rowHtml(
                'Branch prefix',
                `New tasks get branches such as <span class="mono">${escapeHtml(Settings.exampleBranch(prefix))}</span>.`,
                `<form class="inline-form" id="branch-prefix-form">
                     <input type="text" class="input input-key" id="branch-prefix" name="prefix" aria-label="Branch prefix" value="${escapeHtml(prefix)}" placeholder="No prefix" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false">
                     <button class="button" type="submit">Save</button>
                 </form>`,
                { words: 'branch name' },
            ),
            'settings-branches',
        )
    );
}

/** Tasks that start on their own, each with its switch, and one to add another. */
function schedulesSectionHtml(schedules: ScheduleView[]): string {
    return sectionHtml('At set times', schedulesHtml(schedules, agentState.projects), 'settings-schedules');
}

/** Tasks that start when something happens, each with its switch, and one to add another. */
function triggersSectionHtml(triggers: TriggerView[]): string {
    return sectionHtml('When something happens', triggersHtml(triggers, agentState.projects), 'settings-triggers');
}

/** What agents work with besides their model: the web, a browser, other coding CLIs and services. */
function toolsSectionHtml(view: SettingsView): string {
    return (
        sectionHtml('Agent tools', webSearchRowsHtml(view) + browserRowHtml(view.browser)) +
        sectionHtml(
            'Coding CLIs',
            rowHtml(
                'Claude Code',
                'Found through your login shell.',
                `<span class="mono settings-path" id="claude-path" title="${escapeHtml(view.claude_path ?? '')}">${escapeHtml(view.claude_path ?? 'Looking…')}</span>`,
                { words: 'path installed' },
            ) + (view.clis ?? []).map(cliRowHtml).join(''),
        ) +
        sectionHtml(
            'Integrations',
            rowHtml(
                'Use Vixen in your coding agents (MCP)',
                escapeHtml(Settings.codingAgentsHelp(view.preferences.coding_agents_mcp, view.coding_agents)),
                toggleHtml('coding_agents_mcp', view.preferences.coding_agents_mcp),
                { words: 'server integration claude code codex cursor' },
            ) +
                rowHtml(
                    'GitHub pull requests',
                    'Tell agents about failed checks and review comments.',
                    toggleHtml('watch_pull_requests', view.preferences.watch_pull_requests ?? true),
                    { words: 'pr ci watch' },
                ) +
                rowHtml(
                    'Linear',
                    view.linear_key_hint ? `Key ends in <span class="mono">${escapeHtml(view.linear_key_hint)}</span>.` : 'Add an API key to start tasks from Linear issues.',
                    `<form class="inline-form" data-linear-key-form>
                     <input type="password" class="input input-key" name="key" placeholder="${view.linear_key_hint ? 'Replace key' : 'Paste key'}" autocomplete="off" spellcheck="false">
                     <button class="button" type="submit">Save</button>
                     ${view.linear_key_hint ? '<button class="button button-ghost" type="button" data-remove-linear-key>Remove</button>' : ''}
                 </form>`,
                    { words: 'api key issues tickets' },
                ) +
                rowHtml(
                    'Sentry',
                    view.sentry_token_hint
                        ? `Token ends in <span class="mono">${escapeHtml(view.sentry_token_hint)}</span>.`
                        : 'A token with <code>event:read</code>, for triggers on new errors.',
                    `<form class="inline-form" data-sentry-token-form>
                     <input type="password" class="input input-key" name="key" placeholder="${view.sentry_token_hint ? 'Replace token' : 'Paste token'}" autocomplete="off" spellcheck="false">
                     <button class="button" type="submit">Save</button>
                     ${view.sentry_token_hint ? '<button class="button button-ghost" type="button" data-remove-sentry-token>Remove</button>' : ''}
                 </form>`,
                    { words: 'api key errors' },
                ),
        )
    );
}

/** Another coding CLI agents can run in: where it is, or how to install it. */
function cliRowHtml(cli: CliView): string {
    return rowHtml(
        escapeHtml(cli.name),
        escapeHtml(cli.help),
        cli.path
            ? `<span class="mono settings-path" data-cli-path="${escapeHtml(cli.provider)}" title="${escapeHtml(cli.path)}">${escapeHtml(cli.path)}</span>`
            : `<span class="status-text off" data-cli-path="${escapeHtml(cli.provider)}"><span class="dot"></span>Not installed</span>`,
    );
}

function webSearchRowsHtml(view: SettingsView): string {
    const services: SearchService[] = view.search_services ?? [];
    const chosen = view.preferences.web_search;
    const service = services.find((candidate) => candidate.id === chosen);
    const row = rowHtml('Web search', escapeHtml(Settings.webSearchHelp(chosen, services)), dropdownHtml('web_search', chosen, Settings.webSearchOptions(services)), {
        words: 'internet google api key',
    });
    if (!service) return row;
    return (
        row +
        rowHtml(
            `${escapeHtml(service.name)} key`,
            service.key_hint
                ? `Key ends in <span class="mono">${escapeHtml(service.key_hint)}</span>.`
                : `<button class="link-button" data-open-url="${escapeHtml(service.key_url)}">Get a free key</button>.`,
            `<form class="inline-form" data-search-key-form="${escapeHtml(service.id)}">
                 <input type="password" class="input input-key" name="key" placeholder="${service.key_hint ? 'Replace key' : 'Paste key'}" autocomplete="off" spellcheck="false">
                 <button class="button" type="submit">Save</button>
                 ${service.key_hint ? `<button class="button button-ghost" type="button" data-remove-search-key="${escapeHtml(service.id)}">Remove</button>` : ''}
             </form>`,
            { words: 'api web search' },
        )
    );
}

function browserRowHtml(status: BrowserStatus): string {
    const action = Settings.browserAction(status);
    const button = action
        ? `<button class="button ${action.action === 'remove' ? 'button-ghost' : ''}" type="button" data-browser="${action.action}">${action.label}</button>`
        : '';
    // The row itself carries the id, so it keeps the line between it and its neighbours.
    return rowHtml('Browser', escapeHtml(Settings.browserHelp(status)), button, { words: 'chromium web' }).replace(
        '<div class="settings-row ',
        '<div id="browser-row" class="settings-row ',
    );
}

/** Redraw only the browser row, so a download's progress doesn't disturb typing elsewhere. */
function showBrowserStatus(status: BrowserStatus): void {
    if (!settingsState.view) return;
    settingsState.view.browser = status;
    const row = $('#browser-row');
    if (row) row.outerHTML = browserRowHtml(status);
    settingsRedrawn();
}

async function saveLinearKey(key: string): Promise<void> {
    loaded().linear_key_hint = await call<string>('set_linear_key', { key });
    redrawSettings();
    if (key) toast('Key saved in the Keychain');
}

async function saveSentryToken(token: string): Promise<void> {
    loaded().sentry_token_hint = await call<string>('set_sentry_token', { token });
    redrawSettings();
    if (token) toast('Token saved in the Keychain');
}

async function saveSearchKey(service: string, key: string): Promise<void> {
    loaded().search_services = await call<SearchService[]>('set_search_key', { service, key });
    redrawSettings();
    if (key) toast('Key saved in the Keychain');
}

/** The two sounds: for a task that finished, and for one that needs you. */
type SoundPreference = 'sound' | 'needs_you_sound';

/** A sound's play button and menu. Its menu, toggle and choices are named after the preference. */
function soundControlHtml(view: SettingsView, key: SoundPreference): string {
    const name = key.replaceAll('_', '-');
    const value = view.preferences[key];
    const groups = ['macOS', 'Vixen'].map((group) => ({
        label: group,
        options: view.sounds.filter((sound) => sound.group === group).map((sound) => ({ value: sound.value, label: sound.label })),
    }));
    const current = view.sounds.find((sound) => sound.value === value);
    const menu = choiceMenuHtml({
        toggle: `dropdown-${name}`,
        option: `${name}-choice`,
        value,
        label: current?.label ?? Settings.soundLabel(value),
        groups,
        open: menuOpen(name),
    });
    return `<div class="control-group">
                <button class="icon-button" data-preview-sound="${key}" title="Play" ${value ? '' : 'disabled'}>${settingsIcons.play}</button>
                ${menu}
            </div>`;
}

function notificationsSectionHtml(view: SettingsView): string {
    const preferences = view.preferences;
    const general = sectionHtml(
        'Notifications',
        rowHtml('Banners', 'Off plays only the sound.', toggleHtml('banners', preferences.banners), { words: 'alerts notify' }) +
            rowHtml('Sound when done', 'A task finished, or a mail was caught.', soundControlHtml(view, 'sound'), { words: 'audio chime alert' }) +
            rowHtml('Sound when it needs you', 'A task asks for permission, has a plan, or failed.', soundControlHtml(view, 'needs_you_sound'), { words: 'audio chime alert' }) +
            rowHtml('New mail', 'Also notify when a mail is caught.', toggleHtml('mail_notifications', preferences.mail_notifications)) +
            quietHoursRowsHtml(preferences),
    );
    const events = sectionHtml(
        'Notify about',
        Settings.notifyEvents.map((row) => eventRowHtml(preferences, row)).join(''),
        '',
        'The end of a snooze notifies you whatever you pick.',
    );
    return general + events + sectionHtml('On your phone', phoneRowsHtml(view));
}

/** The switch for quiet hours, and once it's on, from when to when. */
function quietHoursRowsHtml(preferences: Preferences): string {
    const { quiet_hours: on, quiet_from: from, quiet_to: to } = preferences;
    const row = rowHtml('Quiet hours', 'No banners, sounds or phone notifications.', toggleHtml('quiet_hours', on), {
        words: 'do not disturb dnd night sleep silence mute focus time',
    });
    if (!on) return row;
    return (
        row +
        rowHtml(
            'Quiet from',
            Settings.quietTimesHelp(from, to),
            `<div class="control-group quiet-times">
                 ${dropdownHtml('quiet_from', from, Settings.quietTimes)}
                 <span>to</span>
                 ${dropdownHtml('quiet_to', to, Settings.quietTimes)}
             </div>`,
            { words: 'quiet hours start end until' },
        )
    );
}

/** One thing tasks notify about, with a switch for each device that can. */
function eventRowHtml(preferences: Preferences, { event, label, help, words }: (typeof Settings.notifyEvents)[number]): string {
    const devices = Settings.notifyDevices(preferences.phone);
    const boxes = devices.map(
        (device) =>
            // With only the Mac to notify, its name on every row would say nothing.
            `<label class="checkbox">${devices.length > 1 ? device.label : ''} <input type="checkbox" role="switch" aria-label="${escapeHtml(`${label}: ${device.label}`)}" data-events="${device.key}" data-event="${event}" ${preferences[device.key][event] ? 'checked' : ''}></label>`,
    );
    return rowHtml(label, help, `<div class="control-group event-devices">${boxes.join('')}</div>`, { words });
}

/** A test notification is on its way to the phone. */
let phoneTesting = false;

/** Schedules whose Run Now is starting a task. */
const startingSchedules = new Set<string>();

/** The phone: which app it hears through, where to, and when. */
function phoneRowsHtml(view: SettingsView): string {
    const service = view.preferences.phone;
    const phone = Settings.phoneServiceOf(view.phone, service);
    // Once set up it says where it sends, which is nobody else's to see.
    const help = Settings.phoneHelp(service, phone);
    const row = rowHtml('Phone', phone.hint || phone.error ? ownHelpHtml(help) : escapeHtml(help), dropdownHtml('phone', service, Settings.phoneServices), {
        words: 'mobile iphone android push topic away test',
    });
    if (!service) return row.replace('<div class="settings-row ', '<div id="phone-row" class="settings-row ');
    const saved = !!phone.hint;
    const fields =
        service === 'ntfy'
            ? `<input type="text" class="input input-key" name="address" placeholder="${saved ? 'Replace topic' : 'Topic, or its address'}" autocomplete="off" spellcheck="false">`
            : `<input type="password" class="input input-key" name="address" placeholder="User key" autocomplete="off" spellcheck="false">
               <input type="password" class="input input-key" name="token" placeholder="App token" autocomplete="off" spellcheck="false">`;
    const address = rowHtml(
        service === 'ntfy' ? 'Topic' : 'Keys',
        service === 'ntfy' ? 'Anyone who knows the topic can read it, so make it hard to guess.' : 'Kept in the Keychain.',
        `<form class="inline-form" data-phone-form="${escapeHtml(service)}">
             ${fields}
             <button class="button" type="submit">Save</button>
             ${saved ? `<button class="button button-ghost" type="button" data-remove-phone="${escapeHtml(service)}">Remove</button>` : ''}
         </form>`,
    );
    const when = rowHtml(
        'When',
        escapeHtml(Settings.phoneAwayHelp(view.preferences.phone_away_after)),
        `<div class="control-group">
             ${saved ? `<button class="button button-ghost" type="button" data-test-phone ${phoneTesting ? 'disabled' : ''}>Send Test</button>` : ''}
             ${dropdownHtml('phone_when', view.preferences.phone_when, Settings.phoneWhen)}
         </div>`,
    );
    const away = view.preferences.phone_when
        ? ''
        : rowHtml('Away after', '', dropdownHtml('phone_away_after', view.preferences.phone_away_after, Settings.phoneAwayAfter), { words: 'idle unused minutes phone' });
    return row.replace('<div class="settings-row ', '<div id="phone-row" class="settings-row ') + address + when + away;
}

async function savePhoneAddress(service: string, address: string, token: string): Promise<void> {
    loaded().phone = await call<PhoneView>('set_phone_address', { service, address, token });
    redrawSettings();
    if (address) toast('Saved in the Keychain');
}

async function testPhone(): Promise<void> {
    // One test at a time, and its error stays with the service it was sent through.
    if (phoneTesting) return;
    const service = loaded().preferences.phone;
    phoneTesting = true;
    redrawSettings();
    try {
        loaded().phone = await invoke<PhoneView>('test_phone');
        toast('Sent. Check your phone.');
    } catch (error) {
        if (service === 'ntfy' || service === 'pushover') loaded().phone[service] = { ...loaded().phone[service], error: String(error) };
    } finally {
        phoneTesting = false;
    }
    redrawSettings();
}

/** How many caught mails or webhooks to keep; also placed in Settings > Webhooks by webhooks.ts. */
function keptRowHtml(what: Settings.Caught): string {
    const preferences = settingsState.view?.preferences;
    if (!preferences) return '';
    const words = 'maximum limit history delete old clean up';
    return what === 'mails'
        ? rowHtml('Mails to keep', 'Older ones are deleted, sooner past 500 MB.', dropdownHtml('mails_kept', preferences.mails_kept ?? '1000', Settings.keptChoices), { words })
        : rowHtml('Webhooks to keep', 'Older ones are deleted, sooner past 100 MB.', dropdownHtml('webhooks_kept', preferences.webhooks_kept ?? '1000', Settings.keptChoices), {
              words,
          });
}

/** Save how many caught mails or webhooks to keep, first asking when that deletes any. */
async function pickKept(what: Settings.Caught, keep: string): Promise<void> {
    const key = what === 'mails' ? 'mails_kept' : 'webhooks_kept';
    if (settingsState.askingKept || loaded().preferences[key] === keep) return redrawSettings();
    settingsState.askingKept = true;
    redrawSettings();
    try {
        const count = await call<number>('caught_past_limit', { what, keep: Number(keep) });
        if (count > 0) {
            const { title, text, button } = Settings.keepFewerQuestion(what, count, keep);
            const agreed = await showDialog({
                title,
                body: `<p class="dialog-text">${escapeHtml(text)}</p>`,
                actions: [
                    { label: 'Cancel', value: null },
                    { label: button, value: 'delete', className: 'button-danger' },
                ],
            });
            if (!agreed) return;
        }
        await savePreference(key, keep);
    } catch {
        // `call` said what went wrong, and without a count nothing changes.
    } finally {
        settingsState.askingKept = false;
    }
}

/** Ask for a spending limit of the user's own until it's one Vixen can take. */
async function pickCustomBudget(typed: string): Promise<void> {
    const result = await showDialog({
        title: 'Spending limit',
        body: '<p class="dialog-text">In US dollars, for each agent.</p>',
        input: { value: typed, placeholder: '7.50', inputMode: 'decimal', ariaLabel: 'Amount' },
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Save', value: 'save', className: 'button-primary' },
        ],
    });
    if (!result) return;
    const amount = Settings.parseBudget(result.value ?? '');
    if (amount !== null) return savePreference('agent_budget', amount);
    toast(Settings.BUDGET_PROBLEM, 'error');
    await pickCustomBudget(result.value ?? '');
}

function mailSectionHtml(): string {
    const status = Settings.smtpStatus(state.smtp);
    const catcher = sectionHtml(
        'Mail catcher',
        rowHtml(
            'Status',
            status.detail ? escapeHtml(status.detail) : 'Mail sent to this port is caught, never delivered.',
            `<span class="status-text ${status.tone}"><span class="dot"></span>${escapeHtml(status.label)}</span>`,
            { words: 'smtp running' },
        ) +
            rowHtml(
                'SMTP port',
                'Send your app’s mail to 127.0.0.1 on this port. A project name as username gets its own inbox.',
                `<form class="inline-form" id="smtp-port-form">
                     <input type="text" inputmode="numeric" class="input input-port" id="smtp-port" value="${escapeHtml(state.smtp?.port ?? '')}" spellcheck="false">
                     <button class="button" type="submit">Apply</button>
                 </form>`,
                { words: 'mailbox email server' },
            ) +
            keptRowHtml('mails') +
            rowHtml(
                'Test API',
                'For tests: <span class="mono">/latest?to=…</span> or <span class="mono">/wait?to=…</span>.',
                settingsState.view?.mail_api
                    ? `<span class="mono settings-path" title="${escapeHtml(settingsState.view.mail_api)}">${escapeHtml(settingsState.view.mail_api)}</span>
                       <button class="button button-ghost" type="button" data-copy="${escapeHtml(settingsState.view.mail_api)}">Copy</button>`
                    : '<span class="settings-help">Starting…</span>',
                { words: 'latest wait automated' },
            ),
    );
    const env = sectionHtml(
        'Your app',
        `<div class="settings-row settings-row-stack" data-words="smtp environment config">
             <div class="settings-text">
                 <div class="settings-label">Mail settings for your app's <code>.env</code></div>
                 <div class="settings-help">Copy the mail settings for your stack.</div>
             </div>
             ${stackEnvHtml('mail')}
         </div>`,
    );
    return `<div class="settings-sections" id="settings-mail">${catcher}${env}${sectionHtml('Send on to a real inbox', relayRowHtml())}</div>`;
}

/** The server a caught mail is sent on through, when the user asks. */
function relayRowHtml(): string {
    const view = settingsState.view;
    if (!view) return '';
    const relay = view.relay;
    const security = relay.security || 'starttls';
    const segment = (value: string, label: string) => `<button type="button" data-relay-security="${value}" class="${security === value ? 'active' : ''}">${label}</button>`;
    return `
        <div class="settings-row settings-row-stack" data-words="relay forward smtp email release">
            <div class="settings-text">
                <div class="settings-label">Outgoing server</div>
                <div class="settings-help" id="relay-help" ${relay.host ? 'data-unsearched' : ''}>${escapeHtml(Settings.relayHelp(relay, view.relay_password))}</div>
            </div>
            <form class="relay-form" id="relay-form">
                <label>Server<input class="input" name="host" value="${escapeHtml(relay.host)}" placeholder="smtp.example.com" spellcheck="false" autocomplete="off"></label>
                <label>Port<input class="input input-port" name="port" inputmode="numeric" value="${escapeHtml(relay.port || Settings.relayPort(security, null))}"></label>
                <div class="relay-security"><span>Security</span><div class="segmented">${segment('starttls', 'STARTTLS')}${segment('tls', 'TLS')}${segment('none', 'None')}</div></div>
                <input type="hidden" name="security" value="${escapeHtml(security)}">
                <label>Username<input class="input" name="username" value="${escapeHtml(relay.username)}" spellcheck="false" autocomplete="off"></label>
                <label>Password<input class="input" type="password" name="password" placeholder="${view.relay_password ? 'Saved in the Keychain' : ''}" autocomplete="off"></label>
                <label>Sender<input class="input" name="from" value="${escapeHtml(relay.from)}" placeholder="The mail’s own" spellcheck="false" autocomplete="off"></label>
                <div class="relay-actions"><button class="button" type="submit">Save</button></div>
            </form>
        </div>`;
}

function pickRelaySecurity(security: string): void {
    const form = $<HTMLFormElement>('#relay-form');
    if (!form) return;
    const hidden = form.elements.namedItem('security');
    const port = form.elements.namedItem('port');
    if (hidden instanceof HTMLInputElement) hidden.value = security;
    if (port instanceof HTMLInputElement) port.value = String(Settings.relayPort(security, Number(port.value) || null));
    form.querySelectorAll<HTMLElement>('[data-relay-security]').forEach((button) => button.classList.toggle('active', button.dataset.relaySecurity === security));
}

/** Save the outgoing server. False when its port can't be one, which stays in the field to correct. */
async function saveRelay(form: HTMLFormElement): Promise<boolean> {
    const field = (name: string) => {
        const input = form.elements.namedItem(name);
        return input instanceof HTMLInputElement ? input.value.trim() : '';
    };
    const view = loaded();
    const port = Settings.parseRelayPort(field('port'), field('security'));
    if (port === null) {
        toast('Use a port between 1 and 65535, or leave it empty for the usual one.', 'error');
        return false;
    }
    const relay = {
        host: field('host'),
        port,
        security: field('security'),
        username: field('username'),
        from: field('from'),
        last_to: view.relay.last_to,
    };
    // An empty password keeps the saved one, unless the server is cleared too.
    // As typed: a space may belong to it.
    const typed = form.elements.namedItem('password');
    const password = (typed instanceof HTMLInputElement && typed.value) || (relay.host ? null : '');
    await call('save_relay', { relay, password });
    view.relay = relay;
    if (password !== null) view.relay_password = password !== '';
    const help = $('#relay-help');
    if (help) help.textContent = Settings.relayHelp(relay, view.relay_password);
    const input = form.elements.namedItem('password');
    if (input instanceof HTMLInputElement) {
        input.value = '';
        input.placeholder = view.relay_password ? 'Saved in the Keychain' : '';
    }
    toast(relay.host ? 'Saved the outgoing server.' : 'Removed the outgoing server.');
    return true;
}

function storageSectionHtml(view: SettingsView): string {
    const folders = sectionHtml(
        'Folders',
        rowHtml(
            'Worktrees',
            `<span class="mono">${escapeHtml(view.worktree_root)}</span>`,
            `<button class="button" data-reveal="worktrees">${settingsIcons.folder} Show</button>`,
            { words: 'folder location path finder' },
        ) +
            rowHtml(
                'Delete leftover folders',
                'Remove folders no task owns, unless they hold uncommitted work.',
                toggleHtml('clear_leftover_folders', view.preferences.clear_leftover_folders ?? true),
                { words: 'clean up orphaned' },
            ) +
            rowHtml('App data', `<span class="mono">${escapeHtml(view.data_dir)}</span>`, `<button class="button" data-reveal="data">${settingsIcons.folder} Show</button>`, {
                words: 'folder location path finder database',
            }),
    );
    return folders + taskSizesHtml() + cleanUpHtml(view);
}

/** What each task takes on disk, largest first, measured when Storage opens. */
function taskSizesHtml(): string {
    const measure = `<button class="button" type="button" data-measure ${settingsState.measuring ? 'disabled' : ''}>${settingsState.measuring ? 'Measuring…' : 'Measure Again'}</button>`;
    const sizesRow = { key: 'sizes', words: 'disk space usage size measure' };
    const sizes = settingsState.sizes;
    if (!sizes) {
        return sectionHtml(
            'Space per task',
            rowHtml(settingsState.measuring ? 'Measuring…' : 'Not measured yet', 'Large worktrees can take a moment.', measure, sizesRow),
            'storage-sizes',
        );
    }
    const { rows, total } = Settings.storageRows(sizes, agentState.projects);
    const list = rows
        .map((row) => {
            const reveal = row.reveal
                ? `<button class="icon-button" type="button" title="Show in Finder" aria-label="Show ${escapeHtml(row.title)} in Finder" ${'id' in row.reveal ? `data-reveal-task="${escapeHtml(row.reveal.id)}"` : `data-reveal-path="${escapeHtml(row.reveal.path)}"`}>${settingsIcons.folder}</button>`
                : '';
            const remove = row.leftover
                ? `<button class="icon-button danger" type="button" title="Delete" aria-label="Delete ${escapeHtml(row.title)}" data-delete-leftover="${escapeHtml(row.leftover)}">${settingsIcons.trash}</button>`
                : '';
            return rowHtml(escapeHtml(row.title), escapeHtml(row.detail), `<span class="storage-size">${escapeHtml(sizeText(row.bytes))}</span>${reveal}${remove}`, {
                className: 'storage-row',
            });
        })
        .join('');
    return sectionHtml(
        'Space per task',
        rowHtml(`All tasks: ${escapeHtml(sizeText(total))}`, 'Cloned folders count only what changed.', measure, sizesRow) +
            (list || rowHtml('No task takes space', 'Tasks only take space while they have a worktree.', '')),
        'storage-sizes',
    );
}

/** Delete the tasks archived long ago with their branches: by themselves, or in one go now. */
function cleanUpHtml(view: SettingsView): string {
    const after = view.preferences.delete_archived_after ?? '';
    const days = Settings.cleanUpDays(after);
    const old = Archive.archivedBefore(agentState.archived, days, Date.now()).length;
    const help = old
        ? `${old} archived ${old === 1 ? 'task is' : 'tasks are'} older than ${days} days. Cleaning up deletes ${old === 1 ? 'its branch' : 'their branches'} and conversations.`
        : `No archived task is older than ${days} days.`;
    const kept = (after && settingsState.cleanUpPreview?.kept) || [];
    return sectionHtml(
        'Clean up',
        rowHtml(
            'Delete archived tasks',
            settingsState.askingAge ? 'Looking through the archive…' : 'Work that isn’t merged or pushed is kept.',
            dropdownHtml('delete_archived_after', after, Settings.deleteArchivedAfter),
            { words: 'automatic clean up old purge days' },
        ) +
            kept.map((task) => rowHtml(escapeHtml(task.title), escapeHtml(`Kept. ${task.why}`), '', { className: 'storage-row clean-up-kept' })).join('') +
            rowHtml(
                `Archived tasks older than ${days} days`,
                escapeHtml(help),
                `<button class="button" type="button" data-clean-up ${old && !settingsState.cleaningUp ? '' : 'disabled'}>${settingsState.cleaningUp ? 'Cleaning Up…' : 'Clean Up…'}</button>`,
                { key: 'clean-up-now', words: 'free disk space purge' },
            ),
    );
}

/** Save how long after they were archived tasks are deleted, first asking when that deletes any sooner. */
async function pickDeleteArchivedAfter(after: string): Promise<void> {
    const current = loaded().preferences.delete_archived_after ?? '';
    if (settingsState.askingAge) return;
    if (Settings.deletesSooner(current, after) && !(await agreesToDelete(after))) return;
    await savePreference('delete_archived_after', after);
    void lookThroughArchive();
}

/** Say what deleting archived tasks after `after` days deletes now, and ask whether to. */
async function agreesToDelete(after: string): Promise<boolean> {
    settingsState.askingAge = true;
    redrawSettings();
    try {
        const { title, text } = Settings.deleteArchivedQuestion(await call<CleanUpPreview>('clean_up_preview', { days: Number(after) }), after);
        const result = await showDialog({
            title,
            body: `<p class="dialog-text">${escapeHtml(text)}</p>`,
            actions: [
                { label: 'Cancel', value: null },
                { label: 'Delete Automatically', value: 'delete', className: 'button-danger' },
            ],
        });
        return !!result;
    } catch {
        // `call` said what went wrong, and without a count nothing changes.
        return false;
    } finally {
        settingsState.askingAge = false;
        redrawSettings();
    }
}

/** Look which old tasks Vixen keeps, and why, while it deletes the others by itself. */
async function lookThroughArchive(): Promise<void> {
    const after = settingsState.view?.preferences.delete_archived_after ?? '';
    const preview = after ? await call<CleanUpPreview>('clean_up_preview', { days: Number(after) }).catch(() => null) : null;
    // Another age was picked meanwhile: its own look shows.
    if (after !== (settingsState.view?.preferences.delete_archived_after ?? '')) return;
    settingsState.cleanUpPreview = preview;
    if (settingsState.section === 'storage') redrawSettings();
}

/** What Storage shows changes while agents work, so it's looked up each time it opens. */
function refreshStorage(): void {
    void measureTasks();
    void lookThroughArchive();
}

/** Measure what each task takes, and redraw Storage when it's on screen. */
async function measureTasks(): Promise<void> {
    if (settingsState.measuring) return;
    settingsState.measuring = true;
    if (settingsState.section === 'storage') redrawSettings();
    try {
        settingsState.sizes = await call<TaskSize[]>('task_sizes');
    } finally {
        settingsState.measuring = false;
        if (settingsState.section === 'storage') redrawSettings();
    }
}

/** Delete a folder a gone task left behind, after asking: its uncommitted changes go with it. */
async function deleteLeftover(path: string): Promise<void> {
    const name = path.split('/').pop() ?? path;
    const result = await showDialog({
        title: `Delete “${name}”?`,
        body: `<p class="dialog-text">No task works in this folder any more, but it holds changes that were never committed. They're deleted with it; its branch and the commits on it stay. This can't be undone.</p>`,
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Delete', value: 'delete', className: 'button-danger' },
        ],
    });
    if (!result) return;
    try {
        await call('delete_leftover_folder', { path });
        toast(`Deleted “${name}”.`, 'success');
    } finally {
        void measureTasks();
    }
}

async function cleanUpArchived(): Promise<void> {
    const days = Settings.cleanUpDays(loaded().preferences.delete_archived_after ?? '');
    const old = Archive.archivedBefore(agentState.archived, days, Date.now()).length;
    if (!old) return;
    const result = await showDialog({
        title: `Delete ${old} archived ${old === 1 ? 'task' : 'tasks'}?`,
        body: `<p class="dialog-text">Every task archived more than ${days} days ago is deleted with its branch, conversation and screenshots, also work that was never merged. This can't be undone.</p>`,
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Delete', value: 'delete', className: 'button-danger' },
        ],
    });
    if (!result) return;
    settingsState.cleaningUp = true;
    redrawSettings();
    try {
        const done = await call<CleanUp>('clean_up_archived', { days });
        toast(done.warning ?? Settings.cleanedUpText(done.removed), done.warning ? 'error' : 'success');
    } finally {
        settingsState.cleaningUp = false;
        redrawSettings();
        refreshStorage();
    }
}

// ---- AI providers -----------------------------------------------------------------

function providerBadgeHtml(kind: KindInfo): string {
    const letters = kind.name
        .replace(/[^A-Za-z ]/g, '')
        .split(' ')
        .filter(Boolean);
    const text = (letters.length > 1 && kind.id !== 'google' ? letters[0][0] + letters[1][0] : kind.name.slice(0, 2)).toUpperCase();
    return `<span class="provider-badge" style="background:${providerColors[kind.id] ?? 'var(--accent)'}">${escapeHtml(text.slice(0, 2))}</span>`;
}

function addProviderMenuHtml(kinds: Kind[], providers: Provider[]): string {
    const all = Settings.addableKinds(kinds, providers);
    const clis = all.filter((kind) => kind.builtin);
    const addable = all.filter((kind) => !kind.builtin);
    const own = (kind: Kind) => kind.needs_base_url || !Settings.needsKey(kind);
    const option = (kind: Kind): Option => ({ value: kind.id, label: kind.name });
    const groups = [
        ...(clis.length ? [{ label: 'Coding CLIs', options: clis.map(option) }] : []),
        { label: 'Providers', options: addable.filter((kind) => !own(kind)).map(option) },
        { label: 'Local and custom', options: addable.filter(own).map(option) },
    ];
    return choiceMenuHtml({
        toggle: 'dropdown-add-provider',
        option: 'add-provider',
        value: null,
        label: 'Add provider',
        groups,
        open: menuOpen('add-provider'),
        className: 'dropdown-add',
    });
}

function providersSectionHtml(view: SettingsView): string {
    const kinds = view.provider_kinds;
    const cards = view.providers.map((provider) => providerCardHtml(provider, Settings.kindOf(provider, kinds))).join('');
    return `
        <section class="settings-section" id="settings-providers">
            <div class="settings-section-head" data-label="Add provider" data-words="api key new custom local">
                <h2 ${titleClass('AI providers')}>AI providers</h2>
                <p class="settings-intro">Agents run on any provider you add. Keys stay in your macOS Keychain.</p>
                ${addProviderMenuHtml(kinds, view.providers)}
            </div>
            ${
                cards
                    ? `<div class="provider-list">${cards}</div>`
                    : `<div class="settings-card settings-empty">
                           <div class="settings-label">No providers yet</div>
                           <div class="settings-help">Agents use Claude Code's own sign-in until you add one.</div>
                       </div>`
            }
        </section>`;
}

function providerCardHtml(provider: Provider, kind: KindInfo): string {
    const open = drawingWhole || settingsState.openProvider === provider.id;
    const status = Settings.providerStatus(provider, kind);
    const agents = Settings.agentsCanUse(kind);
    return `
        <div class="provider-card ${open ? 'open' : ''} ${provider.enabled ? '' : 'disabled'}" data-provider="${escapeHtml(provider.id)}">
            <div class="provider-head" data-provider-open="${escapeHtml(provider.id)}" data-row="card:${escapeHtml(provider.id)}">
                ${providerBadgeHtml(kind)}
                <div class="provider-title">
                    <div class="settings-label">${escapeHtml(provider.name)}</div>
                    <div class="settings-help">${kind.builtin ? `Built in · Uses ${escapeHtml(kind.name)}’s own sign-in` : `${escapeHtml(kind.name)} · ${agents ? 'Runs agents in Vixen' : 'Models only'}`}</div>
                </div>
                <span class="status-text ${status.tone}"><span class="dot"></span>${escapeHtml(status.label)}</span>
                ${
                    kind.builtin
                        ? Settings.isRemovable(provider)
                            ? ''
                            : '<span class="provider-tag">Always on</span>'
                        : `<button class="toggle ${provider.enabled ? 'on' : ''}" role="switch" aria-checked="${provider.enabled}" data-provider-enabled="${escapeHtml(provider.id)}" title="${provider.enabled ? 'Switch off' : 'Switch on'}"><span></span></button>`
                }
                <span class="provider-chevron">${settingsIcons.chevronRight}</span>
            </div>
            ${open ? providerBodyHtml(provider, kind) : ''}
        </div>`;
}

function providerBodyHtml(provider: Provider, kind: KindInfo): string {
    const id = escapeHtml(provider.id);
    const optional = !Settings.needsKey(kind);
    const keyRow = Settings.takesKey(kind)
        ? rowHtml(
              optional ? 'API key (optional)' : 'API key',
              `${provider.key_hint ? `Key ends in <span class="mono">${escapeHtml(provider.key_hint)}</span>.` : optional ? 'Only for Ollama’s cloud.' : 'Not set.'}${
                  kind.key_url ? ` <button class="link-button" data-open-url="${escapeHtml(kind.key_url)}">Get a key ${settingsIcons.external}</button>` : ''
              }`,
              `<form class="inline-form" data-key-form="${id}">
                   <input type="password" class="input input-key" name="key" placeholder="${provider.key_hint ? 'Replace key' : 'Paste key'}" autocomplete="off" spellcheck="false">
                   <button class="button" type="submit">Save</button>
                   ${provider.key_hint ? `<button class="button button-ghost" type="button" data-remove-key="${id}">Remove</button>` : ''}
               </form>`,
          )
        : '';
    const agentsHelp = kind.builtin ? `Agents run in ${kind.name}, signed in as it is.` : 'Models need tool calling.';

    return `
        <div class="provider-body ${settingsState.entering.provider === provider.id ? 'entering' : ''}">
            ${rowHtml('Name', '', `<input type="text" class="input input-wide" data-provider-field="name" data-id="${id}" value="${escapeHtml(provider.name)}" spellcheck="false" maxlength="60">`)}
            ${keyRow}
            ${kind.id === 'claude_code' ? claudeAccountsHtml() : ''}
            ${
                kind.builtin
                    ? ''
                    : rowHtml(
                          'Base URL',
                          kind.needs_base_url ? 'Where the provider’s API lives.' : `Leave empty for <span class="mono">${escapeHtml(kind.default_base_url)}</span>.`,
                          `<input type="text" class="input input-wide mono" data-provider-field="base_url" data-id="${id}" value="${escapeHtml(provider.base_url)}" placeholder="${escapeHtml(kind.default_base_url || 'https://')}" spellcheck="false">`,
                      )
            }
            ${rowHtml('Agents', escapeHtml(agentsHelp), Settings.agentsCanUse(kind) ? `<span class="status-text ok"><span class="dot"></span>Supported</span>` : `<span class="status-text off"><span class="dot"></span>Not supported</span>`)}
            <div class="settings-row settings-row-stack" data-row="models">
                ${modelsHeaderHtml(provider, kind)}
                <div class="model-list" id="models-${id}">${drawingWhole ? '' : modelListHtml(provider)}</div>
                <form class="inline-form model-add" data-model-form="${id}">
                    <input type="text" class="input input-wide mono" name="model" placeholder="Add a model id the list doesn't have" spellcheck="false" autocomplete="off">
                    <button class="button" type="submit">${settingsIcons.plus} Add</button>
                </form>
            </div>
            ${
                Settings.isRemovable(provider)
                    ? `<div class="provider-footer">
                           <button class="button button-ghost danger-text" data-remove-provider="${id}">${settingsIcons.trash} Remove provider</button>
                       </div>`
                    : ''
            }
        </div>`;
}

function modelsHeaderHtml(provider: Provider, kind: KindInfo): string {
    const id = escapeHtml(provider.id);
    const filter = settingsState.modelFilter[provider.id] ?? 'all';
    const refreshing = settingsState.refreshing === provider.id;
    const source = kind.builtin
        ? kind.id === 'claude_code'
            ? 'Aliases for the latest models. Add a full id to pin a version.'
            : `Common models. Add any other id.`
        : provider.refreshed_at
          ? `Listed by the provider. Last refreshed: ${escapeHtml(relativeTime(provider.refreshed_at))}.`
          : Settings.needsKey(kind)
            ? 'Built-in list. Refresh to load every model your key can use.'
            : 'Refresh to list the models this server has.';
    return `
        <div class="models-head">
            <div class="settings-text">
                <div class="settings-label">Models <span class="models-count" data-unsearched>${provider.models.length} of ${provider.available.length} on</span></div>
                <div class="settings-help">${source} Agents can pick the models you switch on.</div>
            </div>
            ${kind.builtin ? '' : `<button class="button" data-refresh-models="${id}" ${refreshing ? 'disabled' : ''}>${refreshing ? '<span class="spinner"></span> Refreshing' : `${settingsIcons.refresh} Refresh`}</button>`}
        </div>
        <div class="models-tools">
            <div class="models-search">
                ${settingsIcons.search}
                <input type="search" data-model-search="${id}" value="${escapeHtml(settingsState.modelQuery[provider.id] ?? '')}" placeholder="Search ${provider.available.length} models" spellcheck="false" autocomplete="off">
            </div>
            <div class="segmented" role="radiogroup">
                <button role="radio" class="${filter === 'all' ? 'active' : ''}" data-model-filter="${id}" data-value="all">All</button>
                <button role="radio" class="${filter === 'on' ? 'active' : ''}" data-model-filter="${id}" data-value="on">On</button>
            </div>
        </div>`;
}

function modelRowHtml(provider: Provider, model: Model, extra = ''): string {
    const on = provider.models.includes(model.id);
    const label =
        model.name && model.name !== model.id
            ? `<span class="model-name">${escapeHtml(model.name)}</span><span class="mono model-id">${escapeHtml(model.id)}</span>`
            : `<span class="mono model-name">${escapeHtml(model.id)}</span>`;
    return `
        <label class="model-row ${extra}">
            <input type="checkbox" data-model-id="${escapeHtml(model.id)}" data-provider-id="${escapeHtml(provider.id)}" ${on ? 'checked' : ''}>
            ${label}
            ${model.custom ? '<span class="model-tag">Added by you</span>' : ''}
        </label>`;
}

function modelListHtml(provider: Provider): string {
    const filter = settingsState.modelFilter[provider.id] ?? 'all';
    let models = Settings.filterModels(provider.available, settingsState.modelQuery[provider.id]);
    if (filter === 'on') models = models.filter((model) => provider.models.includes(model.id));
    const groups = Settings.modelGroups(models);
    if (!groups.length) {
        return `<div class="model-empty">${provider.available.length ? 'No models match.' : 'No models yet. Refresh to list them.'}</div>`;
    }

    const shown = groups.slice(0, MAX_MODEL_GROUPS);
    const rows = shown
        .map((group) => {
            if (group.versions.length === 1) return modelRowHtml(provider, group.versions[0]);
            const key = `${provider.id}:${group.base}`;
            const expanded = settingsState.expandedGroups.has(key);
            const groupState = Settings.groupState(group, provider.models);
            return `
                <div class="model-group ${expanded ? 'expanded' : ''}">
                    <div class="model-row">
                        <input type="checkbox" data-model-group="${escapeHtml(group.base)}" data-provider-id="${escapeHtml(provider.id)}" ${groupState === 'on' ? 'checked' : ''} ${groupState === 'mixed' ? 'data-mixed="1"' : ''}>
                        <span class="model-name">${escapeHtml(group.label)}</span>
                        ${group.label !== group.base ? `<span class="mono model-id">${escapeHtml(group.base)}</span>` : ''}
                        <button type="button" class="link-button model-versions" data-expand-group="${escapeHtml(key)}">${group.versions.length} versions ${expanded ? settingsIcons.chevron : settingsIcons.chevronRight}</button>
                    </div>
                    ${expanded ? group.versions.map((model) => modelRowHtml(provider, model, 'model-version')).join('') : ''}
                </div>`;
        })
        .join('');
    const more = groups.length > shown.length ? `<div class="model-empty">Showing ${shown.length} of ${groups.length} models. Search to narrow the list.</div>` : '';
    return rows + more;
}

/** Checkboxes can only show "mixed" from script. */
function markMixedCheckboxes(root: ParentNode): void {
    root.querySelectorAll<HTMLInputElement>('input[data-mixed]').forEach((input) => (input.indeterminate = true));
}

function renderModelList(providerId: string): void {
    const provider = findProvider(providerId);
    const list = document.getElementById(`models-${providerId}`);
    if (!provider || !list) return;
    list.innerHTML = modelListHtml(provider);
    markMixedCheckboxes(list);
    const count = list.closest('.settings-row')?.querySelector('.models-count');
    if (count) count.textContent = `${provider.models.length} of ${provider.available.length} on`;
}

// ---- Page -------------------------------------------------------------------------

function settingsNavHtml(view: SettingsView): string {
    const sectionIcons: Record<string, string> = settingsIcons.sections;
    return `
        ${Settings.sections
            .map(
                (section) => `
                    <button class="settings-nav-item ${section.id === settingsState.section ? 'active' : ''}" data-section="${section.id}" aria-current="${section.id === settingsState.section ? 'page' : 'false'}">
                        ${sectionIcons[section.id] ?? ''}<span>${escapeHtml(section.label)}</span>
                        ${section.id === 'providers' && view.providers.length ? `<span class="settings-nav-count">${view.providers.length}</span>` : ''}
                    </button>`,
            )
            .join('')}
        <p class="settings-footnote">Vixen ${escapeHtml(view.version)}</p>`;
}

function sectionContentHtml(view: SettingsView, section: string): string {
    switch (section) {
        case 'look':
            return lookSectionHtml(view);
        case 'agents':
            return agentsSectionHtml(view);
        case 'apps':
            return projectAppsSectionHtml() + localHttpsSectionHtml();
        case 'git':
            return gitSectionHtml(view);
        case 'schedules':
            return schedulesSectionHtml(view.schedules ?? []) + triggersSectionHtml(view.triggers ?? []);
        case 'providers':
            return providersSectionHtml(view);
        case 'tools':
            return toolsSectionHtml(view);
        case 'notifications':
            return notificationsSectionHtml(view);
        case 'mail':
            return mailSectionHtml();
        case 'webhooks':
            return webhooksSectionHtml(view.mail_api);
        case 'storage':
            return storageSectionHtml(view);
        default:
            return generalSectionHtml(view);
    }
}

/** A section with every menu and provider card open, for the search to read; empty until the settings are loaded. */
function wholeSectionHtml(section: string): string {
    if (!settingsState.view) return '';
    drawingWhole = true;
    try {
        return sectionContentHtml(settingsState.view, section);
    } finally {
        drawingWhole = false;
    }
}

// ---- What is typed but not saved --------------------------------------------------

type Field = HTMLInputElement | HTMLTextAreaElement;

/** What was typed and not saved in the sections left since, by section and field, until they're opened again. */
const typedIn: Record<string, Map<string, string>> = {};
/** Forms sent as they are now: what's in them was typed, but isn't unsaved. */
const sentForms = new WeakSet<HTMLFormElement>();

const fieldsIn = (root: Element) => [...root.querySelectorAll<Field>('input, textarea')];
const fieldKey = (field: Field) => field.id || JSON.stringify([field.form?.id, field.form?.dataset, field.name, field.dataset]);

/** Remember what is typed in the open section, before it's drawn anew for another reason than saving it. */
function keepTyped(): void {
    const content = $('#settings-content');
    if (!content) return;
    const kept = (typedIn[settingsState.section] ??= new Map());
    for (const field of fieldsIn(content)) {
        if (field.form && sentForms.has(field.form)) continue;
        // The outgoing server's security is picked, and kept in a hidden field, which has no default to differ from.
        const drawn = field.type === 'hidden' && field.name === 'security' ? loaded().relay.security || 'starttls' : field.defaultValue;
        if (field.value !== drawn) kept.set(fieldKey(field), field.value);
    }
}

/** Note that `form` is being saved. What couldn't be saved stays in its fields, to correct. */
function sending(form: HTMLFormElement, saving: Promise<unknown>): void {
    sentForms.add(form);
    saving.then(
        (saved) => saved === false && sentForms.delete(form),
        () => sentForms.delete(form),
    );
}

/** Put back what was typed in the section, in the fields that show again. */
function restoreTyped(content: Element): void {
    const kept = typedIn[settingsState.section];
    if (!kept?.size) return;
    for (const field of fieldsIn(content)) {
        const key = fieldKey(field);
        const typed = kept.get(key);
        if (typed === undefined) continue;
        kept.delete(key);
        if (field.type === 'hidden') pickRelaySecurity(typed);
        else field.value = typed;
    }
}

/** Draw Settings anew, for a change made in it or something that happened meanwhile: what's typed and not saved stays, and so does the caret. */
function redrawSettings(): void {
    const content = $('#settings-content');
    const focused = document.activeElement;
    const typing = content && (focused instanceof HTMLInputElement || focused instanceof HTMLTextAreaElement) && content.contains(focused) ? focused : null;
    const caret = typing?.selectionStart ?? null;
    keepTyped();
    renderSettings();
    if (!typing || typing.isConnected) return;
    const field = fieldsIn(need('#settings-content')).find((candidate) => fieldKey(candidate) === fieldKey(typing));
    field?.focus();
    // Some kinds of field, such as a number, have no caret to put back.
    if (field && caret !== null) field.setSelectionRange(caret, caret);
}

/** Draw Settings afresh, without what's typed in it: `redrawSettings` keeps that. */
function renderSettings() {
    const view = settingsState.view;
    const root = need('#settings');
    if (!view || !root) return;
    // Keep the caret in a field that survives the redraw (such as the model search).
    const focused = document.activeElement instanceof HTMLElement && root.contains(document.activeElement) ? document.activeElement : null;
    const search = focused?.dataset.modelSearch;
    const { size, step, events, event } = focused?.dataset ?? {};
    const focusKey = search
        ? `[data-model-search="${CSS.escape(search)}"]`
        : size && step
          ? `[data-size="${CSS.escape(size)}"][data-step="${CSS.escape(step)}"]`
          : events && event
            ? `[data-events="${CSS.escape(events)}"][data-event="${CSS.escape(event)}"]`
            : null;
    const caret = focused instanceof HTMLInputElement ? focused.selectionStart : null;

    // The search field stays as it is, with its caret; only what's around it is drawn again.
    if (!$('#settings-search')) {
        root.innerHTML = `
            <div class="settings-side">
                ${searchFieldHtml()}
                <nav class="settings-nav" id="settings-nav" aria-label="Settings sections"></nav>
            </div>
            <div class="settings-main">
                <p class="settings-search-status only-heard" id="settings-search-status" role="status"></p>
                <div class="settings-results" id="settings-results" role="listbox" aria-label="Settings found" hidden></div>
                <div id="settings-content"></div>
            </div>`;
    }
    need('#settings-nav').innerHTML = settingsNavHtml(view);
    const hidden = need('#settings-content').hidden;
    const title = Settings.sections.find((section) => section.id === settingsState.section)?.label ?? '';
    need('#settings-content').outerHTML =
        `<div class="settings-content ${settingsState.entering.section ? 'entering' : ''}" id="settings-content" ${hidden ? 'hidden' : ''}><h2 class="settings-title">${escapeHtml(title)}</h2>${sectionContentHtml(view, settingsState.section)}</div>`;
    restoreTyped(need('#settings-content'));
    settingsState.entering = { section: false, provider: null };
    markMixedCheckboxes(root);

    if (focusKey) {
        const field = root.querySelector<HTMLElement>(focusKey);
        field?.focus();
        if (field instanceof HTMLInputElement && field.type !== 'checkbox') field.setSelectionRange(caret, caret);
    }
    settingsRedrawn();
}

/** The SMTP status changed: refresh only the mail section, so nothing else loses focus. */
function renderSettingsMail() {
    const section = $('#settings-mail');
    if (section) {
        const security = () => $<HTMLInputElement>('#relay-form [name="security"]')?.value ?? '';
        const picked = security();
        redrawKeepingTyped(section, mailSectionHtml());
        // Picked but not saved, like what is typed beside it.
        if (picked !== security()) pickRelaySecurity(picked);
    }
    settingsRedrawn();
}

/** Open Settings on one section, from another view. */
function openSettingsSection(id: string): void {
    setView('settings');
    showSection(id);
}

/** Open the section a found setting is in, and the provider's card it's on, unless they're open already. */
function showRowOf(section: string, provider: string): void {
    const closed = provider !== '' && provider !== settingsState.openProvider;
    if (section === settingsState.section && !closed) return;
    showSection(section, provider);
}

/** Open a section, with the card of `provider` open if one is given. What's typed in the one left is kept for when it opens again. */
function showSection(id: string, provider = ''): void {
    closeSettingsSearch();
    keepTyped();
    if (provider) settingsState.openProvider = provider;
    settingsState.section = Settings.sectionOrDefault(id);
    settingsState.openMenu = null;
    localStorage.setItem('vixen.settings.section', settingsState.section);
    settingsState.entering.section = true;
    renderSettings();
    $('#view-settings .page-body')?.scrollTo({ top: 0 });
    if (settingsState.section === 'storage') refreshStorage();
    if (settingsState.section === 'apps') {
        void refreshLocalHttps().catch(() => {});
        void refreshProjectApps();
    }
}

/** Tell the other views that the models they can offer, or the shortcuts, may have changed. */
function announceProviders() {
    // First, so what the others draw shows the shortcuts as they are now.
    takeShortcuts(loaded().preferences.shortcuts ?? {});
    takeSendWith(loaded().preferences.send_with);
    // Only once saved, as the store deletes older ones only then too.
    takeMailsKept(Number(loaded().preferences.mails_kept ?? 1000));
    takeWebhooksKept(Number(loaded().preferences.webhooks_kept ?? 1000));
    window.dispatchEvent(
        new CustomEvent('vixen:providers-changed', {
            detail: { providers: loaded().providers, kinds: loaded().provider_kinds, preferences: loaded().preferences, clis: loaded().clis ?? [] },
        }),
    );
}

// ---- Saving -----------------------------------------------------------------------

async function savePreference(key: string, value: string | boolean | number): Promise<void> {
    const previous = loaded().preferences;
    const values: Record<string, unknown> = previous;
    if (values[key] === value) return;
    await savePreferences(Settings.withPreference(previous, key, value));
}

/** How many saves of the preferences are under way. */
let savingPreferences = 0;

/** Read the settings again. Ones the user changes meanwhile stay: what was read is older. */
async function reloadSettings(): Promise<void> {
    const before = settingsState.view?.preferences;
    const saving = savingPreferences > 0;
    const view = await invoke<SettingsView>('get_settings');
    const now = settingsState.view?.preferences;
    settingsState.view = now && (saving || now !== before) ? { ...view, preferences: now } : view;
}

/** Whether the user types in a field of the settings, which drawing them again would empty. */
function typingInSettings(): boolean {
    return !!document.activeElement && need('#settings').contains(document.activeElement) && document.activeElement.matches('input, textarea');
}

async function savePreferences(preferences: Preferences): Promise<void> {
    const previous = loaded().preferences;
    savingPreferences++;
    loaded().preferences = preferences;
    applyLook(preferences);
    redrawSettings();
    try {
        await call('save_preferences', { preferences });
        announceProviders();
    } catch {
        // Another setting may have been changed and saved meanwhile: that one stays.
        const now = Settings.withoutChange(loaded().preferences, previous, preferences);
        loaded().preferences = now;
        applyLook(now);
        redrawSettings();
    } finally {
        savingPreferences--;
    }
}

/** Save the shortcuts that differ from the defaults. */
async function saveShortcuts(shortcuts: SavedShortcuts): Promise<void> {
    await savePreferences(Settings.withPreference(loaded().preferences, 'shortcuts', shortcuts));
}

async function setOpenAtLogin(enabled: boolean): Promise<void> {
    loaded().open_at_login = enabled;
    redrawSettings();
    try {
        await call('set_open_at_login', { enabled });
    } catch {
        loaded().open_at_login = !enabled;
        redrawSettings();
    }
}

/** Add Vixen to Claude Code, Codex and Cursor, or take it out; the row says how each stands. */
async function setCodingAgents(enabled: boolean): Promise<void> {
    const view = loaded();
    const previous = view.preferences;
    const tried = Settings.withPreference(previous, 'coding_agents_mcp', enabled);
    view.preferences = tried;
    redrawSettings();
    try {
        view.coding_agents = await call<ClientStatus[]>('set_coding_agents_mcp', { enabled });
    } catch {
        view.preferences = Settings.withoutChange(view.preferences, previous, tried);
    }
    redrawSettings();
}

/** Save one of the text fields once typing pauses, then show its `hint`. */
function saveTextSoon(key: 'instructions' | 'writing_instructions', text: string, hintId: string): void {
    // Kept at once, so a setting changed meanwhile draws and saves them as typed.
    loaded().preferences = Settings.withPreference(loaded().preferences, key, text);
    clearTimeout(settingsState.instructionsTimer);
    settingsState.instructionsTimer = window.setTimeout(async () => {
        // Again: another setting that couldn't be saved meanwhile put back how all were before it.
        loaded().preferences = Settings.withPreference(loaded().preferences, key, text);
        const saved = await call('save_preferences', { preferences: loaded().preferences }).then(
            () => true,
            () => false,
        );
        // A toast said why not.
        if (!saved) return;
        const hint = $(hintId);
        if (hint) {
            hint.hidden = false;
            setTimeout(() => (hint.hidden = true), 1400);
        }
    }, 600);
}

/** Save the prefix of new tasks' branches. When git wouldn't take it, what was typed stays, to correct. */
async function saveBranchPrefix(typed: string): Promise<void> {
    const prefix = typed.trim();
    await call('save_preferences', { preferences: Settings.withPreference(loaded().preferences, 'branch_prefix', prefix) });
    loaded().preferences = Settings.withPreference(loaded().preferences, 'branch_prefix', prefix);
    redrawSettings();
    toast('Saved. Tasks you have keep their branches.');
}

/** Save a spending limit of the user's own. False when it isn't an amount, which stays in the field to correct. */
function saveLimit(key: Limits.LimitKey, typed: string): boolean {
    const amount = Limits.parseAmount(typed);
    if (amount === null) {
        toast(Limits.AMOUNT_PROBLEM, 'error');
        return false;
    }
    settingsState.customLimit = null;
    if (loaded().preferences[key] === amount) redrawSettings();
    else void savePreference(key, amount);
    return true;
}

/** Catch mail on the port typed. False when it can't be one, which stays in the field to correct. */
async function applySmtpPort(): Promise<boolean> {
    const port = Settings.parsePort($<HTMLInputElement>('#smtp-port')?.value);
    if (port == null) {
        toast(Settings.PORT_PROBLEM, 'error');
        return false;
    }
    const status = await call<MailServerStatus>('set_smtp_port', { port });
    state.smtp = status;
    renderSmtp();
    toast(status.running ? `Catching mail on port ${status.port}` : (status.error ?? `Port ${status.port} isn't available.`), status.running ? 'success' : 'error');
    return true;
}

function findProvider(id: string | undefined): Provider | undefined {
    return loaded().providers.find((provider) => provider.id === id);
}

/** Take what a provider command sent back: every provider, and the preferences. */
function takeProviders(result: ProvidersView): void {
    loaded().providers = result.providers;
    loaded().preferences = result.preferences;
    announceProviders();
}

async function addProvider(kind: string): Promise<void> {
    settingsState.openMenu = null;
    const before = new Set(loaded().providers.map((provider) => provider.id));
    const result = await call<ProvidersView>('add_provider', { kind });
    takeProviders(result);
    // A coding CLI goes back in its own place, not at the end.
    const added = result.providers.find((provider) => !before.has(provider.id));
    settingsState.openProvider = added?.id ?? null;
    settingsState.entering.provider = settingsState.openProvider;
    redrawSettings();
    if (!added) return;
    const keyField = document.querySelector<HTMLInputElement>(`[data-key-form="${CSS.escape(added.id)}"] input`);
    (keyField ?? document.querySelector<HTMLInputElement>(`[data-provider-field="name"][data-id="${CSS.escape(added.id)}"]`))?.focus();
    // A local server needs no key: list its models straight away.
    const kindInfo = Settings.kindOf(added, loaded().provider_kinds);
    if (!kindInfo.builtin && !Settings.needsKey(kindInfo) && !kindInfo.needs_base_url) void refreshModels(added.id, { quiet: true });
}

/**
 * Change a provider here at once, and save it in order behind any earlier change.
 * `redraw` is 'all', 'models' (just the model list) or 'none'.
 */
function changeProvider(id: string, change: Partial<Provider>, redraw: 'all' | 'models' | 'none' = 'all'): void {
    const current = findProvider(id);
    if (!current) return;
    const changed = { ...current, ...change };
    loaded().providers = loaded().providers.map((provider) => (provider.id === id ? changed : provider));
    if (redraw === 'all') redrawSettings();
    if (redraw === 'models') renderModelList(id);

    settingsState.saving = settingsState.saving.then(async () => {
        try {
            const result = await call<ProvidersView>('save_provider', { provider: changed });
            // Keep what's on screen (later changes may be queued); take only the preferences,
            // whose default model may have fallen back.
            const defaultChanged = result.preferences.provider !== loaded().preferences.provider || result.preferences.model !== loaded().preferences.model;
            loaded().preferences = result.preferences;
            announceProviders();
            if (defaultChanged) toast('Your default model is no longer available, so agents use Claude Code’s own sign-in again.', 'error');
        } catch {
            // Show what was saved instead. If that can't be read either, the screen keeps the change.
            const saved = await invoke<SettingsView>('get_settings').catch(() => null);
            if (saved) {
                settingsState.view = saved;
                redrawSettings();
            }
        }
    });
}

async function saveProviderKey(id: string, key: string): Promise<void> {
    if (!key.trim()) return;
    takeProviders(await call<ProvidersView>('set_provider_key', { id, key }));
    redrawSettings();
    toast('Key saved in the Keychain');
    void refreshModels(id, { quiet: true });
}

async function removeProviderKey(id: string): Promise<void> {
    takeProviders(await call<ProvidersView>('set_provider_key', { id, key: '' }));
    redrawSettings();
}

async function refreshModels(id: string, { quiet = false }: { quiet?: boolean } = {}): Promise<void> {
    settingsState.refreshing = id;
    redrawSettings();
    try {
        const before = findProvider(id)?.available.length ?? 0;
        takeProviders(await invoke<ProvidersView>('refresh_provider_models', { id }));
        const after = findProvider(id)?.available.length ?? 0;
        if (!quiet || after !== before) toast(`Found ${after} ${after === 1 ? 'model' : 'models'}`);
    } catch (error) {
        toast(String(error), 'error');
    } finally {
        settingsState.refreshing = null;
        redrawSettings();
    }
}

/** Add a model by its id. False when it can't be one, which stays in the field to correct. */
function addCustomModel(id: string, modelId: string): boolean {
    const provider = findProvider(id);
    const model = modelId.trim();
    if (!provider || !model) return false;
    if (!/^[A-Za-z0-9][A-Za-z0-9._:/@+-]{0,199}$/.test(model)) {
        toast('Model ids use letters, digits and . _ : / @ + -', 'error');
        return false;
    }
    const exists = provider.available.some((candidate) => candidate.id === model);
    changeProvider(id, {
        available: exists ? provider.available : [...provider.available, { id: model, name: '', custom: true }],
        models: Settings.withModel(provider.models, model, true),
    });
    return true;
}

async function removeProvider(id: string): Promise<void> {
    const provider = findProvider(id);
    if (!provider) return;
    const kind = Settings.kindOf(provider, loaded().provider_kinds);
    const body = kind.builtin
        ? `New tasks can’t use it. Tasks already on it keep going, and ${escapeHtml(kind.name)} stays installed on your Mac. Add provider brings it back.`
        : 'Its key is deleted from the Keychain. Agents already running on it fall back to your default model.';
    const result = await showDialog({
        title: `Remove ${provider.name}?`,
        body: `<p class="dialog-text">${body}</p>`,
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Remove', value: 'remove', className: 'button-danger' },
        ],
    });
    if (!result) return;
    takeProviders(await call<ProvidersView>('remove_provider', { id }));
    if (settingsState.openProvider === id) settingsState.openProvider = null;
    redrawSettings();
}

// ---- Events -----------------------------------------------------------------------

function closeMenu(): boolean {
    if (!settingsState.openMenu) return false;
    settingsState.openMenu = null;
    redrawSettings();
    return true;
}

let pointerDown = false;

/**
 * Run `draw` at once, or after the click under way: leaving a field by pressing a button changes
 * the field first, and a button drawn anew before it's let go gets no click.
 */
function afterClick(draw: () => void): void {
    if (!pointerDown) return draw();
    const done = () => {
        window.removeEventListener('pointerup', done, true);
        window.removeEventListener('pointercancel', done, true);
        // The click itself comes right after the pointer is up.
        setTimeout(draw);
    };
    window.addEventListener('pointerup', done, true);
    window.addEventListener('pointercancel', done, true);
}

function bindSettingsEvents() {
    const root = need('#settings');
    window.addEventListener('pointerdown', () => (pointerDown = true), true);
    for (const up of ['pointerup', 'pointercancel']) window.addEventListener(up, () => (pointerDown = false), true);
    bindSettingsSearch();

    root.addEventListener('click', (event) => {
        const button = closest<HTMLButtonElement>(event, 'button');
        if (button?.disabled) return;

        if (button?.hasAttribute('data-open-setup')) {
            void openSetup();
            return;
        }
        if (button?.hasAttribute('data-show-shortcuts')) {
            showShortcuts();
            return;
        }
        if (button?.hasAttribute('data-check-updates')) {
            void checkForUpdates();
            return;
        }
        const tool = button?.dataset.updateTool;
        if (tool) {
            void updateCodingTool(tool);
            return;
        }
        if (button?.hasAttribute('data-settings-restart')) {
            void restartToUpdate();
            return;
        }
        if (!button) {
            // A click on a provider card's header, away from its switch, opens or closes it.
            const head = closest(event, '[data-provider-open]');
            if (head) {
                const id = head.dataset.providerOpen ?? null;
                settingsState.openProvider = settingsState.openProvider === id ? null : id;
                settingsState.entering.provider = settingsState.openProvider;
                settingsState.openMenu = null;
                redrawSettings();
                if (settingsState.openProvider === 'claude_code') void refreshSignIns().catch(() => {});
            }
            return;
        }

        const data = button.dataset;
        if (data.section) return showSection(data.section);
        if (data.sectionLink) return showSection(data.sectionLink);

        const menus: Record<string, string> = {
            dropdownModel: 'model',
            dropdownReviewer: 'reviewer',
            dropdownAddProvider: 'add-provider',
            dropdownSound: 'sound',
            dropdownNeedsYouSound: 'needs-you-sound',
        };
        const menu = data.dropdown ?? Object.entries(menus).find(([attribute]) => data[attribute])?.[1];
        if (menu) {
            settingsState.openMenu = settingsState.openMenu === menu ? null : menu;
            redrawSettings();
            // One at the bottom of the page would open out of sight.
            root.querySelector('.dropdown.open .dropdown-menu')?.scrollIntoView({ block: 'nearest' });
            root.querySelector('.dropdown.open .dropdown-option.selected')?.scrollIntoView({ block: 'nearest' });
            return;
        }
        if (data.modelChoice !== undefined) {
            settingsState.openMenu = null;
            const choice = Settings.parseChoice(data.modelChoice);
            void savePreferences({ ...loaded().preferences, provider: choice.provider, model: choice.model });
            return;
        }
        if (data.reviewerChoice !== undefined) {
            settingsState.openMenu = null;
            void savePreferences({ ...loaded().preferences, reviewer: Settings.parseReviewer(data.reviewerChoice) });
            return;
        }
        const sounds: [SoundPreference, string | undefined][] = [
            ['sound', data.soundChoice],
            ['needs_you_sound', data.needsYouSoundChoice],
        ];
        const picked = sounds.find(([, choice]) => choice !== undefined);
        if (picked) {
            const [key, choice = ''] = picked;
            settingsState.openMenu = null;
            void savePreference(key, choice);
            // Hear what you picked.
            if (choice) call('play_sound', { name: choice }).catch(() => {});
            return;
        }
        if (data.addProvider) return addProvider(data.addProvider).catch(() => {});
        if (data.pref) {
            settingsState.openMenu = null;
            if (Limits.isLimitKey(data.pref) && data.value === Limits.CUSTOM) {
                settingsState.customLimit = data.pref;
                redrawSettings();
                $<HTMLInputElement>(`#custom-limit-${data.pref}`)?.select();
            } else if (data.pref === 'agent_budget' && data.value === Limits.CUSTOM) {
                redrawSettings();
                void pickCustomBudget(loaded().preferences.agent_budget);
            } else if (data.pref === 'delete_archived_after') void pickDeleteArchivedAfter(data.value ?? '');
            else if (data.pref === 'mails_kept') void pickKept('mails', data.value ?? '');
            else if (data.pref === 'webhooks_kept') void pickKept('webhooks', data.value ?? '');
            else void savePreference(data.pref, data.value ?? '');
            return;
        }
        if (data.cancelLimit !== undefined) {
            settingsState.customLimit = null;
            // Cancelled, so what was typed goes too.
            if (button.form) sentForms.add(button.form);
            redrawSettings();
            return;
        }
        if (Look.isSizeKey(data.size)) {
            const key = data.size;
            const now = loaded().preferences[key];
            void savePreference(key, data.step === '0' ? Look.SIZES[key].standard : Look.stepSize(key, now, data.step === '1' ? 1 : -1));
            return;
        }
        if (data.scheduleNew !== undefined || data.scheduleEdit) {
            const shown = loaded().schedules.find((schedule) => schedule.id === data.scheduleEdit);
            const input = shown ? inputOf(shown) : draftSchedule(agentState.projects[0]?.id ?? '', '');
            void editSchedule(input, agentState.projects)
                .then((schedules) => {
                    if (schedules) takeSchedules(schedules);
                })
                .catch(() => {});
            return;
        }
        if (data.scheduleToggle) {
            const shown = loaded().schedules.find((schedule) => schedule.id === data.scheduleToggle);
            if (shown)
                void call<ScheduleView[]>('save_schedule', { schedule: { ...inputOf(shown), on: !shown.on } })
                    .then(takeSchedules)
                    .catch(() => {});
            return;
        }
        if (data.triggerNew !== undefined || data.triggerEdit) {
            const shown = loaded().triggers.find((trigger) => trigger.id === data.triggerEdit);
            const input = shown ? triggerInputOf(shown) : draftTrigger(agentState.projects[0]?.id ?? '');
            void editTrigger(input, agentState.projects)
                .then((triggers) => {
                    if (triggers) takeTriggers(triggers);
                })
                .catch(() => {});
            return;
        }
        if (data.triggerToggle) {
            const shown = loaded().triggers.find((trigger) => trigger.id === data.triggerToggle);
            if (shown)
                void call<TriggerView[]>('save_trigger', { trigger: { ...triggerInputOf(shown), on: !shown.on } })
                    .then(takeTriggers)
                    .catch(() => {});
            return;
        }
        if (data.scheduleRun) {
            // One task per press: a second press while it starts does nothing.
            const id = data.scheduleRun;
            if (startingSchedules.has(id)) return;
            startingSchedules.add(id);
            button.disabled = true;
            void call<AgentView>('run_schedule_now', { id })
                .then(async (started) => {
                    toast(`Started “${started.title}”.`);
                    takeSchedules(await call<ScheduleView[]>('list_schedules'));
                })
                .catch(() => {})
                .finally(() => {
                    startingSchedules.delete(id);
                    button.disabled = false;
                });
            return;
        }
        if (data.newTemplate !== undefined) return void editTemplate(null, { name: '', text: '' });
        if (data.editTemplate) {
            const template = loaded().templates.find((saved) => saved.name === data.editTemplate);
            if (template) void editTemplate(template.name, template);
            return;
        }
        if (data.deleteTemplate) {
            void call<Template[]>('delete_template', { name: data.deleteTemplate })
                .then(takeTemplates)
                .catch(() => {});
            return;
        }
        if (data.togglePref) {
            const key = data.togglePref;
            if (key === 'open_at_login') void setOpenAtLogin(!loaded().open_at_login);
            else if (key === 'coding_agents_mcp') void setCodingAgents(!loaded().preferences.coding_agents_mcp);
            else {
                const values: Record<string, unknown> = loaded().preferences;
                void savePreference(key, !values[key]);
            }
            return;
        }
        if (data.providerEnabled) {
            const provider = findProvider(data.providerEnabled);
            if (provider) changeProvider(provider.id, { enabled: !provider.enabled });
            return;
        }
        if (data.refreshModels) return refreshModels(data.refreshModels);
        if (data.removeKey) return removeProviderKey(data.removeKey).catch(() => {});
        if (data.removeSearchKey) return saveSearchKey(data.removeSearchKey, '').catch(() => {});
        if (data.removePhone) return savePhoneAddress(data.removePhone, '', '').catch(() => {});
        if (data.testPhone !== undefined) return testPhone();
        if (data.removeLinearKey !== undefined) return saveLinearKey('').catch(() => {});
        if (data.removeSentryToken !== undefined) return saveSentryToken('').catch(() => {});
        if (data.removeProvider) return removeProvider(data.removeProvider).catch(() => {});
        if (data.openUrl) return call('open_url', { url: data.openUrl }).catch(() => {});
        if (data.browser === 'install' || data.browser === 'remove') {
            return call<BrowserStatus>(`${data.browser}_browser`)
                .then(showBrowserStatus)
                .catch(() => {});
        }
        if (data.modelFilter) {
            settingsState.modelFilter[data.modelFilter] = data.value ?? 'all';
            redrawSettings();
            return;
        }
        if (data.expandGroup) {
            const key = data.expandGroup;
            if (settingsState.expandedGroups.has(key)) settingsState.expandedGroups.delete(key);
            else settingsState.expandedGroups.add(key);
            renderModelList(key.slice(0, key.indexOf(':')));
            return;
        }
        if (data.reveal) void call('reveal_folder', { which: data.reveal });
        if (data.revealTask) void call('open_agent_in', { id: data.revealTask, target: 'finder' });
        if (data.revealPath) void call('reveal_folder', { which: 'worktree', path: data.revealPath });
        if (button.hasAttribute('data-measure')) void measureTasks();
        if (button.hasAttribute('data-clean-up')) void cleanUpArchived();
        if (data.deleteLeftover) void deleteLeftover(data.deleteLeftover);
        if (data.relaySecurity) pickRelaySecurity(data.relaySecurity);
        if (data.previewSound === 'sound' || data.previewSound === 'needs_you_sound') void call('play_sound', { name: loaded().preferences[data.previewSound] });
    });

    root.addEventListener('submit', (event) => {
        event.preventDefault();
        const form = event.target;
        if (!(form instanceof HTMLFormElement)) return;
        const field = (name: string) => {
            const input = form.elements.namedItem(name);
            return input instanceof HTMLInputElement ? input.value : '';
        };
        const key = field('key').trim();
        const send = (saving: Promise<unknown>) => sending(form, saving);
        if (form.id === 'smtp-port-form') send(applySmtpPort());
        if (form.id === 'branch-prefix-form') send(saveBranchPrefix(field('prefix')));
        if (form.id === 'relay-form') send(saveRelay(form));
        if (form.dataset.keyForm && key) send(saveProviderKey(form.dataset.keyForm, key));
        if (form.dataset.searchKeyForm && key) send(saveSearchKey(form.dataset.searchKeyForm, key));
        if (form.dataset.phoneForm && !field('address').trim() && field('token').trim()) toast('Fill in the user key too.', 'error');
        if (form.dataset.phoneForm && field('address').trim()) send(savePhoneAddress(form.dataset.phoneForm, field('address'), field('token')));
        if (form.dataset.linearKeyForm !== undefined && key) send(saveLinearKey(key));
        if (form.dataset.sentryTokenForm !== undefined && key) send(saveSentryToken(key));
        // These draw Settings again before they answer.
        if (Limits.isLimitKey(form.dataset.limitForm)) {
            sentForms.add(form);
            if (!saveLimit(form.dataset.limitForm, field('amount'))) sentForms.delete(form);
        }
        if (form.dataset.modelForm) {
            sentForms.add(form);
            if (!addCustomModel(form.dataset.modelForm, field('model'))) sentForms.delete(form);
        }
    });

    root.addEventListener('input', (event) => {
        const target = event.target;
        if (!(target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement)) return;
        if (target.form) sentForms.delete(target.form);
        if (target.id === 'settings-instructions') saveTextSoon('instructions', target.value, '#instructions-saved');
        if (target.id === 'settings-writing-instructions') saveTextSoon('writing_instructions', target.value, '#writing-instructions-saved');
        if (target.dataset.modelSearch) {
            settingsState.modelQuery[target.dataset.modelSearch] = target.value;
            renderModelList(target.dataset.modelSearch);
        }
    });

    root.addEventListener('change', (event) => {
        const target = event.target;
        if (!(target instanceof HTMLInputElement)) return;
        const field = target.dataset.providerField;
        if (field === 'name' || field === 'base_url') {
            const value = target.value.trim();
            const provider = findProvider(target.dataset.id);
            if (!provider || provider[field] === value) return;
            if (field === 'name' && !value) {
                target.value = provider.name;
                return;
            }
            target.value = value;
            changeProvider(provider.id, field === 'name' ? { name: value } : { base_url: value }, 'none');
            afterClick(redrawSettings);
            return;
        }
        if (target.dataset.events) {
            void savePreferences(Settings.withEvent(loaded().preferences, target.dataset.events, target.dataset.event, target.checked));
            return;
        }
        if (target.dataset.modelId) {
            const provider = findProvider(target.dataset.providerId);
            const modelId = target.dataset.modelId;
            if (provider) changeProvider(provider.id, { models: Settings.withModel(provider.models, modelId, target.checked) }, 'models');
            return;
        }
        if (target.dataset.modelGroup) {
            const provider = findProvider(target.dataset.providerId);
            const group = provider && Settings.modelGroups(provider.available).find((candidate) => candidate.base === target.dataset.modelGroup);
            if (provider && group) changeProvider(provider.id, { models: Settings.withGroup(provider.models, group, target.checked) }, 'models');
        }
    });

    // Close an open dropdown on a click elsewhere or Escape.
    document.addEventListener('click', (event) => {
        // A click inside a menu redraws it, so its target may already be detached: leave those alone.
        if (settingsState.openMenu && event.target instanceof Node && event.target.isConnected && !closest(event, '.dropdown')) closeMenu();
    });
    document.addEventListener('keydown', (event) => {
        if (event.key === 'Escape') closeMenu();
    });

    // The Claude Code path is found in the background; refresh when the page is opened.
    document.querySelectorAll('.nav-item[data-view="settings"]').forEach((item) =>
        item.addEventListener('click', async () => {
            if (typingInSettings()) return;
            await reloadSettings();
            if (!typingInSettings()) redrawSettings();
            if (settingsState.section === 'storage') refreshStorage();
            void refreshCodeFonts();
        }),
    );
}

/**
 * The coding CLIs are found in the background at launch; fill their paths in once they're
 * known, and tell the model picker which ones it can offer.
 */
async function waitForClaudePath(attempt = 0): Promise<void> {
    if (loaded().claude_path || attempt > 20) return;
    await new Promise((resolve) => setTimeout(resolve, 1000));
    const { claude_path, clis } = await invoke<SettingsView>('get_settings');
    if (!claude_path) return waitForClaudePath(attempt + 1);
    loaded().claude_path = claude_path;
    loaded().clis = clis;
    const path = $('#claude-path');
    if (path) path.textContent = claude_path;
    const typing = document.activeElement && need('#settings').contains(document.activeElement) && document.activeElement.matches('input, textarea');
    if (clis.length && !typing) {
        redrawSettings();
    } else settingsRedrawn();
    announceProviders();
}

/** Check Now: look for a newer Vixen at once. A failure shows its own toast. */
async function checkForUpdates(): Promise<void> {
    settingsState.updateCheck = { checking: true, result: '' };
    redrawSettings();
    try {
        const found = await call<string | null>('check_for_updates');
        // The download it started: shown at once rather than when its event arrives.
        if (found) await refreshUpdateStatus().catch(() => {});
        settingsState.updateCheck = { checking: false, result: checkResult(found) };
    } catch {
        settingsState.updateCheck = { checking: false, result: '' };
    }
    redrawSettings();
}

/** Show the coding CLIs as they are now, redrawing General only, where they are. */
function takeCodingTools(tools: CodingToolView[]): void {
    if (!settingsState.view) return;
    settingsState.view.coding_tools = tools;
    if (settingsState.section === 'general') redrawSettings();
    else settingsRedrawn();
}

/** Update Now beside a coding CLI: how it went shows in its row. A failure to ask shows its own toast. */
async function updateCodingTool(program: string): Promise<void> {
    const before = loaded().coding_tools;
    takeCodingTools(before.map((tool) => (tool.program === program ? { ...tool, standing: 'busy' } : tool)));
    try {
        takeCodingTools(await call<CodingToolView[]>('update_coding_tool', { program }));
    } catch {
        takeCodingTools(before);
    }
}

/** List the fonts for code again, as one may have been installed since. */
async function refreshCodeFonts(): Promise<void> {
    const fonts = await invoke<string[]>('code_fonts').catch(() => settingsState.codeFonts);
    if (fonts.join('\n') === settingsState.codeFonts.join('\n')) return;
    settingsState.codeFonts = fonts;
    if (settingsState.section === 'general') redrawSettings();
}

async function initSettings(): Promise<void> {
    bindSettingsEvents();
    window.addEventListener('vixen:update-changed', () => {
        if (settingsState.section === 'general') redrawSettings();
        else settingsRedrawn();
    });
    await listen<BrowserStatus>('browser-changed', ({ payload }) => showBrowserStatus(payload));
    await listen<CleanUp>('archive-cleaned-up', ({ payload }) => {
        // A banner said so already when Vixen isn't in front.
        if (document.hasFocus()) toast(Settings.cleanedUpText(payload.removed));
        if (settingsState.section === 'storage') refreshStorage();
    });
    await listen('schedules-changed', () => void refreshSchedules().catch(() => {}));
    await listen<CodingToolView[]>('coding-tools-changed', ({ payload }) => takeCodingTools(payload));
    await listen('triggers-changed', () => {
        // Not open yet: it's read afresh then.
        if (settingsState.view)
            void invoke<TriggerView[]>('list_triggers')
                .then(takeTriggers)
                .catch(() => {});
    });
    bindScheduleDialog();
    bindTriggerDialog();
    settingsState.view = await invoke<SettingsView>('get_settings');
    applyLook(loaded().preferences);
    redrawSettings();
    announceProviders();
    void waitForClaudePath();
    void refreshCodeFonts();
    settingsState.dictationLanguages = await invoke<DictationLanguage[]>('dictation_languages').catch(() => []);
    if (settingsState.section === 'general') redrawSettings();
}

// ---- Right-click menus ----------------------------------------------------------------------

ContextMenu.register('.provider-card[data-provider]', (card) => {
    const provider = findProvider(card.dataset.provider);
    if (!provider || !settingsState.view) return [];
    const kind = Settings.kindOf(provider, loaded().provider_kinds);
    const open = settingsState.openProvider === provider.id;
    const toggleOpen = () => {
        settingsState.openProvider = open ? null : provider.id;
        settingsState.entering.provider = settingsState.openProvider;
        redrawSettings();
    };
    return [
        { label: open ? 'Collapse' : 'Show Settings', run: toggleOpen },
        ContextMenu.SEPARATOR,
        { label: 'Refresh Models', hidden: kind.builtin, disabled: Settings.needsKey(kind) && !provider.key_hint, run: () => refreshModels(provider.id) },
        { label: provider.enabled ? 'Switch Off' : 'Switch On', hidden: kind.builtin, run: () => changeProvider(provider.id, { enabled: !provider.enabled }) },
        { label: 'Copy Base URL', hidden: kind.builtin, run: () => copyText(provider.base_url || kind.default_base_url || '') },
        ContextMenu.SEPARATOR,
        { label: 'Remove API Key', hidden: !provider.key_hint, danger: true, run: () => removeProviderKey(provider.id) },
        { label: 'Remove Provider…', hidden: !Settings.isRemovable(provider), danger: true, run: () => removeProvider(provider.id) },
    ];
});

export {
    initSettings,
    keptRowHtml,
    openSettingsSection,
    renderSettingsMail,
    rowHtml,
    savePreference,
    saveShortcuts,
    sectionHtml,
    sending,
    showRowOf,
    takeProviders,
    takeTemplates,
    wholeSectionHtml,
};
