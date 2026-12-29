// The built-in terminal: a shell per agent, in its worktree, in a column beside the
// conversation. Each agent's screen is kept while you look at another, so switching back
// finds it as it was; the shell itself lives in Rust and outlives the screen.
// Uses the helpers app.ts defines (call, invoke, listen, copyText).

import { FitAddon } from '@xterm/addon-fit';
import { Terminal } from '@xterm/xterm';
import { call, copyText, invoke, listen } from './app.ts';
import { ContextMenu } from './context-menu.ts';
import { look } from './look.ts';
import type { AgentRemoved } from './rust/AgentRemoved.ts';
import type { ArchivedTask } from './rust/ArchivedTask.ts';
import type { TerminalExited } from './rust/TerminalExited.ts';
import type { TerminalOutput } from './rust/TerminalOutput.ts';
import { actionPressed } from './actions.ts';
import { inTerminal } from './shortcuts-logic.ts';
import { currentShortcuts } from './shortcuts.ts';
import * as TerminalLogic from './terminal-logic.ts';

type Session = {
    term: Terminal;
    fit: FitAddon;
    /** The element the screen is drawn in, moved into the panel each time it's drawn. */
    host: HTMLDivElement;
    /** idle: no shell yet; starting: asked for one; running; ended: its shell has exited. */
    shell: 'idle' | 'starting' | 'running' | 'ended';
    /** Output that arrived while the shell was starting, written after what it printed before. */
    early: string[];
    /** The size the shell was last told. A change while it starts is told once it runs, or
     *  programs that draw to the width, such as progress bars, overflow the screen. */
    told: { cols: number; rows: number } | null;
};

const sessions = new Map<string, Session>();
const dark = window.matchMedia('(prefers-color-scheme: dark)');

function theme() {
    const style = getComputedStyle(document.documentElement);
    return TerminalLogic.terminalTheme(dark.matches, (name) => style.getPropertyValue(name).trim());
}

/** The font Settings gives the terminal. */
function font(): { fontFamily: string; fontSize: number } {
    return {
        fontFamily: getComputedStyle(document.documentElement).getPropertyValue('--mono').trim() || 'Menlo, monospace',
        fontSize: look().terminalSize,
    };
}

