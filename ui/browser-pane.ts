// The browser pane: a task's app beside its conversation, to use and to comment on. The page runs
// in Vixen's headless Chrome; here it's a picture that is kept up to date, with the user's mouse
// and keys passed on. Each task's pane is kept while another task shows. agents.ts places it.
//
// What always holds:
// - Each pane asks for one new picture at a time, and only while it's in sight.
// - An answer for a page opened before the present one is dropped (`turn`).
// - Comments are sent once, and only the ones that were sent leave the list.

import { call, copyText, escapeHtml, invoke, listen, toast } from './app.ts';
import * as Pane from './browser-pane-logic.ts';
import { ContextMenu } from './context-menu.ts';
import type { AgentRemoved } from './rust/AgentRemoved.ts';
import type { ArchivedTask } from './rust/ArchivedTask.ts';
import type { BrowserStatus } from './rust/BrowserStatus.ts';
import type { BrowserStep } from './rust/BrowserStep.ts';
import type { BrowserView } from './rust/BrowserView.ts';
import type { Device } from './rust/Device.ts';
import type { PageInput } from './rust/PageInput.ts';
import type { PickedElement } from './rust/PickedElement.ts';
import { sendsMessage } from './sending.ts';
import { shortcutTitle } from './shortcuts.ts';

type Session = {
    id: string;
    open: boolean;
    /** Everything drawn, moved into the panel each time it's drawn. */
    host: HTMLElement;
    /** Goes up each time a page is opened from here. */
    turn: number;
    /** new: nothing opened yet; opening: on its way; ready: there's a tab; failed: `problem` says why. */
    phase: 'new' | 'no-browser' | 'opening' | 'ready' | 'failed';
    problem: string;
    /** The address being opened, to try again. */
    wanted: string | null;
    /** When the page last answered. */
    answered: number;
    /** The page gets the keyboard once it's there. */
    wantsKeys: boolean;
    /** The address is being typed. */
    typing: boolean;
    /** A button went down on the page and not up yet. */
    pressed: boolean;
    /** What the page looked like last. */
    view: BrowserView | null;
    following: boolean;
    /** The width the page is laid out for; null is the pane's. */
    width: number | null;
    /** The size the page was last told, as text. */
    told: string;
    resizing: boolean;
    picking: boolean;
    /** The element under the pointer while picking. */
    hovered: PickedElement | null;
    /** Where to look for it next, while an answer is on its way. */
    looking: boolean;
    lookNext: { x: number; y: number } | null;
    /** The comment being written. */
    draft: Pane.PageComment | null;
    comments: Pane.PageComment[];
    sending: boolean;
    input: (input: PageInput) => void;
};

/** A page that hasn't been looked at for this long, in milliseconds, may have been closed. */
const ASLEEP = 60_000;

const sessions = new Map<string, Session>();
let status: BrowserStatus | null = null;

const icons = {
    back: '<svg viewBox="0 0 24 24"><path d="m14 6-6 6 6 6"/></svg>',
    forward: '<svg viewBox="0 0 24 24"><path d="m10 6 6 6-6 6"/></svg>',
    reload: '<svg viewBox="0 0 24 24"><path d="M20 12a8 8 0 1 1-2.3-5.7L20 8.6"/><path d="M20 4v4.6h-4.6"/></svg>',
    stop: '<svg viewBox="0 0 24 24"><path d="M7 7l10 10M17 7 7 17"/></svg>',
    size: '<svg viewBox="0 0 24 24"><rect x="3" y="5" width="12" height="14" rx="2"/><rect x="17" y="9" width="4" height="10" rx="1.5"/></svg>',
    pick: '<svg viewBox="0 0 24 24"><path d="M5 5h14a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-8l-5 4v-4H5a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2ZM12 8v6M9 11h6"/></svg>',
    outside: '<svg viewBox="0 0 24 24"><path d="M14 4h6v6M20 4l-9 9M18 14v4a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h4"/></svg>',
    globe: '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c2.5 2.6 3.8 5.6 3.8 9s-1.3 6.4-3.8 9c-2.5-2.6-3.8-5.6-3.8-9S9.5 5.6 12 3Z"/></svg>',
    cross: '<svg viewBox="0 0 24 24"><path d="M6 6l12 12M18 6 6 18"/></svg>',
};

