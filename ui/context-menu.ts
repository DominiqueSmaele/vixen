// Vixen's own right-click menu. The web view's menu (Reload, Inspect Element) is replaced
// everywhere; each view registers what its elements offer with ContextMenu.register.
// `as const` keeps it the literal '-' rather than any string inside ContextMenu.
import { onUserScroll } from './user-scroll.ts';

const SEPARATOR = '-' as const;
const CHECK = '<svg viewBox="0 0 24 24"><path d="m5 12 5 5L20 7"/></svg>';

/** Something a menu offers. */
export type MenuItem = {
    label: string;
    run: () => unknown;
    shortcut?: string;
    danger?: boolean;
    disabled?: boolean;
    hidden?: boolean;
    checked?: boolean;
    /** Vixen's own SVG, before the label. */
    icon?: string;
    /** What it does, in a few words under the label. */
    help?: string;
};

/** A few words of explanation, wrapped over as many lines as they need. */
export type MenuNote = { label: string; note: true; hidden?: boolean };

/** An item, a note, or a line between groups of them. */
export type MenuEntry = MenuItem | MenuNote | typeof SEPARATOR;

type Provider = { selector: string; build: (element: HTMLElement, event: MouseEvent) => MenuEntry[] | null | undefined };

/**
 * The items worth showing: hidden ones dropped, and no separator at either end or next
 * to another. Items: { label, run, shortcut?, danger?, disabled?, hidden? }, { label, note: true } or '-'.
 */
function tidy(items: (MenuEntry | null | undefined | false)[]): MenuEntry[] {
    const shown = items.filter((item): item is MenuEntry => !!item && (item === SEPARATOR || !item.hidden));
    const tidied: MenuEntry[] = [];
    for (const item of shown) {
        if (item === SEPARATOR && (tidied.length === 0 || tidied.at(-1) === SEPARATOR)) continue;
        tidied.push(item);
    }
    while (tidied.at(-1) === SEPARATOR) tidied.pop();
    return tidied;
}

/** Sections of items joined into one list, a separator between each. */
function join(sections: (MenuEntry[] | null | undefined)[]): MenuEntry[] {
    return tidy(sections.flatMap((section) => (section?.length ? [...section, SEPARATOR] : [])));
}

/** Where a menu of this size goes so it stays inside the window. */
function place(x: number, y: number, width: number, height: number, viewWidth: number, viewHeight: number, margin = 6): { left: number; top: number } {
    const left = x + width + margin > viewWidth ? Math.max(margin, x - width) : x;
    const top = y + height + margin > viewHeight ? Math.max(margin, viewHeight - height - margin) : y;
    return { left, top };
}

// ---- In the app -------------------------------------------------------------------------

const providers: Provider[] = [];
/** Items every menu ends with, wherever it opens, such as Take Screenshot. */
const everywhere: (() => MenuEntry[])[] = [];
let menu: HTMLDivElement | null = null;
let restoreFocus: HTMLElement | null = null;
/** The button whose click is being handled, so a menu opened from it knows its button. */
let clicking: Element | null = null;
/** The button the open menu was opened from, if any. */
let opener: Element | null = null;
/** Whether the open menu marked its button as open, to take that away again. */
let lit = false;
/** A button whose press just closed its own menu: its click mustn't open the menu again. */
let swallow: Element | null = null;