function sessionFor(agentId: string): Session {
    const existing = sessions.get(agentId);
    if (existing) return existing;
    const host = document.createElement('div');
    host.className = 'terminal-screen';
    host.dataset.terminal = agentId;
    const term = new Terminal({
        ...font(),
        lineHeight: 1.2,
        cursorBlink: true,
        scrollback: 5000,
        // ⌥ types characters, such as | and { on many keyboards.
        macOptionIsMeta: false,
        theme: theme(),
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    // A shortcut that works here is Vixen's alone: the shell doesn't get its keys as well.
    term.attachCustomKeyEventHandler((event) => inTerminal(event, currentShortcuts()) === null && !actionPressed(event, true));
    const session: Session = { term, fit, host, shell: 'idle', early: [], told: null };
    term.onData((data) => {
        if (session.shell === 'ended') {
            // Any key starts a new shell once the last one has ended.
            void start(agentId, session);
            return;
        }
        // Typing never shows an error toast: a shell that just ended says so on its screen.
        invoke('write_terminal', { id: agentId, data }).catch(() => {});
    });
    term.onResize(() => tellSize(agentId, session));
    sessions.set(agentId, session);
    return session;
}

async function start(agentId: string, session: Session): Promise<void> {
    if (session.shell === 'starting' || session.shell === 'running') return;
    session.shell = 'starting';
    session.early = [];
    fitNow(session);
    try {
        const { cols, rows } = session.term;
        const shown = await call<string>('open_terminal', { id: agentId, cols, rows });
        session.shell = 'running';
        session.told = { cols, rows };
        tellSize(agentId, session);
        if (shown) session.term.write(shown);
        for (const data of session.early) session.term.write(data);
    } catch {
        // The toast says why; drawing the panel again tries again.
        session.shell = 'idle';
    }
    session.early = [];
}

/** Tell a running shell the screen's size, if it hasn't heard it yet. */
function tellSize(agentId: string, session: Session): void {
    const { cols, rows } = session.term;
    if (session.shell !== 'running' || (session.told?.cols === cols && session.told.rows === rows)) return;
    session.told = { cols, rows };
    invoke('resize_terminal', { id: agentId, cols, rows }).catch(() => {});
}

/** Give the screen the font from Settings and the size of its place, which the shell then hears. */
function fitNow(session: Session): void {
    // A hidden or detached screen has no size to fit to; it's fitted once it shows again.
    if (!session.host.isConnected || session.host.clientWidth === 0) return;
    const { fontFamily, fontSize } = font();
    const { options } = session.term;
    // Setting an option measures the letters again, so only when it changed.
    if (options.fontFamily !== fontFamily) options.fontFamily = fontFamily;
    if (options.fontSize !== fontSize) options.fontSize = fontSize;
    session.fit.fit();
}

const resizes = new ResizeObserver((entries) => {
    for (const entry of entries) {
        const agentId = entry.target instanceof HTMLElement ? entry.target.dataset.terminal : undefined;
        const session = agentId ? sessions.get(agentId) : undefined;
        if (session) fitNow(session);
    }
});

/** Show the agent's terminal in `slot`, starting its shell unless it runs already. */
function mountTerminal(agentId: string, slot: HTMLElement, { focus = false }: { focus?: boolean } = {}): void {
    const session = sessionFor(agentId);
    slot.replaceChildren(session.host);
    if (!session.term.element) session.term.open(session.host);
    resizes.observe(session.host);
    fitNow(session);
    tellSize(agentId, session);
    if (session.shell === 'idle') void start(agentId, session);
    if (focus) session.term.focus();
}

/** Let go of the agent's terminal screen, and stop watching its size. */
function dropSession(agentId: string): void {
    const session = sessions.get(agentId);
    if (!session) return;
    resizes.unobserve(session.host);
    session.term.dispose();
    sessions.delete(agentId);
}

/** Put the keyboard in the agent's terminal, if it's shown. */
function focusTerminal(agentId: string): void {
    sessions.get(agentId)?.term.focus();
}

/** Clear the agent's terminal screen, as ⌘K does in macOS's terminals. */
function clearTerminal(agentId: string): void {
    sessions.get(agentId)?.term.clear();
}

/** End the agent's shell; its screen says so, and a key starts a new one. */
function endShell(agentId: string): void {
    void call('close_terminal', { id: agentId });
}

async function initTerminals(): Promise<void> {
    dark.addEventListener('change', () => {
        for (const session of sessions.values()) session.term.options.theme = theme();
    });
    window.addEventListener('vixen:look-changed', () => sessions.forEach(fitNow));

    ContextMenu.register('.terminal-screen', (screen) => {
        const agentId = screen.dataset.terminal ?? '';
        const session = sessions.get(agentId);
        if (!session) return [];
        const selection = session.term.getSelection();
        return [
            { label: 'Copy', shortcut: '⌘C', disabled: !selection, run: () => copyText(selection) },
            {
                label: 'Paste',
                shortcut: '⌘V',
                run: async () => {
                    session.term.paste(await call<string>('read_clipboard'));
                    session.term.focus();
                },
            },
            { label: 'Select All', shortcut: '⌘A', run: () => session.term.selectAll() },
            ContextMenu.SEPARATOR,
            { label: 'Clear', run: () => session.term.clear() },
            { label: 'End Shell', hidden: session.shell !== 'running', danger: true, run: () => endShell(agentId) },
        ];
    });

    await listen<TerminalOutput>('terminal-output', ({ payload }) => {
        const session = sessions.get(payload.agent_id);
        if (session?.shell === 'starting') session.early.push(payload.data);
        else if (session?.shell === 'running') session.term.write(payload.data);
    });

    await listen<TerminalExited>('terminal-exited', ({ payload }) => {
        const session = sessions.get(payload.agent_id);
        if (!session) return;
        session.shell = 'ended';
        session.term.write('\r\n\x1b[2mThe shell ended. Press any key to start a new one.\x1b[0m\r\n');
    });

    // An archived task's worktree is gone, and so is its shell.
    await listen<AgentRemoved>('agent-removed', ({ payload }) => dropSession(payload.id));
    await listen<ArchivedTask>('agent-archived', ({ payload }) => dropSession(payload.id));
}

export { clearTerminal, endShell, focusTerminal, initTerminals, mountTerminal };