/** The part of a pane that is always drawn. */
function part<T extends HTMLElement = HTMLElement>(session: Session, name: string): T {
    const found = session.host.querySelector<T>(`[data-part="${name}"]`);
    if (!found) throw new Error(`The browser pane has no ${name}`);
    return found;
}

function hostHtml(): string {
    const button = (action: string, icon: string, title: string) => `<button type="button" class="icon-button" data-pane="${action}" title="${title}">${icon}</button>`;
    return `
        <header class="browser-head">
            ${button('back', icons.back, 'Back')}
            ${button('forward', icons.forward, 'Forward')}
            ${button('reload', icons.reload, 'Reload (⌘R)')}
            <label class="browser-field">${icons.globe}<input class="browser-address" data-part="address" aria-label="Address" placeholder="Address or /path" spellcheck="false" autocomplete="off"></label>
            ${button('size', icons.size, 'Page width')}
            ${button('pick', icons.pick, 'Comment on an element')}
            ${button('outside', icons.outside, 'Open in your browser')}
            <span class="browser-divider"></span>
            <button type="button" class="icon-button" data-action="toggle-browser" ${shortcutTitle('Hide the browser', 'browser')}>${icons.cross}</button>
        </header>
        <div class="browser-stage" data-part="stage">
            <div class="browser-page" data-part="page" hidden>
                <img alt="" draggable="false" data-part="picture">
                <div class="browser-outline" data-part="outline" hidden><span data-part="label"></span></div>
                <textarea class="browser-keys" data-part="keys" aria-label="The page" autocomplete="off" autocorrect="off" autocapitalize="off" spellcheck="false"></textarea>
            </div>
            <div class="browser-note" data-part="note" hidden></div>
            <form class="browser-dialog" data-part="dialog" hidden></form>
        </div>
        <footer class="browser-comments" data-part="comments" hidden></footer>`;
}

function sessionFor(id: string): Session {
    const existing = sessions.get(id);
    if (existing) return existing;
    const host = document.createElement('div');
    host.className = 'browser-host';
    host.dataset.browserPane = id;
    host.innerHTML = hostHtml();
    const session: Session = {
        id,
        open: false,
        host,
        turn: 0,
        phase: 'new',
        problem: '',
        wanted: null,
        answered: 0,
        wantsKeys: false,
        typing: false,
        pressed: false,
        view: null,
        following: false,
        width: null,
        told: '',
        resizing: false,
        picking: false,
        hovered: null,
        looking: false,
        lookNext: null,
        draft: null,
        comments: [],
        sending: false,
        input: Pane.inOrder((inputs) => invoke('use_browser_pane', { id, inputs })),
    };
    sessions.set(id, session);
    listenTo(session);
    return session;
}

/** Whether task `id`'s browser pane shows beside its conversation. */
export function browserIsOpen(id: string): boolean {
    return sessions.get(id)?.open ?? false;
}

export function setBrowserOpen(id: string, open: boolean): void {
    if (open || sessions.has(id)) sessionFor(id).open = open;
}

/** Show task `id`'s browser pane in `slot`, opening its app the first time. */
export function mountBrowser(id: string, slot: HTMLElement): void {
    const session = sessionFor(id);
    slot.replaceChildren(session.host);
    sizes.observe(part(session, 'stage'));
    draw(session);
    if (session.phase === 'new' || (session.phase === 'no-browser' && status?.version)) void openPage(session, session.wanted);
    else void follow(session);
}

/** Gives the keyboard back to what has it in a pane, once the task is drawn again; null when no pane has it. */
export function focusedInBrowser(): (() => void) | null {
    const active = document.activeElement;
    if (!(active instanceof HTMLElement) || !active.closest('.browser-host')) return null;
    const session = [...sessions.values()].find((candidate) => candidate.host.contains(active));
    const address = session && active === part(session, 'address') && session.typing ? part<HTMLInputElement>(session, 'address') : null;
    const typed = address && { text: address.value, start: address.selectionStart, end: address.selectionEnd };
    return () => {
        if (!active.isConnected) return;
        // Taken off the page for a moment, the field may have let go of what was typed.
        if (session && address && typed) {
            session.typing = true;
            address.value = typed.text;
        }
        active.focus({ preventScroll: true });
        if (address && typed) address.setSelectionRange(typed.start, typed.end);
    };
}

