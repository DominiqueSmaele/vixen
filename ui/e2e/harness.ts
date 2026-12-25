// Runs the real UI in headless Chrome for the end-to-end tests: Vite serves it as in
// `cargo tauri dev`, with fake-backend.ts in Rust's place, and the tests click and type
// the way a person does, through Chrome's own input events.

import { Buffer } from 'node:buffer';
import { type ChildProcess, spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { env } from 'node:process';
import type { Readable, Writable } from 'node:stream';
import { createServer, type ViteDevServer } from 'vite-plus';
import type { Scenario } from './fake-backend.ts';

const root = resolve(import.meta.dirname, '../..');

/** The Chrome that `npm run test:browser` downloads, which the agents' browser uses too. */
function chromePath(): string {
    const dir = join(homedir(), 'Library/Caches/Vixen/test-browser');
    for (const version of existsSync(dir) ? readdirSync(dir) : []) {
        for (const build of readdirSync(join(dir, version), { withFileTypes: true })) {
            const program = join(dir, version, build.name, 'chrome-headless-shell');
            if (build.isDirectory() && existsSync(program)) return program;
        }
    }
    throw new Error('No Chrome for the UI tests yet. Run npm run test:browser once: it downloads it.');
}

/** Serve the UI with the fake backend loaded first, as the dev server does in any browser. */
export async function startUi(): Promise<ViteDevServer> {
    const server = await createServer({
        configFile: join(root, 'vite.config.ts'),
        root: join(root, 'ui'),
        logLevel: 'error',
        // vite.config.ts loads the fake backend before main.ts on the dev server.
        server: { port: 0, strictPort: false, hmr: false },
    });
    await server.listen();
    return server;
}

type Message = { id?: number; method?: string; params?: Record<string, unknown>; result?: Record<string, unknown>; error?: { message: string }; sessionId?: string };

/** Chrome, spoken to over the DevTools protocol on the pipe it opens on file descriptors 3 and 4. */
export class Chrome {
    private next = 1;
    private waiting = new Map<number, { resolve: (value: Record<string, unknown>) => void; reject: (error: Error) => void }>();
    private listeners: ((message: Message) => void)[] = [];
    private buffer = '';

    private constructor(
        private readonly process: ChildProcess,
        private readonly profile: string,
    ) {
        const output = process.stdio[4] as Readable;
        output.setEncoding('utf8');
        output.on('data', (chunk: string) => {
            this.buffer += chunk;
            let end;
            while ((end = this.buffer.indexOf('\0')) >= 0) {
                const message = JSON.parse(this.buffer.slice(0, end)) as Message;
                this.buffer = this.buffer.slice(end + 1);
                const waiter = message.id === undefined ? undefined : this.waiting.get(message.id);
                if (waiter && message.id !== undefined) {
                    this.waiting.delete(message.id);
                    if (message.error) waiter.reject(new Error(message.error.message));
                    else waiter.resolve(message.result ?? {});
                }
                for (const listener of this.listeners) listener(message);
            }
        });
    }

    static launch(): Chrome {
        const profile = mkdtempSync(join(tmpdir(), 'vixen-ui-chrome-'));
        // In an agent's sandbox (Vixen sets VIXEN_SANDBOX) Chrome can't start a sandbox of its own.
        const sandboxed = env.VIXEN_SANDBOX ? ['--no-sandbox'] : [];
        const child = spawn(
            chromePath(),
            ['--remote-debugging-pipe', '--no-first-run', '--use-mock-keychain', '--hide-scrollbars', '--mute-audio', ...sandboxed, `--user-data-dir=${profile}`, 'about:blank'],
            {
                stdio: ['ignore', 'ignore', 'ignore', 'pipe', 'pipe'],
            },
        );
        return new Chrome(child, profile);
    }

    send(method: string, params: Record<string, unknown> = {}, sessionId?: string): Promise<Record<string, unknown>> {
        const id = this.next++;
        const input = this.process.stdio[3] as Writable;
        input.write(`${JSON.stringify({ id, method, params, sessionId })}\0`);
        return new Promise((resolve, reject) => this.waiting.set(id, { resolve, reject }));
    }

    on(listener: (message: Message) => void): void {
        this.listeners.push(listener);
    }

    /** A new tab of `width` by `height` in macOS's dark or light appearance, with what the page
     *  sees of the backend set by `scenario`; null opens it as a person would, without one. */
    async open(url: string, scenario: Scenario | null = {}, { width = 1240, height = 800, scheme = 'dark' }: Viewport = {}): Promise<Page> {
        const { targetId } = (await this.send('Target.createTarget', { url: 'about:blank' })) as { targetId: string };
        const { sessionId } = (await this.send('Target.attachToTarget', { targetId, flatten: true })) as { sessionId: string };
        const page = new Page(this, sessionId);
        await page.start(url, scenario, width, height, scheme);
        return page;
    }

    /** Quit Chrome, and once it has stopped writing to its profile, delete it. */
    async close(): Promise<void> {
        if (this.process.exitCode === null && this.process.signalCode === null) {
            const exited = new Promise((done) => this.process.once('exit', done));
            this.process.kill();
            await exited;
        }
        rmSync(this.profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
    }
}

type Box = { x: number; y: number; width: number; height: number };

/** The window a test opens the app in. The app follows macOS's appearance, which Vixen's
 *  Appearance setting sets for its window. */
export type Viewport = { width?: number; height?: number; scheme?: 'dark' | 'light' };

export class Page {
    /** Uncaught exceptions and console errors: a test fails if there are any. */
    readonly errors: string[] = [];

    constructor(
        private readonly chrome: Chrome,
        private readonly session: string,
    ) {
        chrome.on((message) => {
            if (message.sessionId !== session) return;
            if (message.method === 'Runtime.exceptionThrown') {
                const details = message.params?.exceptionDetails as { exception?: { description?: string }; text?: string };
                this.errors.push(details.exception?.description ?? details.text ?? 'exception');
            }
            if (message.method === 'Log.entryAdded') {
                const entry = message.params?.entry as { level: string; text: string; url?: string };
                if (entry.level === 'error') this.errors.push(`${entry.text} ${entry.url ?? ''}`.trim());
            }
            if (message.method === 'Runtime.consoleAPICalled' && message.params?.type === 'error') {
                const args = message.params.args as { value?: unknown; description?: string }[];
                this.errors.push(args.map((arg) => (typeof arg.value === 'string' ? arg.value : (arg.description ?? JSON.stringify(arg.value)))).join(' '));
            }
        });
    }

    private send(method: string, params: Record<string, unknown> = {}): Promise<Record<string, unknown>> {
        return this.chrome.send(method, params, this.session);
    }

    async start(url: string, scenario: Scenario | null, width: number, height: number, scheme: 'dark' | 'light'): Promise<void> {
        await this.send('Runtime.enable');
        await this.send('Log.enable');
        await this.send('Page.enable');
        await this.send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: false });
        await this.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: scheme }] });
        const given = scenario ? `window.vixenScenario = ${JSON.stringify(scenario)};` : '';
        await this.send('Page.addScriptToEvaluateOnNewDocument', { source: `${given} localStorage.clear();` });
        await this.send('Page.navigate', { url });
        await this.waitFor('document.querySelector("#agent-main")?.children.length > 0 && window.vixenFake.callsOf("list_agents").length > 0', 'the UI to start');
    }

    /** Run `expression` in the page and give back its value. */
    async eval<T = unknown>(expression: string): Promise<T> {
        const { result, exceptionDetails } = (await this.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true })) as {
            result: { value?: T };
            exceptionDetails?: { exception?: { description?: string } };
        };
        if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? `${expression} failed`);
        return result.value as T;
    }

    /** Wait up to five seconds for `expression` to be true in the page. */
    async waitFor(expression: string, what = expression): Promise<void> {
        for (let tries = 0; tries < 100; tries++) {
            if (await this.eval<boolean>(`Boolean(${expression})`).catch(() => false)) return;
            await new Promise((done) => setTimeout(done, 50));
        }
        const seen = await this.eval<string>(
            'location.href + " | fake: " + typeof window.vixenFake + " | tauri: " + typeof window.__TAURI__ +  " | cards: " + document.querySelectorAll("[data-agent]").length + " | state: " + document.readyState + " | loaded: " + performance.getEntriesByType("resource").map((e) => e.name.split("/").slice(3).join("/") + ":" + e.responseStatus).join(",") + " | pane: " + (document.querySelector("#task-pane")?.outerHTML.slice(0, 200))',
        ).catch((error: unknown) => String(error));
        throw new Error(`Waited in vain for ${what}. The page: ${seen}. Errors: ${this.errors.join('; ') || 'none'}`);
    }

    /** Make the window `width` by `height`, as a person dragging its corner would. */
    async resize(width: number, height: number): Promise<void> {
        await this.send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: false });
    }

    async box(selector: string): Promise<Box> {
        const box = await this.eval<Box | null>(
            `(() => { const e = document.querySelector(${JSON.stringify(selector)}); if (!e) return null; const r = e.getBoundingClientRect(); return { x: r.x, y: r.y, width: r.width, height: r.height }; })()`,
        );
        if (!box) throw new Error(`Nothing on the page matches ${selector}.`);
        return box;
    }

    /** Click the middle of what `selector` matches with the mouse, so whatever is on top there gets it. */
    async click(selector: string): Promise<void> {
        await this.waitFor(`document.querySelector(${JSON.stringify(selector)})`, selector);
        // As a person would scroll to it first.
        await this.eval(`document.querySelector(${JSON.stringify(selector)}).scrollIntoView({ block: 'nearest' })`);
        const box = await this.box(selector);
        const at = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
        await this.send('Input.dispatchMouseEvent', { type: 'mouseMoved', ...at });
        await this.send('Input.dispatchMouseEvent', { type: 'mousePressed', ...at, button: 'left', clickCount: 1 });
        await this.send('Input.dispatchMouseEvent', { type: 'mouseReleased', ...at, button: 'left', clickCount: 1 });
    }

    /** One step of a drag: press, move or release the mouse at a place in the window. */
    async mouse(type: 'mousePressed' | 'mouseMoved' | 'mouseReleased', at: { x: number; y: number; button: string; clickCount: number; buttons?: number }): Promise<void> {
        await this.send('Input.dispatchMouseEvent', { type, ...at });
    }

    /** Right-click the middle of `selector`, as a person would to open its menu. */
    async rightClick(selector: string): Promise<void> {
        await this.waitFor(`document.querySelector(${JSON.stringify(selector)})`, selector);
        const box = await this.box(selector);
        const at = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
        await this.send('Input.dispatchMouseEvent', { type: 'mouseMoved', ...at });
        await this.send('Input.dispatchMouseEvent', { type: 'mousePressed', ...at, button: 'right', clickCount: 1 });
        await this.send('Input.dispatchMouseEvent', { type: 'mouseReleased', ...at, button: 'right', clickCount: 1 });
    }

    /** Rest the pointer on the middle of `selector`, as a person would to read its tooltip. */
    async hover(selector: string): Promise<void> {
        await this.waitFor(`document.querySelector(${JSON.stringify(selector)})`, selector);
        const box = await this.box(selector);
        await this.send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: box.x + box.width / 2, y: box.y + box.height / 2 });
    }

    /** Click the first element matching `selector` whose text contains `text`, such as a menu item. */
    async clickText(selector: string, text: string): Promise<void> {
        const found = `[...document.querySelectorAll(${JSON.stringify(selector)})].find((element) => element.innerText.includes(${JSON.stringify(text)}))`;
        await this.waitFor(found, `${selector} saying “${text}”`);
        await this.eval(`${found}.setAttribute('data-click-target', '')`);
        await this.click('[data-click-target]');
        await this.eval(`document.querySelector('[data-click-target]')?.removeAttribute('data-click-target')`);
    }

    /** Type text into whatever has the keyboard. */
    async type(text: string): Promise<void> {
        await this.send('Input.insertText', { text });
    }

    /** Press a key, such as Enter or Escape, or ⌘J as `press('j', { meta: true })`. */
    async press(key: string, { meta = false, alt = false, shift = false, control = false, code = '' } = {}): Promise<void> {
        const special: Record<string, { code: string; keyCode: number; text?: string }> = {
            Enter: { code: 'Enter', keyCode: 13, text: '\r' },
            Escape: { code: 'Escape', keyCode: 27 },
            ArrowDown: { code: 'ArrowDown', keyCode: 40 },
            ArrowUp: { code: 'ArrowUp', keyCode: 38 },
            ArrowLeft: { code: 'ArrowLeft', keyCode: 37 },
            ArrowRight: { code: 'ArrowRight', keyCode: 39 },
            Home: { code: 'Home', keyCode: 36 },
            End: { code: 'End', keyCode: 35 },
            Tab: { code: 'Tab', keyCode: 9 },
            Backspace: { code: 'Backspace', keyCode: 8 },
            ',': { code: 'Comma', keyCode: 188 },
            '.': { code: 'Period', keyCode: 190 },
            '/': { code: 'Slash', keyCode: 191 },
            '{': { code: 'BracketLeft', keyCode: 219 },
            '}': { code: 'BracketRight', keyCode: 221 },
        };
        const known = special[key] ?? {
            code: /^\d$/.test(key) ? `Digit${key}` : `Key${key.toUpperCase()}`,
            keyCode: key.toUpperCase().charCodeAt(0),
            text: meta || control ? undefined : key,
        };
        // As Chrome counts them: Alt 1, Control 2, Meta 4, Shift 8.
        const modifiers = (alt ? 1 : 0) | (control ? 2 : 0) | (meta ? 4 : 0) | (shift ? 8 : 0);
        const event = { key, code: code || known.code, windowsVirtualKeyCode: known.keyCode, modifiers };
        await this.send('Input.dispatchKeyEvent', { type: known.text ? 'keyDown' : 'rawKeyDown', ...event, text: known.text });
        await this.send('Input.dispatchKeyEvent', { type: 'keyUp', ...event });
    }

    /** Labels of controls in `within` whose text doesn't fit and is cut off. Long content,
     *  such as titles, project and branch names, may be shortened; a button's own label may not. */
    async clipped(within = 'body'): Promise<string[]> {
        return this.eval<string[]>(`(() => {
            const labels = document.querySelectorAll(${JSON.stringify(within)} + ' :is(button, .dropdown-button-label, .panel-row > span:not(.panel-value, .panel-branch, .panel-name), .segmented > *, .pane-title, h1, h2, label)');
            return [...labels]
                .filter((label) => label.offsetParent !== null && label.children.length === 0 || label.matches('.dropdown-button-label'))
                .filter((label) => label.offsetParent !== null && label.scrollWidth > label.clientWidth + 1)
                .map((label) => label.innerText.trim() || label.getAttribute('title') || label.className);
        })()`);
    }

    /** Visible text in `within` that is hard to read on what is behind it: a contrast below
     *  3 to 1, the least WCAG allows even for large text. Placeholders and disabled controls,
     *  which are meant to be faint, are left out. */
    async hardToRead(within = 'body'): Promise<string[]> {
        return this.eval<string[]>(`(() => {
            const rgba = (value) => (value.match(/[\\d.]+/g) ?? []).map(Number);
            const luminance = ([r, g, b]) => {
                const linear = (channel) => { const c = channel / 255; return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4; };
                return 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
            };
            const over = ([r, g, b, a = 1], [br, bg, bb]) => [r * a + br * (1 - a), g * a + bg * (1 - a), b * a + bb * (1 - a)];
            // The colour behind an element: its own and its ancestors' backgrounds, laid on white.
            const behind = (element) => {
                const layers = [];
                for (let node = element; node; node = node.parentElement) {
                    const colour = rgba(getComputedStyle(node).backgroundColor);
                    if (colour.length >= 3 && (colour[3] ?? 1) > 0) layers.push(colour);
                    if ((colour[3] ?? 0) === 1 || (colour.length === 3)) break;
                }
                return layers.reverse().reduce((base, layer) => over(layer, base), [255, 255, 255]);
            };
            const found = [];
            for (const element of document.querySelectorAll(${JSON.stringify(within)} + ' *')) {
                const own = [...element.childNodes].filter((node) => node.nodeType === 3).map((node) => node.textContent.trim()).join(' ').trim();
                if (!own || element.offsetParent === null || element.closest('[disabled], .xterm, svg')) continue;
                const style = getComputedStyle(element);
                if (style.visibility === 'hidden' || Number(style.opacity) < 0.3) continue;
                const background = behind(element);
                const text = over(rgba(style.color), background);
                const [light, dark] = [luminance(text), luminance(background)].sort((a, b) => b - a);
                const ratio = (light + 0.05) / (dark + 0.05);
                if (ratio < 3) found.push(own.slice(0, 40) + ' (' + ratio.toFixed(2) + ')');
            }
            return found;
        })()`);
    }

    /** Whether the page is wider than the window, so it scrolls sideways. */
    async overflowsSideways(): Promise<boolean> {
        return this.eval<boolean>('document.documentElement.scrollWidth > window.innerWidth');
    }

    /** Click open the form dropdown that keeps its value in `#id`, and wait until its menu is in place, its pick highlighted. */
    async openMenu(id: string): Promise<void> {
        await this.click(`#${id} ~ [data-select-toggle]`);
        await this.waitFor(
            `!!document.activeElement?.matches('.select-menu.open [data-select-value]') && document.activeElement.closest('.select-menu').querySelector(':scope > input').id === '${id}'`,
            `the menu of #${id} to open`,
        );
    }

    /** How far the open form dropdown's menu is from its button: its left edges, and the gap between them, above or below. */
    async menuOffset(): Promise<{ left: number; gap: number }> {
        return this.eval(`(() => {
            const open = document.querySelector('.select-menu.open');
            const button = open.querySelector('[data-select-toggle]').getBoundingClientRect();
            const menu = open.querySelector('[role="listbox"]').getBoundingClientRect();
            return { left: Math.round(menu.left - button.left), gap: Math.round(menu.top >= button.bottom ? menu.top - button.bottom : button.top - menu.bottom) };
        })()`);
    }

    /** Pick `value` in the form dropdown that keeps it in `#id` (select-menu.ts), with the mouse as a person would. */
    async pick(id: string, value: string): Promise<void> {
        await this.openMenu(id);
        await this.click(`.select-menu.open > [role="listbox"] [data-select-value="${value}"]`);
        await this.waitFor(`document.querySelector('#${id}').value === '${value}' && !document.querySelector('.select-menu.open')`, `${value} to be picked in #${id}`);
    }

    /** Whether the middle of what `selector` matches is what a click there would reach: nothing covers it or cuts it off. */
    async onTop(selector: string): Promise<boolean> {
        return this.eval<boolean>(`(() => {
            const element = document.querySelector(${JSON.stringify(selector)});
            if (!element) return false;
            const box = element.getBoundingClientRect();
            const hit = document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2);
            return !!hit && (hit === element || element.contains(hit));
        })()`);
    }

    async visible(selector: string): Promise<boolean> {
        return this.eval<boolean>(
            `(() => { const e = document.querySelector(${JSON.stringify(selector)}); if (!e) return false; const r = e.getBoundingClientRect(); return r.width > 0 && r.height > 0 && getComputedStyle(e).visibility !== 'hidden'; })()`,
        );
    }

    async text(selector: string): Promise<string> {
        return this.eval<string>(`document.querySelector(${JSON.stringify(selector)})?.innerText ?? ''`);
    }

    /** The calls the UI made of `command`, oldest first. */
    async calls(command: string): Promise<Record<string, unknown>[]> {
        return this.eval(`window.vixenFake.callsOf(${JSON.stringify(command)}).map((call) => call.args)`);
    }

    /** Send an event as Rust would. */
    async emit(event: string, payload: unknown): Promise<void> {
        await this.eval(`window.vixenFake.emit(${JSON.stringify(event)}, ${JSON.stringify(payload)})`);
    }

    /** What went wrong on the page: errors, error toasts, and commands the fake doesn't know. */
    async problems(): Promise<string[]> {
        const toasts = await this.eval<string[]>(`[...document.querySelectorAll('.toast.error')].map((toast) => toast.innerText)`);
        const unhandled = await this.eval<string[]>('window.vixenFake.unhandled');
        return [...this.errors, ...toasts.map((toast) => `toast: ${toast}`), ...unhandled.map((command) => `unhandled: ${command}`)];
    }

    /** Save a picture of the page, to look at when a test fails. */
    async screenshot(name: string): Promise<string> {
        const { data } = (await this.send('Page.captureScreenshot', { format: 'png' })) as { data: string };
        const dir = join(tmpdir(), 'vixen-ui-screenshots');
        mkdirSync(dir, { recursive: true });
        const file = join(dir, `${name}.png`);
        writeFileSync(file, Buffer.from(data, 'base64'));
        return file;
    }

    async close(): Promise<void> {
        await this.chrome.send('Target.closeTarget', { targetId: await this.targetId() });
    }

    private async targetId(): Promise<string> {
        const { targetInfo } = (await this.send('Target.getTargetInfo')) as { targetInfo: { targetId: string } };
        return targetInfo.targetId;
    }
}