const htmlEscapes: Record<string, string> = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' };
const escapeHtml = (value: string): string => value.replace(/[&<>"']/g, (c) => htmlEscapes[c] ?? c);

/**
 * Offer items for elements matching the selector; build(element, event) returns them.
 * `T` is the kind of element the selector matches.
 */
function register<T extends HTMLElement = HTMLElement>(selector: string, build: (element: T, event: MouseEvent) => MenuEntry[] | null | undefined): void {
    providers.push({ selector, build: build as Provider['build'] });
}

/** End every right-click menu with these items, whatever was clicked. */
function offerEverywhere(build: () => MenuEntry[]): void {
    everywhere.push(build);
}

function close(): void {
    if (!menu) return;
    menu.remove();
    menu = null;
    if (lit) opener?.removeAttribute('aria-expanded');
    lit = false;
    opener = null;
    document.removeEventListener('keydown', onKey, true);
}

function enabledButtons(): HTMLButtonElement[] {
    return [...(menu?.querySelectorAll<HTMLButtonElement>('.context-item:not(:disabled)') ?? [])];
}

function onKey(event: KeyboardEvent): void {
    if (!menu) return;
    const buttons = enabledButtons();
    const index = buttons.findIndex((button) => button === document.activeElement);
    if (event.key === 'Escape') {
        close();
        restoreFocus?.focus();
    } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
        const step = event.key === 'ArrowDown' ? 1 : -1;
        buttons[(index + step + buttons.length) % buttons.length]?.focus();
    } else if (event.key === 'Enter' || event.key === ' ') {
        buttons[index]?.click();
    } else {
        return;
    }
    event.preventDefault();
    event.stopPropagation();
}

/** Show a menu of items over a button, or under it when there's no room above. */
function openOver(button: Element, items: MenuEntry[]): void {
    const box = button.getBoundingClientRect();
    open(box.left, box.bottom + 4, items, box.top - 6);
}

/** Show a menu of items under a box, such as a split button, their right edges in line; at least as wide with `fill`. */
function openUnder(box: DOMRect, items: MenuEntry[], fill = false): void {
    open(box.left, box.bottom + 4, items);
    if (!menu) return;
    if (fill) menu.style.minWidth = `${box.width}px`;
    menu.style.left = `${Math.max(6, box.right - menu.offsetWidth)}px`;
    // With no room under it, over it, rather than on top of it.
    const over = box.top - 4 - menu.offsetHeight;
    if (box.bottom + menu.offsetHeight + 10 > window.innerHeight && over >= 6) menu.style.top = `${over}px`;
}

/** Show a menu of items at a point in the window; with `above`, ending there instead if it fits. */
function open(x: number, y: number, items: MenuEntry[], above = 0): void {
    close();
    const list = tidy(items);
    if (!list.length) return;

    const shown = document.createElement('div');
    menu = shown;
    const icons = list.some((item) => item !== SEPARATOR && 'icon' in item && item.icon);
    menu.className = `context-menu ${icons ? 'with-icons' : ''}`;
    menu.setAttribute('role', 'menu');
    menu.innerHTML = list
        .map((item, index) =>
            item === SEPARATOR
                ? '<div class="context-separator" role="separator"></div>'
                : 'note' in item
                  ? `<p class="context-note">${escapeHtml(item.label)}</p>`
                  : `<button class="context-item ${item.danger ? 'danger' : ''} ${item.help ? 'with-help' : ''}" role="${item.checked === undefined ? 'menuitem' : 'menuitemcheckbox'}" ${item.checked === undefined ? '' : `aria-checked="${item.checked}"`} data-index="${index}" ${item.disabled ? 'disabled' : ''}>
                       ${item.icon ?? (icons ? '<span class="context-no-icon"></span>' : '')}<span class="context-label">${escapeHtml(item.label)}${item.help ? `<small>${escapeHtml(item.help)}</small>` : ''}</span>${item.shortcut ? `<span class="context-shortcut">${escapeHtml(item.shortcut)}</span>` : ''}${item.checked ? `<span class="context-check">${CHECK}</span>` : ''}
                   </button>`,
        )
        .join('');
    menu.addEventListener('mousedown', (event) => event.preventDefault());
    menu.addEventListener('click', (event) => {
        const button = event.target instanceof Element ? event.target.closest<HTMLButtonElement>('.context-item') : null;
        if (!button || button.disabled) return;
        const item = list[Number(button.dataset.index)];
        if (!item || item === SEPARATOR || 'note' in item) return;
        close();
        Promise.resolve()
            .then(() => item.run())
            .catch(() => {});
    });
    menu.addEventListener('contextmenu', (event) => event.preventDefault());
    document.body.appendChild(menu);
    opener = clicking;
    lit = opener?.getAttribute('aria-haspopup') === 'menu' && !opener.hasAttribute('aria-expanded');
    if (lit) opener?.setAttribute('aria-expanded', 'true');

    const { left, top } = place(x, y, shown.offsetWidth, shown.offsetHeight, window.innerWidth, window.innerHeight);
    shown.style.left = `${left}px`;
    const over = above - shown.offsetHeight;
    shown.style.top = `${above && over >= 6 ? over : top}px`;
    document.addEventListener('keydown', onKey, true);
}

// ---- What every element offers ----------------------------------------------------------

async function copyQuietly(text: string): Promise<void> {
    try {
        await navigator.clipboard.writeText(text);
    } catch {
        const area = document.createElement('textarea');
        area.value = text;
        document.body.appendChild(area);
        area.select();
        document.execCommand('copy');
        area.remove();
    }
}

const isTextField = (element: Element): element is HTMLInputElement | HTMLTextAreaElement =>
    (element instanceof HTMLTextAreaElement || (element instanceof HTMLInputElement && /^(text|search|url|email|number|password|tel|)$/.test(element.type))) && !element.disabled;

/** Cut, Copy, Paste and Select All for a text field, keeping its selection and undo. */
function fieldItems(field: HTMLInputElement | HTMLTextAreaElement): MenuEntry[] {
    const start = field.selectionStart ?? 0;
    const end = field.selectionEnd ?? 0;
    const selected = end > start;
    const editable = !field.readOnly;
    const secret = field.type === 'password';
    const back = () => {
        field.focus();
        try {
            field.setSelectionRange(start, end);
        } catch {
            // Number fields have no selection.
        }
    };
    return [
        {
            label: 'Cut',
            shortcut: '⌘X',
            disabled: !selected || !editable || secret,
            run: () => {
                back();
                document.execCommand('cut');
            },
        },
        {
            label: 'Copy',
            shortcut: '⌘C',
            disabled: !selected || secret,
            run: () => {
                back();
                document.execCommand('copy');
            },
        },
        {
            label: 'Paste',
            shortcut: '⌘V',
            disabled: !editable,
            run: async () => {
                const text = await window.__TAURI__.core.invoke<string | null>('read_clipboard');
                back();
                if (!text) return;
                // It reaches the field as if typed; this says it isn't what the user wrote.
                field.dataset.pasting = 'true';
                document.execCommand('insertText', false, text);
                delete field.dataset.pasting;
            },
        },
        SEPARATOR,
        {
            label: 'Select All',
            shortcut: '⌘A',
            disabled: !field.value,
            run: () => {
                field.focus();
                field.select();
            },
        },
    ];
}

/** Open and Copy for a link, plus Copy for selected text: shared with the mail preview. */
function linkAndSelectionItems(link: Element | null, selection: string): MenuEntry[][] {
    // A link in the mail preview belongs to the preview's own frame, so check for `href` rather than use instanceof.
    const url = link?.getAttribute('data-href') || (link && 'href' in link && typeof link.href === 'string' ? link.href : '');
    return [
        selection ? [{ label: 'Copy', shortcut: '⌘C', run: () => copyQuietly(selection) }] : [],
        url && /^(https?:|mailto:)/.test(url)
            ? [
                  { label: 'Open Link in Browser', run: () => window.__TAURI__.core.invoke('open_url', { url }) },
                  { label: url.startsWith('mailto:') ? 'Copy Address' : 'Copy Link', run: () => copyQuietly(url.replace(/^mailto:/, '')) },
              ]
            : [],
    ];
}

/** Show Vixen's menu instead of the web view's, everywhere. */
export function installContextMenu() {
    document.addEventListener('contextmenu', (event) => {
        // ⌥ right-click keeps the web view's own menu, for inspecting the page while developing.
        if (event.altKey) return;
        event.preventDefault();

        const target = event.target instanceof Element ? event.target : event.target instanceof Node ? event.target.parentElement : null;
        if (!target) return close();
        restoreFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;

        const sections: MenuEntry[][] = [];
        // xterm.js reads keys through a hidden textarea: the terminal offers its own items.
        if (isTextField(target) && !target.closest('.xterm')) {
            sections.push(fieldItems(target));
        } else {
            const selection = window.getSelection()?.toString() ?? '';
            sections.push(...linkAndSelectionItems(target.closest('a[href], a[data-href]'), selection.trim() ? selection : ''));
        }

        // The element's own items, the innermost first: a code block before its message.
        const used = new Set<Provider>();
        for (let element: Element | null = target; element && element !== document.body; element = element.parentElement) {
            if (!(element instanceof HTMLElement)) continue;
            for (const provider of providers) {
                if (used.has(provider) || !element.matches(provider.selector)) continue;
                used.add(provider);
                sections.push(provider.build(element, event) ?? []);
            }
        }

        sections.push(...everywhere.map((build) => build()));
        open(event.clientX, event.clientY, join(sections));
    });

    document.addEventListener('mousedown', (event) => {
        if (!menu || (event.target instanceof Node && menu.contains(event.target))) return;
        // Pressing the menu's own button closes it, and the click that follows leaves it closed.
        swallow = opener && event.target instanceof Node && opener.contains(event.target) ? opener : null;
        close();
    });
    document.addEventListener(
        'click',
        (event) => {
            const button = event.target instanceof Element ? event.target.closest('button') : null;
            const closedBy = swallow;
            swallow = null;
            if (button && button === closedBy) {
                event.stopImmediatePropagation();
                event.preventDefault();
                return;
            }
            clicking = button;
            setTimeout(() => (clicking = null));
        },
        true,
    );
    window.addEventListener('blur', close);
    window.addEventListener('resize', close);
    onUserScroll((event) => {
        // A menu taller than the window scrolls itself; anything else that scrolls leaves it behind.
        if (event.target !== menu) close();
    });
}

export const ContextMenu = { SEPARATOR, tidy, join, place, register, offerEverywhere, open, openOver, openUnder, close, copyQuietly, linkAndSelectionItems };