/** Put the keyboard on the page of task `id`'s pane. */
export function focusBrowser(id: string): void {
    const session = sessions.get(id);
    if (!session) return;
    session.wantsKeys = true;
    giveKeys(session);
}

/** Give the page the keyboard it was promised, unless the user went on elsewhere. */
function giveKeys(session: Session): void {
    if (!session.wantsKeys || part(session, 'page').hidden) return;
    session.wantsKeys = false;
    if (!document.activeElement || document.activeElement === document.body) part(session, 'keys').focus({ preventScroll: true });
}

/** Where to go to have the page back: what was asked for, what it showed, or else the app. */
function addressAgain(session: Session): string {
    return session.wanted ?? (session.view?.url || '/');
}

function inSight(session: Session): boolean {
    return !document.hidden && session.host.isConnected && part(session, 'stage').clientWidth > 0;
}

/** The size to lay the page out for now. */
function layoutOf(session: Session): Pane.Size & { scale: number } {
    const { clientWidth, clientHeight } = part(session, 'stage');
    return Pane.layout(session.width, { width: clientWidth || 600, height: clientHeight || 700 });
}

/** What the page shows on, and the size to tell it. */
function screenOf(session: Session): Pane.Size & { device: Device } {
    const { width, height } = layoutOf(session);
    return { width, height, device: Pane.deviceAt(session.width) };
}

/** Open `url` in the pane; null is the page it had, or else the task's app. */
async function openPage(session: Session, url: string | null): Promise<void> {
    const turn = ++session.turn;
    session.phase = 'opening';
    session.wanted = url;
    session.picking = false;
    session.hovered = null;
    draw(session);
    try {
        status ??= await invoke<BrowserStatus>('browser_status');
        if (turn !== session.turn) return;
        if (!status.version) {
            session.phase = 'no-browser';
            draw(session);
            return;
        }
        const screen = screenOf(session);
        session.told = JSON.stringify(screen);
        await invoke('open_browser_pane', { id: session.id, url, ...screen });
        if (turn !== session.turn) return;
        session.phase = 'ready';
        session.view = null;
        session.wanted = null;
        session.answered = Date.now();
        draw(session);
        fit(session);
        void follow(session);
    } catch (error) {
        if (turn !== session.turn) return;
        fail(session, error);
    }
}

function fail(session: Session, error: unknown): void {
    session.phase = 'failed';
    session.problem = error instanceof Error ? error.message : String(error);
    draw(session);
}

/** Keep the picture up to date for as long as the pane is in sight. */
async function follow(session: Session): Promise<void> {
    if (session.following) return;
    session.following = true;
    let turn = session.turn;
    try {
        while (session.phase === 'ready' && inSight(session)) {
            turn = session.turn;
            const view = await invoke<BrowserView>('look_at_browser_pane', { id: session.id, seen: session.view?.version ?? 0, frame: session.view?.frame ?? 0 });
            if (turn !== session.turn) continue;
            session.answered = Date.now();
            const before = session.view;
            session.view = view;
            if (view.image) part<HTMLImageElement>(session, 'picture').src = `data:image/jpeg;base64,${view.image}`;
            // The picture shows it; no need to keep it twice.
            view.image = null;
            // Another page: what was under the pointer is gone.
            if (before && before.url !== view.url) session.hovered = null;
            drawPage(session);
            giveKeys(session);
            if (JSON.stringify(before?.dialog ?? null) !== JSON.stringify(view.dialog)) drawDialog(session);
        }
    } catch (error) {
        // Out of sight for long, the page was closed to save memory: open it again.
        if (turn === session.turn) {
            if (Date.now() - session.answered > ASLEEP) void openPage(session, addressAgain(session));
            else fail(session, error);
        }
    } finally {
        session.following = false;
    }
    // A page opened while the last answer for the one before it was on its way.
    if (turn !== session.turn && session.phase === 'ready' && inSight(session)) void follow(session);
}

