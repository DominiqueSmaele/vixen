// The UI and Rust agree on every command: each one the UI calls exists in main.rs and is
// registered, and the arguments it sends are the ones the command takes. The UI tests in a
// browser answer commands with a stand-in, so only this catches a command renamed or an
// argument added on one side.

import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { expect, test } from 'vitest';

const ui = join(import.meta.dirname, '..');
const main = readFileSync(join(ui, '../src-tauri/src/main.rs'), 'utf8');

type Language = 'rust' | 'ts';

/** How each language quotes text, and which brackets nest: in TypeScript `<` may compare. */
const SYNTAX: Record<Language, { quotes: string; open: string; close: string }> = {
    rust: { quotes: '"', open: '([{<', close: ')]}>' },
    ts: { quotes: `'"\``, open: '([{', close: ')]}' },
};

/** The text between the bracket at `open` and its partner. */
function enclosed(text: string, open: number, language: Language): string {
    const { quotes, open: openers, close: closers } = SYNTAX[language];
    const partner = (char: string) => closers[openers.indexOf(char)] ?? '>';
    const stack = [partner(text[open])];
    let quote = '';
    for (let at = open + 1; at < text.length; at++) {
        const char = text[at];
        if (quote) {
            if (char === '\\') at++;
            else if (char === quote) quote = '';
        } else if (quotes.includes(char)) quote = char;
        else if (char === '>' && text[at - 1] === '-') continue;
        else if (char === stack.at(-1)) {
            stack.pop();
            if (stack.length === 0) return text.slice(open + 1, at);
        } else if (openers.includes(char)) stack.push(partner(char));
    }
    throw new Error(`Unbalanced ${text[open]} at ${open}`);
}

/** `text` split at commas outside brackets and quotes. */
function topLevel(text: string, language: Language): string[] {
    const { quotes, open, close } = SYNTAX[language];
    const parts: string[] = [];
    let depth = 0;
    let quote = '';
    let start = 0;
    for (let at = 0; at < text.length; at++) {
        const char = text[at];
        if (quote) {
            if (char === '\\') at++;
            else if (char === quote) quote = '';
        } else if (quotes.includes(char)) quote = char;
        else if (char === '>' && (text[at - 1] === '-' || text[at - 1] === '=')) continue;
        else if (open.includes(char)) depth++;
        else if (close.includes(char)) depth--;
        else if (char === ',' && depth === 0) {
            parts.push(text.slice(start, at));
            start = at + 1;
        }
    }
    parts.push(text.slice(start));
    return parts.map((part) => part.trim()).filter(Boolean);
}

type Param = { key: string; optional: boolean };

/** What Tauri passes itself rather than taking from the UI. */
const INJECTED = /^(tauri::)?(ipc::Request|State|AppHandle|Window|WebviewWindow|Webview)\b/;

const camel = (name: string) => name.replaceAll(/_([a-z])/g, (_, letter: string) => letter.toUpperCase());

function rustCommands(): Map<string, Param[]> {
    const commands = new Map<string, Param[]>();
    for (const found of main.matchAll(/#\[tauri::command\](?:\s*(?:#\[[^\]]*\]|\/\/[^\n]*))*\s*(?:pub\s+)?(?:async\s+)?fn\s+(\w+)\s*(<[^(]*>)?\s*\(/g)) {
        const open = (found.index ?? 0) + found[0].length - 1;
        const params = topLevel(enclosed(main, open, 'rust'), 'rust')
            .map((param) => {
                const [name, ...type] = param.split(':');
                return { name: name.replace(/^mut\s+/, '').trim(), type: type.join(':').trim() };
            })
            .filter(({ type }) => !INJECTED.test(type))
            .map(({ name, type }) => ({ key: camel(name), optional: type.startsWith('Option<') }));
        commands.set(found[1], params);
    }
    return commands;
}

function registered(): Set<string> {
    const start = main.indexOf('generate_handler![');
    return new Set(
        enclosed(main, start + 'generate_handler!'.length, 'rust')
            .split(',')
            .map((name) => name.trim())
            .filter(Boolean),
    );
}

type UiCall = { file: string; command: string; keys: string[] | null };

/** Every `call(...)` and `invoke(...)` in the UI, with the keys of its arguments when they're written out. */
function uiCalls(): UiCall[] {
    const calls: UiCall[] = [];
    for (const file of readdirSync(ui).filter((name) => name.endsWith('.ts') && !name.endsWith('.d.ts'))) {
        const text = readFileSync(join(ui, file), 'utf8');
        for (const found of text.matchAll(/\b(?:call|invoke)\s*(?=[<(])/g)) {
            let at = (found.index ?? 0) + found[0].length;
            if (text[at] === '<') at += enclosed(text, at, 'rust').length + 2;
            if (text[at] !== '(') continue;
            const [name, args] = topLevel(enclosed(text, at, 'ts'), 'ts');
            const literal = /^(['`])(.*)\1$/.exec(name ?? '');
            if (!literal) continue;
            let keys: string[] | null = [];
            if (args?.startsWith('{')) {
                const parts = topLevel(args.slice(1, -1), 'ts');
                keys = parts.some((part) => part.startsWith('...')) ? null : parts.map((part) => part.split(':')[0].trim());
            } else if (args) keys = null;
            calls.push({ file, command: literal[2], keys });
        }
    }
    return calls;
}

const commands = rustCommands();
const calls = uiCalls();

/** The commands a name stands for: `${kind}_browser` stands for every one it can be. */
function resolve(command: string): string[] {
    if (!command.includes('${')) return [command];
    const pattern = new RegExp(`^${command.replaceAll(/\$\{[^}]+\}/g, '\\w+')}$`);
    return [...commands.keys()].filter((name) => pattern.test(name));
}

test('the scan finds the commands on both sides', () => {
    expect(commands.size, 'every #[tauri::command] in main.rs').toBe(main.match(/#\[tauri::command\]/g)?.length);
    expect(calls.length).toBeGreaterThan(80);
    expect(commands.get('set_agent_permission_mode')).toStrictEqual([
        { key: 'id', optional: false },
        { key: 'permissionMode', optional: true },
    ]);
});

test('every command the UI calls exists in Rust and is registered', () => {
    const handled = registered();
    const missing = calls.filter((call) => resolve(call.command).length === 0).map((call) => `${call.file}: ${call.command}`);
    const unregistered = calls.flatMap((call) => resolve(call.command)).filter((command) => !handled.has(command));
    expect(missing).toStrictEqual([]);
    expect([...new Set(unregistered)]).toStrictEqual([]);
});

test('the UI sends each command the arguments it takes, and no others', () => {
    const problems: string[] = [];
    for (const call of calls) {
        if (call.keys === null) continue;
        for (const command of resolve(call.command)) {
            const params = commands.get(command) ?? [];
            for (const key of call.keys) {
                if (!params.some((param) => param.key === key)) problems.push(`${call.file}: ${command} takes no ${key}`);
            }
            for (const param of params) {
                if (!param.optional && !call.keys.includes(param.key)) problems.push(`${call.file}: ${command} needs ${param.key}`);
            }
        }
    }
    expect(problems).toStrictEqual([]);
});

test('every command Rust registers is one the UI uses', () => {
    const used = new Set(calls.flatMap((call) => resolve(call.command)));
    expect([...registered()].filter((command) => !used.has(command))).toStrictEqual([]);
});
