/**
 * The menu of commands over a message box, open while a command is typed after a slash. The
 * views that have a message box say which agent or project it's for and what running does.
 * Uses call and escapeHtml from app.ts.
 */

import { agentIcons } from './agents.ts';
import { call, escapeHtml } from './app.ts';
import { menuPlacement } from './agents-logic.ts';
import * as Commands from './commands-logic.ts';
import type { ChatCommand } from './rust/ChatCommand.ts';
import type { ModelChoice } from './rust/ModelChoice.ts';
import { SelectMenu } from './select-menu-logic.ts';
import { sendWith } from './sending.ts';
import { markedPieces } from './settings-search-logic.ts';

/** Whose commands a message box offers: an open agent's, or a new task's on the picked model. */
export type CommandsFor = { id: string | null; projectId: string; choice: ModelChoice | null };

/** Most rows the menu draws; typing more finds the rest. */
const MOST_ROWS = 60;

const menuState = {
    /** The message box the menu is open for; null while it's closed. */
    box: null as HTMLTextAreaElement | null,
    /** Whose commands it shows, as a key of `known`. */
    key: '',
    /** Whether it's an open task's message box rather than a new one's. */
    inTask: false,
    index: 0,
    shown: [] as ChatCommand[],
    /** The text the menu was closed on with Escape: it stays closed until that changes. */
    dismissed: null as string | null,
    /** The commands last heard of, shown at once while they're asked for again. */
    known: new Map<string, ChatCommand[]>(),
};

/** The menu's place in a message box's form. */
export function commandMenuHtml(): string {
    return '<div class="command-menu" role="listbox" aria-label="Commands" hidden></div>';
}

function menuOf(box: HTMLTextAreaElement): HTMLElement | null {
    return box.form?.querySelector<HTMLElement>('.command-menu') ?? null;
}

export function closeCommandMenu(): void {
    const { box } = menuState;
    menuState.box = null;
    menuState.shown = [];
    if (!box) return;
    box.removeAttribute('aria-activedescendant');
    const menu = menuOf(box);
    if (menu) menu.hidden = true;
}

/** Open, update or close the menu for what's typed in `box`. */
export function updateCommandMenu(box: HTMLTextAreaElement, target: CommandsFor): void {
    const query = Commands.commandQuery(box.value, box.selectionStart);
    if (box.value !== menuState.dismissed) menuState.dismissed = null;
    if (!query || menuState.dismissed !== null) {
        closeCommandMenu();
        return;
    }
    const key = JSON.stringify(target);
    const opened = menuState.box !== box || menuState.key !== key;
    menuState.box = box;
    menuState.key = key;
    menuState.inTask = target.id !== null;
    menuState.index = 0;
    draw(query);
    // Asked each time it opens, so a skill added meanwhile is there.
    if (opened) void load(key, target);
}

async function load(key: string, target: CommandsFor): Promise<void> {
    // On an error, which call() shows, Vixen's own commands still work.
    const commands = await call<ChatCommand[]>('chat_commands', { ...target }).catch(() => []);
    menuState.known.set(key, commands);
    const { box } = menuState;
    if (!box?.isConnected || menuState.key !== key) return;
    const query = Commands.commandQuery(box.value, box.selectionStart);
    if (!query) return;
    const picked = menuState.shown[menuState.index]?.name;
    draw(query);
    const again = menuState.shown.findIndex((command) => command.name === picked);
    // Only a choice made with the arrows is kept: else the best match is first.
    if (menuState.index > 0) mark(Math.max(0, again));
}

const effortIcon = '<svg viewBox="0 0 24 24"><path d="M4.5 18a9 9 0 1 1 15 0"/><path d="m12 14 4-5"/></svg>';
const contextIcon = '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="M12 3v9h9"/></svg>';

function iconOf(command: ChatCommand): string {
    if (command.kind === 'skill') return agentIcons.layers;
    const icons = new Map([
        ['skills', agentIcons.search],
        ['model', agentIcons.bot],
        ['effort', effortIcon],
        ['plan', agentIcons.template],
        ['btw', agentIcons.chat],
        ['compact', agentIcons.tokens],
        ['context', contextIcon],
    ]);
    return icons.get(command.name) ?? agentIcons.terminal;
}

function rowHtml(command: ChatCommand, index: number, typed: string): string {
    const name = markedPieces(command.name, typed)
        .map((piece) => (piece.hit ? `<mark>${escapeHtml(piece.text)}</mark>` : escapeHtml(piece.text)))
        .join('');
    return `
        <button type="button" role="option" id="command-${index}" class="command-option" data-command="${index}" tabindex="-1" title="${escapeHtml(command.description)}">
            ${iconOf(command)}
            <span class="command-call">
                <span class="command-name">/${name}</span>
                ${command.argument_hint ? `<span class="command-hint">${escapeHtml(command.argument_hint)}</span>` : ''}
            </span>
            <span class="command-description">${escapeHtml(command.description)}</span>
        </button>`;
}