/** Tell the page the size it has now. One at a time, so the last one told is the last one meant. */
function fit(session: Session): void {
    if (session.phase !== 'ready' || session.resizing || !inSight(session)) return;
    const screen = screenOf(session);
    const told = JSON.stringify(screen);
    if (told === session.told) return;
    session.told = told;
    session.resizing = true;
    invoke('resize_browser_pane', { id: session.id, ...screen })
        .catch(() => {})
        .finally(() => {
            session.resizing = false;
            fit(session);
        });
}

const sizes = new ResizeObserver((entries) => {
    for (const entry of entries) {
        const host = entry.target.closest<HTMLElement>('[data-browser-pane]');
        const session = sessions.get(host?.dataset.browserPane ?? '');
        if (!session) continue;
        drawPage(session);
        fit(session);
        // Back in sight, from another view of Vixen.
        void follow(session);
    }
});

// ---- Drawing ----------------------------------------------------------------------

function draw(session: Session): void {
    drawNote(session);
    drawPage(session);
    drawDialog(session);
    drawComments(session);
}

/** The page's picture, and what's around it that follows the page. */
function drawPage(session: Session): void {
    const { view } = session;
    const { scale } = layoutOf(session);
    const page = part(session, 'page');
    page.hidden = session.phase !== 'ready' || !view?.frame;
    page.classList.toggle('picking', session.picking);
    if (view?.frame) {
        page.style.width = `${view.width * scale}px`;
        page.style.height = `${view.height * scale}px`;
    }
    const address = part<HTMLInputElement>(session, 'address');
    // What's being typed stays. One on its way, or that didn't open, shows rather than the page before it.
    const at = session.wanted ?? view?.url;
    if (at && !session.typing) address.value = Pane.shortAddress(at);
    const loading = session.phase === 'opening' || (session.phase === 'ready' && !!view?.loading);
    session.host.classList.toggle('loading', loading);
    const reload = session.host.querySelector<HTMLButtonElement>('[data-pane="reload"], [data-pane="stop"]');
    const wanted = session.phase === 'ready' && loading ? 'stop' : 'reload';
    if (reload && reload.dataset.pane !== wanted) {
        reload.dataset.pane = wanted;
        reload.title = wanted === 'stop' ? 'Stop loading' : 'Reload (⌘R)';
        reload.innerHTML = icons[wanted];
    }
    for (const action of ['back', 'forward', 'pick', 'outside']) {
        const button = session.host.querySelector<HTMLButtonElement>(`[data-pane="${action}"]`);
        if (button) button.disabled = session.phase !== 'ready' || !view?.url;
    }
    const size = session.host.querySelector<HTMLElement>('[data-pane="size"]');
    size?.classList.toggle('active', session.width !== null);
    if (size) size.title = `Page width: ${Pane.WIDTHS.find(({ width }) => width === session.width)?.label ?? ''}`;
    page.classList.toggle('sized', session.width !== null);
    const pick = session.host.querySelector('[data-pane="pick"]');
    pick?.classList.toggle('active', session.picking);
    pick?.setAttribute('aria-pressed', String(session.picking));
    drawOutline(session);
}

/** The outline around the element pointed at, or the one being commented on. */
function drawOutline(session: Session): void {
    const scale = Pane.pointScale(layoutOf(session).scale, session.view);
    const element = session.draft?.element ?? (session.picking ? session.hovered : null);
    const outline = part(session, 'outline');
    outline.hidden = !element;
    if (!element) return;
    outline.style.left = `${element.x * scale}px`;
    outline.style.top = `${element.y * scale}px`;
    outline.style.width = `${element.width * scale}px`;
    outline.style.height = `${element.height * scale}px`;
    // Its name goes inside when there's no room above.
    outline.classList.toggle('at-top', element.y * scale < 22);
    part(session, 'label').textContent = element.label;
}

/** What stands in the page's place while there is none. */
function drawNote(session: Session): void {
    const note = part(session, 'note');
    note.hidden = session.phase === 'ready';
    if (session.phase === 'opening') note.innerHTML = '<span class="spinner"></span><div>Opening the page…</div>';
    if (session.phase === 'failed') {
        note.innerHTML = `
            <div class="browser-problem">${escapeHtml(session.problem)}</div>
            <button type="button" class="button" data-pane="retry">Try Again</button>`;
    }
    if (session.phase === 'no-browser') {
        const downloading = status?.downloading ?? null;
        note.innerHTML =
            downloading === null
                ? `<div>${escapeHtml(status?.error ?? 'Vixen’s browser is a separate download of about 100 MB.')}</div>
                   <button type="button" class="button button-primary" data-pane="download">Download Browser</button>`
                : `<span class="spinner"></span><div>Downloading the browser… ${downloading}%</div>`;
    }
}

