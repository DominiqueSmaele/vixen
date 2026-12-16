// The UI end to end, in headless Chrome: npm run test:ui. Each test starts the app afresh
// and fails on any page error, error toast, or command the fake backend doesn't know.
// A screenshot of how each test ended is saved, to look at when one fails.

import type { ViteDevServer } from 'vite-plus';
import { afterAll, afterEach, beforeAll, expect, test } from 'vitest';
import type { Scenario } from './fake-backend.ts';
import { Chrome, type Page, startUi } from './harness.ts';

let server: ViteDevServer;
let chrome: Chrome;
let page: Page | undefined;

beforeAll(async () => {
    server = await startUi();
    chrome = Chrome.launch();
});

afterAll(async () => {
    chrome?.close();
    await server?.close();
});

afterEach(async (context) => {
    if (!page) return;
    const shot = await page.screenshot(context.task.name.replaceAll(/\W+/g, '-'));
    const problems = await page.problems();
    await page.close();
    page = undefined;
    expect(problems, `see ${shot}`).toEqual([]);
});

async function open(scenario: Scenario = {}, size?: { width: number; height: number }): Promise<Page> {
    page = await chrome.open(server.resolvedUrls?.local[0] ?? '', scenario, size);
    return page;
}

/** Open the sidebar's Settled group and the task `id`. */
async function openTask(page: Page, id: string): Promise<void> {
    if (!(await page.visible(`.task-card[data-agent="${id}"]`))) await page.click('[data-toggle-group="settled"]');
    await page.click(`.task-card[data-agent="${id}"]`);
    await page.waitFor(`document.querySelector('.crumb-title')`, 'the task to open');
}

const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));

test('the app starts on a new task with its finished tasks under Settled', async () => {
    const page = await open();
    expect(await page.text('#agent-main')).toContain('What should we work on?');
    await page.click('[data-toggle-group="settled"]');
    expect(await page.text('#task-pane')).toContain('Add a confirmation page after signing up');
    expect(await page.text('#task-pane')).toContain('Explain how checkout works');
});

for (const size of [
    { width: 1240, height: 800 },
    { width: 1000, height: 700 },
]) {
    test(`nothing in the composer or a task is cut off at ${size.width} wide`, async () => {
        const page = await open({}, size);
        expect(await page.clipped('#agent-main'), 'new task').toEqual([]);
        await openTask(page, 'ready');
        await page.waitFor(`document.querySelector('.side-panel .panel-row')`);
        expect(await page.clipped('#agent-main'), 'open task').toEqual([]);
        expect(await page.overflowsSideways()).toBe(false);
    });
}

test('in a wide window the new task’s controls fit on one row', async () => {
    const page = await open({}, { width: 1400, height: 800 });
    const tops = await page.eval<number[]>(
        `[...document.querySelectorAll('#new-agent-composer .composer-bar :is(.dropdown-button, .picker-button, .send-button)')].map((control) => control.getBoundingClientRect().top)`,
    );
    expect(Math.max(...tops) - Math.min(...tops), 'all on one row').toBeLessThan(12);
});

test('opening the usage card keeps the window’s content', async () => {
    const page = await open();
    const before = await page.text('#agent-main');
    await page.click('#usage-ring');
    expect(await page.visible('#usage-card')).toBe(true);
    expect(await page.text('#usage-card')).toContain('This session');
    expect(await page.visible('#view-agents')).toBe(true);
    expect(await page.text('#agent-main')).toBe(before);
    await page.press('Escape');
    expect(await page.visible('#usage-card')).toBe(false);
});

test('each button in the sidebar footer shows its view', async () => {
    const page = await open();
    for (const view of ['mail', 'services', 'settings']) {
        await page.click(`.nav-item[data-view="${view}"]`);
        await page.waitFor(`document.querySelector('#view-${view}.active')`, `the ${view} view`);
        expect((await page.text(`#view-${view}`)).length, view).toBeGreaterThan(20);
        expect(await page.clipped(`#view-${view}`), view).toEqual([]);
    }
    await page.click('[data-action="new-task"]');
    await page.waitFor(`document.querySelector('#view-agents.active')`, 'the agents view');
    expect(await page.text('#agent-main')).toContain('What should we work on?');
});

test('a task that only reads shows no branch and no worktree rows', async () => {
    const page = await open();
    await openTask(page, 'looking');
    await page.waitFor(`document.querySelector('.side-panel')`);
    const panel = await page.text('.side-panel');
    expect(panel).toContain('No worktree yet');
    expect(panel).not.toContain('vixen/explain-how-checkout-works');
    expect(panel).not.toContain('Changes');
    expect(await page.text('#task-pane')).toContain('No branch yet');
});

test('a task with a worktree shows its branch, app and Changes', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.waitFor(`document.querySelector('.side-panel')?.innerText.includes('+2')`, 'the Changes count');
    const panel = await page.text('.side-panel');
    expect(panel).toContain('vixen/add-a-confirmation-page-after-signing-up');
    expect(panel).toContain('shop_add_a_confirmation_page');
    expect(await page.text('#agent-main')).toContain('confirmation page');
});

