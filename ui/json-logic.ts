// JSON laid out for reading, as the Webhooks view and the database browser show bodies and
// values. No DOM here.

/**
 * `text` indented by two spaces as `JSON.stringify(value, null, 2)` would, or null when it isn't
 * JSON. Every number, string and key keeps the text it came with: going through `JSON.parse`
 * would round integers past 2^53, such as the ids some services send, and turn `1.0` into `1`.
 */
function prettyJson(text: string): string | null {
    try {
        JSON.parse(text);
    } catch {
        return null;
    }
    let out = '';
    let depth = 0;
    const newline = () => `\n${'  '.repeat(depth)}`;
    for (let at = 0; at < text.length; at++) {
        const char = text[at];
        if (char === '"') {
            // A string, escapes and all, up to its closing quote.
            let end = at + 1;
            while (text[end] !== '"') end += text[end] === '\\' ? 2 : 1;
            out += text.slice(at, end + 1);
            at = end;
        } else if (char === '{' || char === '[') {
            const close = char === '{' ? '}' : ']';
            let next = at + 1;
            while (/\s/.test(text[next] ?? '')) next++;
            if (text[next] === close) {
                out += char + close;
                at = next;
            } else {
                depth++;
                out += char + newline();
            }
        } else if (char === '}' || char === ']') {
            depth--;
            out += newline() + char;
        } else if (char === ',') {
            out += `,${newline()}`;
        } else if (char === ':') {
            out += ': ';
        } else if (!/\s/.test(char)) {
            out += char;
        }
    }
    return out;
}

export { prettyJson };