/** The page's own dialog, which it waits on. */
function drawDialog(session: Session): void {
    const form = part(session, 'dialog');
    const shown = JSON.stringify((session.phase === 'ready' && session.view?.dialog) || null);
    // Drawn already: an answer being typed stays.
    if (form.dataset.shown === shown) return;
    form.dataset.shown = shown;
    const dialog = session.phase === 'ready' ? session.view?.dialog : null;
    form.hidden = !dialog;
    if (!dialog) {
        form.innerHTML = '';
        return;
    }
    const leaving = dialog.kind === 'beforeunload';
    form.innerHTML = `
        <div class="browser-dialog-text">${escapeHtml(leaving ? 'Leave this page? Changes you made may be lost.' : dialog.message)}</div>
        ${dialog.kind === 'prompt' ? `<input class="input" name="answer" aria-label="Answer" value="${escapeHtml(dialog.text)}">` : ''}
        <div class="browser-dialog-buttons">
            ${dialog.kind === 'alert' ? '' : `<button type="button" class="button" data-pane="dialog-cancel">${leaving ? 'Stay' : 'Cancel'}</button>`}
            <button type="submit" class="button button-primary">${leaving ? 'Leave' : 'OK'}</button>
        </div>`;
    // Not from under the user's hands: typing on elsewhere, the next space or Enter would answer it.
    const active = document.activeElement;
    if (!active || active === document.body || session.host.contains(active)) form.querySelector<HTMLElement>('input, [type="submit"]')?.focus();
}

/** The comments to send, and the one being written. */
function drawComments(session: Session): void {
    const footer = part(session, 'comments');
    const { comments, draft } = session;
    footer.hidden = !draft && !comments.length;
    const list = comments.map(
        ({ element, text }, index) => `
            <div class="diff-comment"><span><span class="diff-stray-line mono">${escapeHtml(element.label)}</span>${escapeHtml(text)}</span><button type="button" class="link-button" data-pane-remove="${index}">Remove</button></div>`,
    );
    const editor = draft
        ? `<div class="diff-comment-editor">
                <span class="diff-stray-line mono">${escapeHtml(draft.element.label)}</span>
                <textarea class="input" data-part="comment" rows="2" aria-label="Comment" placeholder="What should the agent change here?">${escapeHtml(draft.text)}</textarea>
                <div class="diff-comment-actions">
                    <button type="button" class="button button-ghost" data-pane="cancel-comment">Cancel</button>
                    <button type="button" class="button button-primary" data-pane="add-comment">Add comment</button>
                </div>
            </div>`
        : `<div class="diff-comment-actions">
                <button type="button" class="button button-primary" data-pane="send-comments" ${session.sending ? 'disabled' : ''}>Send ${comments.length === 1 ? 'comment' : `${comments.length} comments`}</button>
            </div>`;
    footer.innerHTML = `${list.length ? `<div class="browser-comment-list">${list.join('')}</div>` : ''}${editor}`;
}

// ---- Commenting ---------------------------------------------------------------------

/** Look up the element at a place: one question at a time, then the newest place asked for. */
async function hover(session: Session, at: { x: number; y: number }): Promise<void> {
    session.lookNext = at;
    if (session.looking) return;
    session.looking = true;
    while (session.lookNext && session.picking) {
        const { x, y } = session.lookNext;
        session.lookNext = null;
        const { turn } = session;
        const element = await invoke<PickedElement | null>('inspect_browser_pane', { id: session.id, x, y }).catch(() => null);
        if (turn === session.turn && session.picking) {
            session.hovered = element;
            drawOutline(session);
        }
    }
    session.looking = false;
}

/** Write a comment on the element at a place. */
async function commentAt(session: Session, { x, y }: { x: number; y: number }): Promise<void> {
    const { turn } = session;
    const element = await call<PickedElement | null>('inspect_browser_pane', { id: session.id, x, y });
    if (!element || turn !== session.turn) return;
    session.picking = false;
    // One being written on another element keeps its text.
    session.draft = { element, text: session.draft?.text ?? '', picture: outlined(session, element) };
    drawPage(session);
    drawComments(session);
    part(session, 'comment').focus();
}

