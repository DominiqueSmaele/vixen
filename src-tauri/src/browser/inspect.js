function (x, y) {
    // Which element is at (x, y), told so an agent can find it in the code. Run by pane.rs.
    const cut = (text, most) => (text.length > most ? text.slice(0, most).replace(/[\uD800-\uDBFF]$/, '') + '…' : text);
    const tidy = (text) => (text || '').replace(/\s+/g, ' ').trim();

    let element = document.elementFromPoint(x, y);
    while (element && element.shadowRoot) {
        const inner = element.shadowRoot.elementFromPoint(x, y);
        if (!inner || inner === element) break;
        element = inner;
    }
    if (!element) return null;
    // An icon is one thing, not its lines.
    element = element.closest('svg') || element;

    const root = element.getRootNode();
    const finds = (selector) => {
        try {
            const found = root.querySelectorAll(selector);
            return found.length === 1 && found[0] === element;
        } catch {
            return false;
        }
    };
    const step = (node) => {
        const tag = node.localName;
        if (node.id) return '#' + CSS.escape(node.id);
        for (const name of ['data-testid', 'data-test', 'name']) {
            const value = node.getAttribute(name);
            if (value) return tag + '[' + name + '="' + CSS.escape(value) + '"]';
        }
        const classes = [...node.classList].slice(0, 2).map((name) => '.' + CSS.escape(name)).join('');
        const alike = node.parentElement ? [...node.parentElement.children].filter((other) => other.localName === tag) : [node];
        return tag + classes + (alike.length > 1 ? ':nth-of-type(' + (alike.indexOf(node) + 1) + ')' : '');
    };
    let selector = step(element);
    for (let node = element.parentElement; node && !finds(selector); node = node.parentElement) selector = step(node) + ' > ' + selector;

    // Only its own tag, and nothing typed in it or kept in it, such as a password or a token.
    const copy = element.cloneNode(false);
    if (copy.matches('input')) copy.removeAttribute('value');
    copy.textContent = '';
    const html = copy.outerHTML.replace(/<\/[^>]*>$/, '');

    const typed = element.matches('input, textarea, select');
    const words = typed ? element.getAttribute('aria-label') || element.getAttribute('placeholder') : element.innerText || element.getAttribute('aria-label') || element.getAttribute('alt');
    const box = element.getBoundingClientRect();
    const label = element.localName + (element.id ? '#' + element.id : [...element.classList].slice(0, 2).map((name) => '.' + name).join(''));
    return {
        label: cut(label, 80),
        selector: cut(selector, 400),
        text: cut(tidy(words), 160),
        html: cut(tidy(html), 400),
        url: location.href,
        title: cut(tidy(document.title), 120),
        x: box.x,
        y: box.y,
        width: box.width,
        height: box.height,
    };
}