test('Changes loads again while the agent works, once an edit finishes', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.waitFor(`window.vixenFake.callsOf('agent_diff').length > 0`);
    const before = (await page.calls('agent_diff')).length;
    const edit = { kind: 'tool', id: 't9', name: 'Edit', summary: 'cart.js', input: {}, output: null, is_error: false };
    await page.emit('agent-entry', { agent_id: 'ready', index: 4, entry: edit });
    await sleep(1200);
    expect((await page.calls('agent_diff')).length, 'not while the edit runs').toBe(before);
    await page.emit('agent-entry', { agent_id: 'ready', index: 4, entry: { ...edit, output: 'Edited' } });
    await page.waitFor(`window.vixenFake.callsOf('agent_diff').length > ${before}`, 'the diff to load again');
});

test('the terminal opens with ⌘J, runs what is typed, and starts again after its shell ends', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.press('j', { meta: true });
    await page.waitFor(`document.querySelector('#terminal-panel .xterm')`, 'the terminal');
    const [opened] = await page.calls('open_terminal');
    expect(opened.id).toBe('ready');
    expect(opened.cols).toBeGreaterThan(20);
    expect(opened.rows).toBeGreaterThan(5);

    await page.waitFor(`document.activeElement?.closest('.xterm')`, 'the keyboard in the terminal');
    await page.type('ls -la');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('#terminal-panel .xterm-rows')?.innerText.includes('ran: ls -la')`, 'the shell to answer');
    const typed = (await page.calls('write_terminal')).map((call) => call.data).join('');
    expect(typed).toBe('ls -la\r');

    await page.emit('terminal-exited', { agent_id: 'ready' });
    await page.waitFor(`document.querySelector('#terminal-panel .xterm-rows')?.innerText.includes('The shell ended')`);
    await page.type('x');
    await page.waitFor(`window.vixenFake.callsOf('open_terminal').length === 2`, 'a key to start a new shell');

    await page.press('j', { meta: true });
    await page.waitFor(`!document.querySelector('#terminal-panel')`, 'the terminal to hide');
    expect(await page.calls('close_terminal'), 'hiding keeps the shell').toEqual([]);
    await page.press('j', { meta: true });
    await page.waitFor(`document.querySelector('#terminal-panel .xterm-rows')?.innerText.includes('ran: ls -la')`, 'the same screen back');
    expect((await page.calls('open_terminal')).length).toBe(2);
});

test('the terminal of a task that only reads waits for its worktree, then opens', async () => {
    const page = await open();
    await openTask(page, 'looking');
    await page.press('j', { meta: true });
    await page.waitFor(`document.querySelector('#terminal-panel')`);
    expect(await page.text('#terminal-panel')).toContain('only reads your project');
    expect(await page.calls('open_terminal')).toEqual([]);

    const agents = await page.eval<{ id: string }[]>(`window.__TAURI__.core.invoke('list_agents')`);
    const looking = agents.find((agent) => agent.id === 'looking');
    await page.emit('agent-changed', { ...looking, looking: false, base_commit: 'def456', status: 'working' });
    await page.waitFor(`document.querySelector('#terminal-panel .xterm')`, 'the terminal to open');
    expect((await page.calls('open_terminal'))[0].id).toBe('looking');
});

test('Allow all can be picked for a new task and in Settings', async () => {
    const page = await open();
    await page.click('[data-agent-permission-menu]');
    await page.waitFor(`document.querySelector('[data-agent-permission="allowAll"]')`);
    await page.click('[data-agent-permission="allowAll"]');
    expect(await page.text('.permission-picker .dropdown-button-label')).toBe('Allow all');
    await page.click('#new-agent-input');
    await page.type('Clean up the cart');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.unhandled.includes('create_agent')`, 'the task to be asked for');
    // The fake has no answer for create_agent; what the UI asked is what counts.
    const [created] = await page.calls('create_agent');
    expect(created.permissionMode).toBe('allowAll');
    await page.eval(`window.vixenFake.unhandled.length = 0; document.querySelectorAll('.toast').forEach((toast) => toast.remove())`);

    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="agents"]');
    await page.click('[data-pref="permission_mode"][data-value="allowAll"]');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').length > 0`);
    const saved = (await page.calls('save_preferences')).at(-1) as { preferences: { permission_mode: string } };
    expect(saved.preferences.permission_mode).toBe('allowAll');
});

test('a caught mail opens with its message and its links', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="mail"]');
    await page.click('.mail-item[data-id="m1"]');
    await page.waitFor(`window.vixenFake.callsOf('get_mail').length > 0`);
    await page.waitFor(`document.querySelector('#view-mail')?.innerText.includes('Confirm your email address')`);
    expect(await page.clipped('#view-mail')).toEqual([]);
});