/** The page as it looks now, with `element` outlined. */
function outlined(session: Session, element: PickedElement): Pane.Picture | null {
    const picture = part<HTMLImageElement>(session, 'picture');
    const { view } = session;
    const canvas = document.createElement('canvas');
    canvas.width = picture.naturalWidth;
    canvas.height = picture.naturalHeight;
    const context = canvas.getContext('2d');
    if (!context || !view?.width || !canvas.width) return null;
    context.drawImage(picture, 0, 0);
    const scale = Pane.pointScale(canvas.width / view.width, view);
    context.strokeStyle = '#ff2d78';
    context.lineWidth = 3 * scale;
    context.strokeRect(element.x * scale, element.y * scale, element.width * scale, element.height * scale);
    const data = canvas.toDataURL('image/jpeg', 0.8).split(',')[1];
    return data ? { media_type: 'image/jpeg', data } : null;
}

function addComment(session: Session): void {
    const { draft } = session;
    if (!draft) return;
    if (draft.text.trim()) session.comments = [...session.comments, { ...draft, text: draft.text.trim() }];
    session.draft = null;
    drawPage(session);
    drawComments(session);
    session.host.querySelector<HTMLElement>('[data-pane="send-comments"]')?.focus();
}

async function sendComments(session: Session): Promise<void> {
    if (session.sending || !session.comments.length) return;
    session.sending = true;
    const { comments } = session;
    drawComments(session);
    try {
        await call('send_to_agent', { id: session.id, text: Pane.commentsMessage(comments), images: Pane.picturesOf(comments).pictures });
        // Only the ones sent: a comment added meanwhile waits for the next Send.
        session.comments = session.comments.filter((comment) => !comments.includes(comment));
    } catch {
        // The toast says why; they stay to send again.
    }
    session.sending = false;
    drawComments(session);
}

// ---- The user's mouse and keys --------------------------------------------------------

/** Where on the page an event is. */
function placeOf(session: Session, event: MouseEvent): { x: number; y: number } {
    const box = part(session, 'page').getBoundingClientRect();
    const scale = Pane.pointScale(layoutOf(session).scale, session.view);
    return { x: (event.clientX - box.left) / scale, y: (event.clientY - box.top) / scale };
}

function step(session: Session, to: BrowserStep): void {
    invoke('step_browser_pane', { id: session.id, step: to }).catch((error: unknown) => fail(session, error));
}

function reload(session: Session): void {
    if (session.phase === 'ready') step(session, 'reload');
    else void openPage(session, addressAgain(session));
}

function answerDialog(session: Session, accept: boolean): void {
    const text = part(session, 'dialog').querySelector('input')?.value ?? '';
    void call('answer_page_dialog', { id: session.id, accept, text });
    part(session, 'keys').focus();
}

function togglePicking(session: Session): void {
    session.picking = !session.picking;
    session.hovered = null;
    drawPage(session);
    part(session, 'keys').focus();
}

function openSizes(session: Session, button: HTMLElement): void {
    const box = button.getBoundingClientRect();
    ContextMenu.open(
        box.left,
        box.bottom + 4,
        Pane.WIDTHS.map(({ label, width }) => ({
            label,
            checked: session.width === width,
            run: () => {
                session.width = width;
                drawPage(session);
                fit(session);
            },
        })),
    );
}

async function download(): Promise<void> {
    try {
        status = await call<BrowserStatus>('install_browser');
    } catch {
        // The pane says why, from the status that came with it.
        return;
    }
    openWaiting();
}

/** The browser is there: open the panes that waited for it. */
function openWaiting(): void {
    if (!status?.version || status.downloading !== null) return;
    sessions.forEach((session) => {
        if (session.phase === 'no-browser' && inSight(session)) void openPage(session, session.wanted);
    });
}