function draw(query: Commands.Query): void {
    const { box, key, known } = menuState;
    const menu = box && menuOf(box);
    if (!box || !menu) return;
    const commands = known.get(key);
    menuState.shown = Commands.matching(Commands.allCommands(commands ?? [], menuState.inTask), query).slice(0, MOST_ROWS);
    const rows = menuState.shown.map((command, index) => rowHtml(command, index, query.text));
    // Once something is typed the best match comes first, whichever kind it is.
    const firstSkill = menuState.shown.findIndex((command) => command.kind === 'skill');
    if (!query.text && firstSkill > 0) {
        rows.splice(firstSkill, 0, '<div class="command-group" role="presentation">Skills</div>');
        rows.unshift('<div class="command-group" role="presentation">Commands</div>');
    }
    const what = query.skillsOnly ? 'skills' : 'commands';
    if (!commands) rows.push(`<div class="command-none"><span class="spinner"></span> Looking for ${query.skillsOnly ? 'skills' : 'more commands'}…</div>`);
    else if (!rows.length)
        rows.push(`<div class="command-none">${query.text ? `No ${what} match “${escapeHtml(query.text)}”.` : 'No skills in this project or your own folder.'}</div>`);
    menu.innerHTML = rows.join('');
    menu.hidden = false;
    place(menu, box);
    mark(menuState.index);
}

/** Over the message box, or under it where that has more room. */
function place(menu: HTMLElement, box: HTMLTextAreaElement): void {
    if (!box.form) return;
    menu.style.maxHeight = '';
    const natural = Math.min(menu.scrollHeight + 2, Number.parseFloat(getComputedStyle(menu).maxHeight) || Number.POSITIVE_INFINITY);
    const { up, maxHeight } = menuPlacement(box.form.getBoundingClientRect(), window.innerHeight, natural);
    menu.classList.toggle('opens-down', !up);
    menu.style.maxHeight = `${maxHeight}px`;
}

function mark(index: number): void {
    const { box } = menuState;
    const menu = box && menuOf(box);
    if (!box || !menu) return;
    menuState.index = index;
    for (const row of menu.querySelectorAll<HTMLElement>('[data-command]')) {
        const marked = Number(row.dataset.command) === index;
        row.classList.toggle('marked', marked);
        row.setAttribute('aria-selected', String(marked));
        if (marked) row.scrollIntoView({ block: 'nearest' });
    }
    // The first command comes with its group's name over it.
    if (index === 0) menu.scrollTop = 0;
    if (menuState.shown.length) box.setAttribute('aria-activedescendant', `command-${index}`);
    else box.removeAttribute('aria-activedescendant');
}

/** Put a command in the message box, ready for what follows it. */
function complete(box: HTMLTextAreaElement, command: ChatCommand): void {
    box.value = `/${command.name} `;
    box.focus();
    box.setSelectionRange(box.value.length, box.value.length);
    // The view keeps the draft and the box's size by this, and updates this menu.
    box.dispatchEvent(new Event('input', { bubbles: true }));
}

/** Pick a command: run it, or put it in the message box for the user to go on. */
function pick(index: number, run: boolean): void {
    const { box, shown } = menuState;
    const command = shown[index];
    if (!box || !command) return;
    if (!run || !Commands.runsAtOnce(command, box.value) || Commands.ownAction(`/${command.name}`) === 'skills') {
        complete(box, command);
        return;
    }
    box.value = `/${command.name}`;
    closeCommandMenu();
    box.form?.requestSubmit();
}

/** Take a key pressed in the message box while the menu is open. Whether the menu used it. */
export function commandMenuKey(event: KeyboardEvent): boolean {
    const { box, shown, index } = menuState;
    if (!box || event.target !== box || event.isComposing) return false;
    const key = Commands.menuKey(event, shown.length, sendWith());
    if (!key) return false;
    if (key === 'close') {
        menuState.dismissed = box.value;
        closeCommandMenu();
    } else if (key === 'next' || key === 'previous') {
        mark(SelectMenu.step(event.key, index, shown.length) ?? 0);
    } else {
        pick(index, key === 'run');
    }
    event.preventDefault();
    return true;
}

/** Open the menu again on what `box` holds, also when it was closed with Escape. */
export function reopenCommandMenu(box: HTMLTextAreaElement, target: CommandsFor): void {
    menuState.dismissed = null;
    box.focus();
    box.setSelectionRange(box.value.length, box.value.length);
    updateCommandMenu(box, target);
}

export function initCommands(): void {
    document.addEventListener('mousedown', (event) => {
        if (!menuState.box || !(event.target instanceof Element)) return;
        // Pressing the mouse in the menu would take the focus from the message box.
        if (event.target.closest('.command-menu')) event.preventDefault();
        else if (event.target !== menuState.box) closeCommandMenu();
    });
    // One row stands out at a time: the pointer takes the mark along.
    document.addEventListener('mousemove', (event) => {
        if (!menuState.box || !(event.target instanceof Element)) return;
        const row = event.target.closest<HTMLElement>('.command-menu [data-command]');
        if (row && Number(row.dataset.command) !== menuState.index) mark(Number(row.dataset.command));
    });
    // Before the page's own click handlers, and kept from them: a click outside the model menu
    // closes it, and this one may just have opened it.
    document.addEventListener(
        'click',
        (event) => {
            const row = event.target instanceof Element ? event.target.closest<HTMLElement>('.command-menu [data-command]') : null;
            if (!row) return;
            event.stopPropagation();
            pick(Number(row.dataset.command), true);
        },
        true,
    );
}
