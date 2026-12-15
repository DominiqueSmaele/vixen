// Vixen's own right-click menu. The web view's menu (Reload, Inspect Element) is replaced
// everywhere; each view registers what its elements offer with ContextMenu.register.
((root, factory) => {
    const api = factory();
    if (typeof module === 'object' && module.exports) {
        module.exports = api;
    } else {
        root.ContextMenu = api;
    }
})(typeof self !== 'undefined' ? self : this, () => {
    const SEPARATOR = '-';

    /**
     * The items worth showing: hidden ones dropped, and no separator at either end or next
     * to another. Items: { label, run, shortcut?, danger?, disabled?, hidden? } or '-'.
     */
    function tidy(items) {
        const shown = items.filter((item) => item && (item === SEPARATOR || !item.hidden));
        const tidied = [];
        for (const item of shown) {
            if (item === SEPARATOR && (tidied.length === 0 || tidied.at(-1) === SEPARATOR)) continue;
            tidied.push(item);
        }
        while (tidied.at(-1) === SEPARATOR) tidied.pop();
        return tidied;
    }

    /** Sections of items joined into one list, a separator between each. */
    function join(sections) {
        return tidy(sections.filter((section) => section?.length).flatMap((section) => [...section, SEPARATOR]));
    }

    /** Where a menu of this size goes so it stays inside the window. */
    function place(x, y, width, height, viewWidth, viewHeight, margin = 6) {
        const left = x + width + margin > viewWidth ? Math.max(margin, x - width) : x;
        const top = y + height + margin > viewHeight ? Math.max(margin, viewHeight - height - margin) : y;
        return { left, top };
    }

    const api = { SEPARATOR, tidy, join, place };
    if (typeof document === 'undefined') return api;

    // ---- In the app -------------------------------------------------------------------------

    const providers = [];
    let menu = null;
    let restoreFocus = null;

    const escapeHtml = (value) => String(value ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);

    /** Offer items for elements matching the selector; build(element, event) returns them. */
    function register(selector, build) {
        providers.push({ selector, build });
    }

    function close() {
        if (!menu) return;
        menu.remove();
        menu = null;
        document.removeEventListener('keydown', onKey, true);
    }

    function enabledButtons() {
        return [...(menu?.querySelectorAll('.context-item:not(:disabled)') ?? [])];
    }

    function onKey(event) {
        if (!menu) return;
        const buttons = enabledButtons();
        const index = buttons.indexOf(document.activeElement);
        if (event.key === 'Escape') {
            close();
            restoreFocus?.focus?.();
        } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
            const step = event.key === 'ArrowDown' ? 1 : -1;
            buttons[(index + step + buttons.length) % buttons.length]?.focus();
        } else if (event.key === 'Enter' || event.key === ' ') {
            if (index >= 0) buttons[index].click();
        } else {
            return;
        }
        event.preventDefault();
        event.stopPropagation();
    }

    /** Show a menu of items at a point in the window. */
    function open(x, y, items) {
        close();
        const list = tidy(items);
        if (!list.length) return;

        menu = document.createElement('div');
        menu.className = 'context-menu';
        menu.setAttribute('role', 'menu');
        menu.innerHTML = list
            .map((item, index) =>
                item === SEPARATOR
                    ? '<div class="context-separator" role="separator"></div>'
                    : `<button class="context-item ${item.danger ? 'danger' : ''}" role="menuitem" data-index="${index}" ${item.disabled ? 'disabled' : ''}>
                           <span>${escapeHtml(item.label)}</span>${item.shortcut ? `<span class="context-shortcut">${escapeHtml(item.shortcut)}</span>` : ''}
                       </button>`,
            )
            .join('');
        menu.addEventListener('mousedown', (event) => event.preventDefault());
        menu.addEventListener('click', (event) => {
            const button = event.target.closest('.context-item');
            if (!button || button.disabled) return;
            const item = list[Number(button.dataset.index)];
            close();
            Promise.resolve()
                .then(() => item.run())
                .catch(() => {});
        });
        menu.addEventListener('contextmenu', (event) => event.preventDefault());
        document.body.appendChild(menu);

        const { left, top } = place(x, y, menu.offsetWidth, menu.offsetHeight, window.innerWidth, window.innerHeight);
        menu.style.left = `${left}px`;
        menu.style.top = `${top}px`;
        document.addEventListener('keydown', onKey, true);
    }

    // ---- What every element offers ----------------------------------------------------------

    async function copyQuietly(text) {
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

    const isTextField = (element) =>
        (element instanceof HTMLTextAreaElement || (element instanceof HTMLInputElement && /^(text|search|url|email|number|password|tel|)$/.test(element.type))) &&
        !element.disabled;

    /** Cut, Copy, Paste and Select All for a text field, keeping its selection and undo. */
    function fieldItems(field) {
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
                    const text = await window.__TAURI__.core.invoke('read_clipboard');
                    back();
                    if (text) document.execCommand('insertText', false, text);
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
    function linkAndSelectionItems(link, selection) {
        const url = link?.getAttribute('data-href') || link?.href;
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

    document.addEventListener('contextmenu', (event) => {
        // ⌥ right-click keeps the web view's own menu, for inspecting the page while developing.
        if (event.altKey) return;
        event.preventDefault();

        const target = event.target instanceof Element ? event.target : event.target.parentElement;
        if (!target) return close();
        restoreFocus = document.activeElement;

        const sections = [];
        if (isTextField(target)) {
            sections.push(fieldItems(target));
        } else {
            const selection = window.getSelection()?.toString() ?? '';
            sections.push(...linkAndSelectionItems(target.closest('a[href], a[data-href]'), selection.trim() ? selection : ''));
        }

        // The element's own items, the innermost first: a code block before its message.
        const used = new Set();
        for (let element = target; element && element !== document.body; element = element.parentElement) {
            for (const provider of providers) {
                if (used.has(provider) || !element.matches(provider.selector)) continue;
                used.add(provider);
                sections.push(provider.build(element, event) ?? []);
            }
        }

        open(event.clientX, event.clientY, join(sections));
    });

    document.addEventListener('mousedown', (event) => {
        if (menu && !menu.contains(event.target)) close();
    });
    window.addEventListener('blur', close);
    window.addEventListener('resize', close);
    document.addEventListener('scroll', close, true);

    return Object.assign(api, { register, open, close, copyQuietly, linkAndSelectionItems });
});