function press(session: Session, action: string, button: HTMLElement): void {
    switch (action) {
        case 'back':
        case 'forward':
        case 'stop':
            step(session, action);
            break;
        case 'reload':
        case 'retry':
            reload(session);
            break;
        case 'size':
            openSizes(session, button);
            break;
        case 'pick':
            togglePicking(session);
            break;
        case 'outside':
            void call('open_url', { url: session.view?.url });
            break;
        case 'download':
            void download();
            break;
        case 'dialog-cancel':
            answerDialog(session, false);
            break;
        case 'cancel-comment':
            session.draft = null;
            drawPage(session);
            drawComments(session);
            break;
        case 'add-comment':
            addComment(session);
            break;
        case 'send-comments':
            void sendComments(session);
            break;
    }
}

function listenTo(session: Session): void {
    const { host } = session;
    const page = part(session, 'page');
    const keys = part<HTMLTextAreaElement>(session, 'keys');

    host.addEventListener('click', (event) => {
        const button = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-pane], [data-pane-remove]') : null;
        if (!button) return;
        if (button.dataset.paneRemove) {
            session.comments = session.comments.filter((_, index) => index !== Number(button.dataset.paneRemove));
            drawComments(session);
        } else press(session, button.dataset.pane ?? '', button);
    });
    const address = part<HTMLInputElement>(session, 'address');
    address.addEventListener('input', () => {
        session.typing = true;
    });
    // Given back the keyboard while an address is typed, the next key mustn't replace it.
    address.addEventListener('focus', () => {
        if (!session.typing) address.select();
    });
    address.addEventListener('blur', () => {
        session.typing = false;
        drawPage(session);
    });
    part(session, 'dialog').addEventListener('submit', (event) => {
        event.preventDefault();
        answerDialog(session, true);
    });
    host.addEventListener('input', (event) => {
        // The task's own boxes are none of this pane's, and the other way round.
        event.stopPropagation();
        if (event.target instanceof HTMLTextAreaElement && event.target.dataset.part === 'comment' && session.draft) session.draft.text = event.target.value;
    });
    host.addEventListener('keydown', (event) => {
        // Vixen's shortcuts have ⌘; every other key is for what has the keyboard here.
        if (!event.metaKey) event.stopPropagation();
        if (event.key === 'Escape' && event.target === address) {
            event.preventDefault();
            address.blur();
            keys.focus({ preventScroll: true });
            return;
        }
        if (event.key === 'Escape' && (session.picking || (session.draft && event.target !== keys))) {
            event.preventDefault();
            if (session.picking) togglePicking(session);
            else press(session, 'cancel-comment', host);
            return;
        }
        if (event.metaKey && !event.shiftKey && !event.altKey && event.key.toLowerCase() === 'r') {
            event.preventDefault();
            event.stopPropagation();
            reload(session);
            return;
        }
        if (!(event.target instanceof HTMLElement)) return;
        if (event.target.dataset.part === 'comment' && sendsMessage(event)) {
            event.preventDefault();
            addComment(session);
            return;
        }
        if (event.isComposing || event.key !== 'Enter' || event.shiftKey) return;
        if (event.target.dataset.part === 'address') {
            event.preventDefault();
            const { value } = address;
            if (!value.trim()) return;
            session.typing = false;
            address.blur();
            session.wantsKeys = true;
            void openPage(session, value);
        }
    });

    const mouse = (event: MouseEvent, action: 'down' | 'move' | 'up'): void => {
        const { x, y } = placeOf(session, event);
        const button = action === 'move' ? Pane.heldButton(event.buttons) : Pane.buttonName(event.button);
        session.input({ kind: 'mouse', action, x, y, button, buttons: event.buttons, clicks: action === 'move' ? 0 : event.detail || 1, modifiers: Pane.modifiers(event) });
    };
    page.addEventListener('pointerdown', (event) => {
        // The right button is for Vixen's menu.
        if (event.button === 2) return;
        // A drag out of the page still ends there.
        page.setPointerCapture(event.pointerId);
    });
    page.addEventListener('mousedown', (event) => {
        if (event.button === 2) return;
        // The keyboard goes to the page.
        event.preventDefault();
        keys.focus({ preventScroll: true });
        if (session.picking) {
            void commentAt(session, placeOf(session, event)).catch(() => {});
            return;
        }
        session.pressed = true;
        mouse(event, 'down');
    });
    page.addEventListener('mouseup', (event) => {
        // The click that picked an element was never the page's.
        if (event.button === 2 || !session.pressed) return;
        session.pressed = false;
        mouse(event, 'up');
    });
    page.addEventListener('mousemove', (event) => {
        if (session.picking) void hover(session, placeOf(session, event));
        else mouse(event, 'move');
    });
    page.addEventListener(
        'wheel',
        (event) => {
            event.preventDefault();
            const lines = event.deltaMode === WheelEvent.DOM_DELTA_LINE ? 16 : 1;
            session.input({ kind: 'wheel', ...placeOf(session, event), dx: event.deltaX * lines, dy: event.deltaY * lines, modifiers: Pane.modifiers(event) });
        },
        { passive: false },
    );

    const key = (event: KeyboardEvent, down: boolean): void => {
        const inputs = event.defaultPrevented || session.picking ? null : Pane.keyInputs(event, down);
        if (!inputs) return;
        event.preventDefault();
        event.stopPropagation();
        inputs.forEach(session.input);
    };
    keys.addEventListener('keydown', (event) => {
        const letter = event.metaKey && !event.shiftKey && !event.altKey && !event.ctrlKey ? event.key.toLowerCase() : '';
        if (letter === 'c' || letter === 'x') {
            event.preventDefault();
            event.stopPropagation();
            void copyFromPage(session, letter === 'x').catch(() => {});
        } else key(event, true);
    });
    keys.addEventListener('keyup', (event) => key(event, false));
    // Text that came without keys of its own: composed, dictated or picked from the emoji panel.
    const typed = (): void => {
        const { value } = keys;
        keys.value = '';
        if (value) session.input({ kind: 'text', text: value });
    };
    keys.addEventListener('input', (event) => {
        if (!(event instanceof InputEvent && event.isComposing)) typed();
    });
    keys.addEventListener('compositionend', () => setTimeout(typed));
    keys.addEventListener('paste', (event) => {
        event.preventDefault();
        event.stopPropagation();
        const text = event.clipboardData?.getData('text/plain') ?? '';
        if (text) session.input({ kind: 'text', text });
    });
    // From the Edit menu. It offers them only when the page says there's something to copy.
    for (const kind of ['beforecopy', 'beforecut']) keys.addEventListener(kind, (event) => event.preventDefault());
    for (const kind of ['copy', 'cut'] as const) {
        keys.addEventListener(kind, (event) => {
            event.preventDefault();
            event.stopPropagation();
            void copyFromPage(session, kind === 'cut').catch(() => {});
        });
    }
}

async function copyFromPage(session: Session, cut: boolean): Promise<void> {
    if (await call<boolean>('copy_from_browser_pane', { id: session.id, cut })) toast('Copied to clipboard');
}

/** The task is gone, and so are its page and its cookies. */
function drop(id: string): void {
    const session = sessions.get(id);
    if (!session) return;
    session.turn++;
    sizes.unobserve(part(session, 'stage'));
    sessions.delete(id);
    invoke('close_browser_pane', { id }).catch(() => {});
}

export async function initBrowserPane(): Promise<void> {
    ContextMenu.register('.browser-page', (page, event) => {
        const session = sessions.get(page.closest<HTMLElement>('[data-browser-pane]')?.dataset.browserPane ?? '');
        if (!session?.view) return [];
        const at = placeOf(session, event);
        const { url } = session.view;
        return [
            { label: 'Comment on This Element', run: () => commentAt(session, at) },
            ContextMenu.SEPARATOR,
            { label: 'Copy Selected Text', shortcut: '⌘C', run: () => copyFromPage(session, false) },
            { label: 'Copy Address', run: () => copyText(url) },
            ContextMenu.SEPARATOR,
            { label: 'Reload', shortcut: '⌘R', run: () => reload(session) },
            { label: 'Open in Your Browser', run: () => call('open_url', { url }) },
        ];
    });
    document.addEventListener('visibilitychange', () => sessions.forEach((session) => void follow(session)));
    await listen<BrowserStatus>('browser-changed', ({ payload }) => {
        status = payload;
        sessions.forEach((session) => {
            if (session.phase === 'no-browser') drawNote(session);
        });
        openWaiting();
    });
    await listen<AgentRemoved>('agent-removed', ({ payload }) => drop(payload.id));
    await listen<ArchivedTask>('agent-archived', ({ payload }) => drop(payload.id));
}
