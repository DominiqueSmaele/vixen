// The UI end to end, in headless Chrome: npm run test:ui. Each test starts the app afresh
// and fails on any page error, error toast, or command the fake backend doesn't know.
// A screenshot of how each test ended is saved, to look at when one fails.

import type { ViteDevServer } from 'vite-plus';
import { afterAll, afterEach, beforeAll, expect, test } from 'vitest';
import type { Scenario } from './fake-backend.ts';
import type { AgentView } from '../rust/AgentView.ts';
import type { Entry } from '../rust/Entry.ts';
import type { ProjectAction } from '../rust/ProjectAction.ts';
import { agent, archivedTask, branch, kind, model, project, provider, searchService, withPullRequest } from '../tests/fixtures.ts';
import { Chrome, type Page, startUi, type Viewport } from './harness.ts';

let server: ViteDevServer;
let chrome: Chrome;
let page: Page | undefined;

beforeAll(async () => {
    server = await startUi();
    chrome = Chrome.launch();
});

afterAll(async () => {
    await chrome?.close();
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

async function open(scenario: Scenario | null = {}, viewport?: Viewport): Promise<Page> {
    page = await chrome.open(server.resolvedUrls?.local[0] ?? '', scenario, viewport);
    return page;
}

/** Wait until the Databases drawer has finished sliding in or out. */
async function drawerStill(page: Page): Promise<void> {
    await page.waitFor(`document.querySelector('#db-drawer').getAnimations().length === 0`, 'the drawer to finish sliding');
}

/** Open the task `id`, opening the sidebar's Settled group first if it's there. */
async function openTask(page: Page, id: string): Promise<void> {
    if (!(await page.visible(`.task-card[data-agent="${id}"]`))) await page.click('[data-toggle-group="settled"]');
    await page.click(`.task-card[data-agent="${id}"]`);
    await page.waitFor(`document.querySelector('.crumb-title')`, 'the task to open');
}

/** Open a tab of the Services view. */
async function openServices(page: Page, tab: 'services' | 'languages' = 'services'): Promise<void> {
    await page.click('.nav-item[data-view="services"]');
    await page.click(`[data-services-tab="${tab}"]`);
    await page.waitFor(`document.querySelector('[data-services-for="${tab}"] .service-card')`, `the ${tab}`);
}

/** Open Settings at the projects' apps. */
async function openApps(page: Page): Promise<void> {
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="apps"]');
    await page.waitFor(`document.querySelector('.app-row')`, 'the apps');
}

/** Pick an item of an app's menu. */
async function pickFromMenu(page: Page, button: string, item: string): Promise<void> {
    await page.click(button);
    await page.clickText('.context-menu button', item);
}

/** Wait until the bar that finishes the open task has this title. */
async function barSays(page: Page, title: string): Promise<void> {
    await page.waitFor(`document.querySelector('#finish-bar .finish-title')?.innerText.trim() === ${JSON.stringify(title)}`, `the bar to say “${title}”`);
}

const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));

test('the app starts on a new task with its finished tasks under Settled', async () => {
    const page = await open();
    expect(await page.text('#new-task-heading')).toBe('What should we build in Shop?');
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
        `[...document.querySelectorAll('#new-agent-composer .composer-bar :is(.dropdown-button, .plus-button, .composer-chip, .send-button)')].map((control) => control.getBoundingClientRect().top)`,
    );
    expect(Math.max(...tops) - Math.min(...tops), 'all on one row').toBeLessThan(12);
});

test('the button that starts a new task is grey until there is a message, and the project sits in a tray under the box', async () => {
    const page = await open();
    const colour = () => page.eval<string>(`getComputedStyle(document.querySelector('#new-agent-composer .send-button')).backgroundColor`);
    const waiting = await colour();
    await page.click('#new-agent-input');
    await page.type('Fix the footer');
    const ready = await colour();
    expect(ready).not.toBe(waiting);
    await page.eval(`(() => { const box = document.querySelector('#new-agent-input'); box.value = ''; box.dispatchEvent(new Event('input', { bubbles: true })); })()`);
    expect(await colour(), 'emptied').toBe(waiting);
    await giveFiles(page, '#new-agent-composer', 'drop', [['slow.log', 10]]);
    await page.waitFor(`document.querySelector('#new-agent-composer .file-chip')`, 'the file');
    expect(await colour(), 'a file alone starts nothing').toBe(waiting);
    await page.click('#new-agent-composer .send-button');
    expect(await page.calls('create_agent')).toEqual([]);

    const [box, tray] = await Promise.all([page.box('#new-agent-composer'), page.box('.composer-under')]);
    expect([tray.x, tray.width]).toEqual([box.x, box.width]);
    expect(tray.y, 'no gap between them').toBeLessThan(box.y + box.height);
    for (const control of ['[data-agent-project-menu]', '.access-button']) expect(await page.onTop(control), control).toBe(true);
});

const fiftyProjects = Array.from({ length: 49 }, (_, index) => {
    const name = `project-${String(index + 1).padStart(2, '0')}`;
    return project({ id: name, name, path: `/Users/me/code/${name}` });
});

test('with fifty projects the composer shows one project menu that finds them as you type', async () => {
    const page = await open({ projects: fiftyProjects }, { width: 1000, height: 700 });
    expect(await page.eval<number>(`document.querySelectorAll('#agent-main [data-choose-project]').length`), 'no project pills').toBe(0);
    expect(await page.text('#project-slot')).toContain('shop · origin/main');

    await page.click('[data-agent-project-menu]');
    await page.waitFor(`document.activeElement?.id === 'project-search'`, 'the search to take the keyboard');
    const listed = await page.eval<string[]>(`[...document.querySelectorAll('#project-menu-list [data-choose-project]')].map((row) => row.dataset.chooseProject)`);
    expect(listed).toHaveLength(50);
    expect(listed[0], 'the project with tasks comes first').toBe('shop');
    expect(await page.clipped('.project-menu')).toEqual([]);

    await page.type('ject-42');
    await page.waitFor(`document.querySelectorAll('#project-menu-list [data-choose-project]').length === 1`, 'one project to match');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('#project-slot')?.innerText.includes('project-42 · origin/main')`, 'project-42 to be chosen');
    expect(await page.visible('.project-menu'), 'the menu closes').toBe(false);
    expect(await page.calls('create_agent'), 'Enter in the search starts nothing').toEqual([]);
    expect(await page.clipped('#agent-main')).toEqual([]);
});

test('the project menu also picks the branch to start from', async () => {
    const page = await open();
    await page.click('[data-agent-project-menu]');
    await page.type('dev');
    await page.waitFor(`!document.querySelector('#project-menu-list [data-choose-project]')`, 'only branches to match');
    await page.click('[data-agent-base="develop"]');
    await page.waitFor(`document.querySelector('#project-slot')?.innerText.includes('shop · develop')`, 'develop to be chosen');
    await page.click('#new-agent-input');
    await page.type('Fix the cart');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('create_agent').length === 1`, 'the agent to start');
    expect((await page.calls('create_agent'))[0]).toMatchObject({ projectId: 'shop', baseBranch: 'develop' });
});

test('a task works on the picked branch itself when its chip is switched', async () => {
    const page = await open();
    await page.click('[data-agent-project-menu]');
    await page.waitFor(`document.querySelector('[data-agent-base="develop"]')`, 'the branches');
    expect(await page.visible('[data-action="toggle-on-base"]'), 'nothing to choose for the default branch').toBe(false);
    await page.click('[data-agent-base="develop"]');
    await page.waitFor(`document.querySelector('[data-action="toggle-on-base"]')?.innerText.includes('New branch')`, 'a new branch by default');
    await page.click('[data-action="toggle-on-base"]');
    await page.waitFor(`document.querySelector('[data-action="toggle-on-base"]')?.innerText.includes('Works on develop')`, 'the chip to say so');
    expect(await page.clipped('#agent-main')).toEqual([]);
    await page.click('#new-agent-input');
    await page.type('Finish it');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('create_agent').length === 1`, 'the agent to start');
    expect((await page.calls('create_agent'))[0]).toMatchObject({ onBranch: 'develop', pullRequest: null });
});

test('a linked pull request of the project is worked on, unless its chip is dismissed', async () => {
    const page = await open();
    await page.click('[data-agent-project-menu]');
    await page.waitFor(`document.querySelector('[data-agent-base="develop"]')`, 'the project’s repositories to be known');
    await page.press('Escape');
    await page.click('#new-agent-input');
    await page.type('Finish https://github.com/acme/shop/pull/12');
    await page.waitFor(`document.querySelector('[data-action="dismiss-pull-request"]')?.innerText.includes('On pull request #12')`, 'the chip');
    expect(await page.eval<string>(`document.activeElement?.id`), 'typing goes on').toBe('new-agent-input');
    await page.click('[data-action="dismiss-pull-request"]');
    await page.waitFor(`!document.querySelector('[data-action="dismiss-pull-request"]')`, 'the chip to go');
    await page.click('#new-agent-input');
    await page.type(' https://github.com/acme/shop/pull/12');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('create_agent').length === 1`, 'the agent to start');
    expect((await page.calls('create_agent'))[0]).toMatchObject({ onBranch: null, pullRequest: null });

    await page.click('[data-action="new-task"]');
    await page.waitFor(`document.querySelector('#new-agent-input')`, 'the composer again');
    await page.click('#new-agent-input');
    await page.type('Finish https://github.com/acme/shop/pull/12');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('create_agent').length === 2`, 'the second agent to start');
    expect((await page.calls('create_agent'))[1]).toMatchObject({ onBranch: null, pullRequest: 'https://github.com/acme/shop/pull/12' });
});

test('the project menu offers local branches and each remote’s, under their own headings', async () => {
    const page = await open();
    await page.click('[data-agent-project-menu]');
    await page.waitFor(`document.querySelector('[data-agent-base="origin/release-2"]')`, 'the branches on origin, after the local ones');
    const rows = await page.eval<string[]>(
        `[...document.querySelectorAll('#project-menu-list :is(.dropdown-group, [data-agent-base])')].map((row) => row.dataset.agentBase ?? '# ' + row.textContent.trim())`,
    );
    expect(rows).toEqual(['# Projects', '# Local branches', 'main', 'develop', '# origin', 'origin/release-2', 'origin/main', '# upstream', 'upstream/main']);
    const selected = await page.eval<string[]>(`[...document.querySelectorAll('#project-menu-list [data-agent-base][aria-selected="true"]')].map((row) => row.dataset.agentBase)`);
    expect(selected, 'what is pushed is the default, not the local main').toEqual(['origin/main']);
    await page.click('[data-agent-base="origin/release-2"]');
    await page.waitFor(`document.querySelector('#project-slot')?.innerText.includes('shop · origin/release-2')`, 'origin/release-2 to be chosen');
    await page.click('#new-agent-input');
    await page.type('Fix the release');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('create_agent').length === 1`, 'the agent to start');
    expect((await page.calls('create_agent'))[0]).toMatchObject({ projectId: 'shop', baseBranch: 'origin/release-2' });
});

test('common shortcuts switch views, step through tasks, stop an agent and list themselves', async () => {
    const working = agent({ id: 'busy', project_id: 'shop', title: 'Speed up the cart', status: 'working', running: true, base_commit: 'abc' });
    const page = await open({ agents: [working, agent({ id: 'other', project_id: 'shop', title: 'Fix the footer', base_commit: 'abc' })] });
    await page.press(',', { meta: true });
    await page.waitFor(`document.querySelector('#view-settings')?.classList.contains('active')`, '⌘, to open Settings');
    await page.press('2', { meta: true });
    await page.waitFor(`document.querySelector('#view-mail')?.classList.contains('active')`, '⌘2 to open Mail');
    await page.press('3', { meta: true });
    await page.waitFor(`document.querySelector('#view-services')?.classList.contains('active')`, '⌘3 to open Services');

    if (!(await page.visible('.task-card[data-agent="other"]'))) await page.click('[data-toggle-group="settled"]');
    const order = await page.eval<string[]>(`[...document.querySelectorAll('#task-list [data-agent], #task-groups [data-agent]')].map((card) => card.dataset.agent)`);
    expect([...order].sort()).toEqual(['busy', 'other']);
    await page.press('ArrowDown', { meta: true, alt: true });
    await page.waitFor(`document.querySelector('.task-card.selected')?.dataset.agent === '${order[0]}'`, '⌥⌘↓ to open the first task');
    expect(await page.eval<boolean>(`document.querySelector('#view-agents')?.classList.contains('active')`), 'back on the tasks').toBe(true);
    await page.press('}', { meta: true, shift: true });
    await page.waitFor(`document.querySelector('.task-card.selected')?.dataset.agent === '${order[1]}'`, '⌘⇧] to open the next');
    await page.press('ArrowUp', { meta: true, alt: true });
    await page.waitFor(`document.querySelector('.task-card.selected')?.dataset.agent === '${order[0]}'`, '⌥⌘↑ to go back');

    if (order[0] !== 'busy') await page.press('ArrowDown', { meta: true, alt: true });
    await page.waitFor(`document.querySelector('.task-card.selected')?.dataset.agent === 'busy'`, 'the working task');
    await page.press('.', { meta: true });
    await page.waitFor(`window.vixenFake.callsOf('stop_agent').length === 1`, '⌘. to stop it');
    expect((await page.calls('stop_agent'))[0]).toEqual({ id: 'busy' });

    await page.click('[data-toggle-group="settled"]');
    await page.press('l', { meta: true });
    await page.waitFor(`document.activeElement?.id === 'agent-input'`, '⌘L to put the keyboard in the message box');
    await page.press('f', { meta: true });
    await page.waitFor(`document.activeElement?.id === 'task-search'`, '⌘F to search tasks');

    await page.press('/', { meta: true });
    await page.waitFor(`!document.querySelector('#dialog').hidden`, '⌘/ to list the shortcuts');
    expect(await page.text('#dialog-body')).toContain('Next task');
    expect(await page.text('#dialog-body')).toContain('⌥⌘↓');
    expect(await page.clipped('#dialog')).toEqual([]);
    await page.press('Escape');
    await page.waitFor(`document.querySelector('#dialog').hidden`, 'Escape to close it');
});

/** What the row of `action` in the list of shortcuts shows as its keys. */
const keysShown = (action: string) => `document.querySelector('[data-shortcut-change="${action}"]')?.innerText`;

test('a shortcut is changed by pressing its new keys, and every place shows and uses them', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.press('/', { meta: true });
    await page.click('[data-shortcut-change="terminal"]');
    await page.waitFor(`${keysShown('terminal')} === 'Press keys…'`, 'the row to wait for keys');
    await page.press('c', { meta: true });
    await page.waitFor(`document.querySelector('.shortcut-note')?.innerText.includes('macOS uses ⌘C')`, '⌘C to be refused');
    await page.press('x');
    await page.waitFor(`document.querySelector('.shortcut-note')?.innerText.includes('Hold ⌘ or ⌃')`, 'a plain letter to be refused');
    expect(await page.calls('save_preferences')).toEqual([]);
    await page.press('t', { meta: true, shift: true });
    await page.waitFor(`${keysShown('terminal')} === '⇧⌘T'`, 'the new keys');
    expect((await page.calls('save_preferences')).at(-1)).toMatchObject({ preferences: { shortcuts: { terminal: '⇧⌘T' } } });
    expect(await page.clipped('#dialog')).toEqual([]);
    await page.press('Escape');

    expect(await page.eval<string>(`document.querySelector('[data-action="toggle-terminal"]').title`)).toBe('Terminal (⇧⌘T)');
    await page.press('j', { meta: true });
    expect(await page.visible('.terminal-panel .terminal-screen'), 'the old keys do nothing').toBe(false);
    await page.press('t', { meta: true, shift: true });
    await page.waitFor(`document.activeElement?.closest('.xterm')`, 'the terminal to open');
    expect(await page.eval<string>(`document.querySelector('.terminal-head [data-action="toggle-terminal"]').title`)).toBe('Hide the terminal (⇧⌘T)');
});

test('keys another action has are only taken once you agree, and Reset All brings the defaults back', async () => {
    const page = await open();
    await page.press('/', { meta: true });
    await page.click('[data-shortcut-change="mail"]');
    await page.press('n', { meta: true });
    await page.waitFor(`document.querySelector('.shortcut-note')?.innerText.includes('⌘N is used by “New task”')`, 'the action that has it, by name');
    expect(await page.calls('save_preferences'), 'nothing changes yet').toEqual([]);
    await page.click('[data-shortcut-replace]');
    await page.waitFor(`${keysShown('mail')} === '⌘N' && ${keysShown('new-task')} === 'None'`, 'Mail to have it, and New task nothing');
    expect(await page.eval<string>(`document.querySelector('.task-search-row [data-action="new-task"]').title`), 'its tooltip names no keys').toBe('New agent');

    await page.click('[data-shortcut-clear="stop"]');
    await page.waitFor(`${keysShown('stop')} === 'None'`, 'Stop to be cleared');
    expect((await page.calls('save_preferences')).at(-1)).toMatchObject({ preferences: { shortcuts: { mail: '⌘N', 'new-task': '', stop: '' } } });
    await page.click('[data-shortcut-reset="stop"]');
    await page.waitFor(`${keysShown('stop')} === '⌘.'`, 'Stop to be reset');
    expect(await page.eval<boolean>(`!document.querySelector('[data-shortcut-clear="settings"]')`), 'Settings can’t be cleared').toBe(true);

    await page.click('[data-shortcut-reset-all]');
    await page.waitFor(`${keysShown('mail')} === '⌘2' && ${keysShown('new-task')} === '⌘N'`, 'the defaults');
    expect(await page.eval<unknown>(`window.vixenFake.callsOf('save_preferences').at(-1).args.preferences.shortcuts`)).toEqual({});
    expect(await page.eval<string>(`document.querySelector('.task-search-row [data-action="new-task"]').title`)).toBe('New agent (⌘N)');
});

test('the list of shortcuts scrolls in the smallest window, so its last button stays in reach', async () => {
    const page = await open({}, { width: 940, height: 560 });
    await page.press('/', { meta: true });
    await page.waitFor(`document.querySelector('#shortcut-editor .shortcut-row')`, 'the list');
    const dialog = await page.eval<{ top: number; bottom: number }>(
        `(({ top, bottom }) => ({ top, bottom }))(document.querySelector('#dialog-body').parentElement.getBoundingClientRect())`,
    );
    expect(dialog.top).toBeGreaterThanOrEqual(0);
    expect(dialog.bottom).toBeLessThanOrEqual(560);
    await page.clickText('.dialog-actions button', 'Done');
    await page.waitFor(`document.querySelector('#dialog').hidden`, 'the list to close');
});

test('Escape leaves a shortcut as it was, and a second closes the list', async () => {
    const page = await open();
    await page.press('/', { meta: true });
    await page.click('[data-shortcut-change="mail"]');
    await page.press('Escape');
    await page.waitFor(`${keysShown('mail')} === '⌘2'`, 'the keys it had');
    expect(await page.visible('#dialog'), 'the list stays open').toBe(true);
    await page.press('Escape');
    await page.waitFor(`document.querySelector('#dialog').hidden`, 'the list to close');
});

test('shortcuts work on a Belgian keyboard, where digits and / need other keys', async () => {
    const page = await open();
    await page.press('é', { meta: true, code: 'Digit2' });
    await page.waitFor(`document.querySelector('#view-mail')?.classList.contains('active')`, '⌘2 to open Mail');
    await page.press('/', { meta: true, shift: true, code: 'Period' });
    await page.waitFor(`!document.querySelector('#dialog').hidden`, '⌘/ to list the shortcuts');
    await page.press('Escape');
    await page.press(',', { meta: true, code: 'KeyM' });
    await page.waitFor(`document.querySelector('#view-settings')?.classList.contains('active')`, '⌘, to open Settings');
});

test('in the terminal a shortcut without ⌘ goes to the shell', async () => {
    const page = await open({ preferences: { shortcuts: { mail: 'F5', terminal: '⌘[' } } });
    await openTask(page, 'ready');
    await page.press('[', { meta: true, code: 'BracketLeft' });
    await page.waitFor(`document.activeElement?.closest('.xterm')`, 'the keyboard in the terminal');
    await page.waitFor(`window.vixenFake.callsOf('open_terminal').length === 1`, 'the shell');
    await sleep(100);
    await page.press('F5', { code: 'F5' });
    await page.waitFor(`window.vixenFake.callsOf('write_terminal').length > 0`, 'the shell to get F5');
    expect(await page.eval<boolean>(`document.querySelector('#view-agents').classList.contains('active')`), 'Mail stays closed').toBe(true);
});

/** The shop with these actions of the user's own; the scenario's tasks are in it. */
const withActions = (...actions: ProjectAction[]) => ({ noProjects: true, projects: [project({ id: 'shop', name: 'shop', settings: { ...project().settings, actions } })] });
const migrate: ProjectAction = { id: 'migrate', name: 'Run migrations', command: 'make migrate', shortcut: '⇧⌘M' };
const seed: ProjectAction = { id: 'seed', name: 'Seed the database', command: 'make seed', shortcut: '' };

test('an action is added in the project’s settings with a shortcut, and keys Vixen uses are only taken once you agree', async () => {
    const page = await open();
    await openTask(page, 'ready');
    expect(await page.visible('[data-run-action]'), 'none yet').toBe(false);
    await page.click('.side-panel [data-action="project-settings"]');
    await page.click('[data-ps-section="actions"]');
    await page.click('[data-action-add]');
    await page.type('Run migrations');
    await page.click('[data-action-field="command"]');
    await page.type('make migrate');
    await page.click('[data-action-keys]');
    await page.press('w', { meta: true });
    await page.waitFor(`document.querySelector('#ps-actions').innerText.includes('macOS uses ⌘W')`, '⌘W to be refused');
    await page.press('j', { meta: true });
    await page.waitFor(`document.querySelector('#ps-actions').innerText.includes('⌘J is used by “Show or hide the terminal”')`, 'the shortcut that has it, by name');
    await page.click('[data-action-replace]');
    await page.waitFor(`document.querySelector('[data-action-keys]').innerText === '⌘J'`, 'the action to have it');
    expect(await page.eval<string[]>(`[...document.querySelectorAll('[data-action-field]')].map((field) => field.value)`), 'what was typed stays').toEqual([
        'Run migrations',
        'make migrate',
    ]);
    expect(await page.calls('save_preferences'), 'nothing is saved before Save').toEqual([]);
    expect(await page.clipped('#dialog')).toEqual([]);
    await page.clickText('#dialog-actions button', 'Save');

    await page.waitFor(`document.querySelector('[data-run-action]')?.innerText.includes('Run migrations')`, 'it in the side panel');
    expect((await page.calls('save_project_settings')).at(-1)).toMatchObject({ settings: { actions: [{ name: 'Run migrations', command: 'make migrate', shortcut: '⌘J' }] } });
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').length === 1`, 'the terminal to give up its keys');
    expect((await page.calls('save_preferences'))[0]).toMatchObject({ preferences: { shortcuts: { terminal: '' } } });
    await page.press('j', { meta: true });
    await page.waitFor(`window.vixenFake.callsOf('run_action').length === 1`, '⌘J to run it');
    expect(await page.visible('.terminal-panel .terminal-screen')).toBe(false);
});

test('a project’s settings show one section at a time, each in full, and keep what was typed in the others', async () => {
    const page = await open({}, { width: 1000, height: 700 });
    await openTask(page, 'ready');
    await page.click('.side-panel [data-action="project-settings"]');
    const sections = await page.eval<string[]>(`[...document.querySelectorAll('[data-ps-section]')].map((button) => button.dataset.psSection)`);
    expect(sections).toEqual(['agents', 'permissions', 'worktrees', 'app', 'languages', 'git', 'actions']);
    await page.waitFor(`document.querySelector('.dialog').getAnimations().length === 0`, 'the dialog to finish opening');
    const before = await page.box('.dialog');
    for (const section of sections) {
        await page.click(`[data-ps-section="${section}"]`);
        expect(await page.eval<string[]>(`[...document.querySelectorAll('.project-settings section')].filter((part) => part.offsetParent).map((part) => part.id)`)).toEqual([
            `ps-section-${section}`,
        ]);
        expect(await page.clipped('#dialog'), section).toEqual([]);
        expect(await page.eval<boolean>(`(({ scrollWidth, clientWidth }) => scrollWidth > clientWidth)(document.querySelector('.project-settings-panels'))`), section).toBe(false);
        expect(await page.box('.dialog'), 'the dialog keeps its size').toEqual(before);
    }
    await page.click('[data-ps-section="app"]');
    await page.click('#ps-dev');
    await page.type('make serve');
    await page.click('[data-ps-section="worktrees"]');
    await page.clickText('#dialog-actions button', 'Save');
    await page.waitFor(`window.vixenFake.callsOf('save_project_settings').length === 1`, 'the settings to be saved');
    expect((await page.calls('save_project_settings'))[0]).toMatchObject({ settings: { dev_command: 'make serve' } });

    await page.click('.side-panel [data-action="project-settings"]');
    await page.waitFor(`document.querySelector('#ps-section-worktrees')?.offsetParent`, 'the section shown last');
});

test('settings that can’t be saved open again with the action as typed', async () => {
    const page = await open({ ...withActions(migrate) });
    await openTask(page, 'ready');
    await page.click('.side-panel [data-action="project-settings"]');
    await page.click('[data-ps-section="actions"]');
    await page.click('[data-action-add]');
    await page.type('Seed');
    await page.eval(`window.vixenFake.refuse('save_project_settings', '“Seed” needs a command to run.', 1)`);
    await page.clickText('#dialog-actions button', 'Save');
    await page.waitFor(`document.querySelector('.toast.error')`, 'why it couldn’t be saved');
    await page.eval(`document.querySelector('.toast.error').remove()`);
    await page.waitFor(`document.querySelectorAll('[data-action-row]').length === 2`, 'the settings to open again');
    expect(await page.visible('[data-action-add]'), 'in the section they were in').toBe(true);
    expect(await page.eval<string>(`document.querySelectorAll('[data-action-field="name"]')[1].value`)).toBe('Seed');
});

test('an action runs from the side panel, shows its output as it comes and how it ended, and can be stopped', async () => {
    const page = await open({ ...withActions(migrate) });
    await openTask(page, 'ready');
    await page.click('[data-run-action="migrate"]');
    await page.waitFor(`document.querySelector('#log-output').innerText.includes('running make migrate')`, 'its output');
    expect(await page.calls('run_action'), 'by its id alone').toEqual([{ id: 'ready', actionId: 'migrate' }]);
    expect(await page.text('#log-subtitle')).toBe('Running… · $ make migrate');
    await page.eval(`window.vixenFake.actionPrints('ready', 'migrate', 'created the orders table')`);
    await page.waitFor(`document.querySelector('#log-output').innerText.includes('created the orders table')`, 'what it prints next');
    await page.waitFor(`document.querySelector('#log-drawer').getAnimations().length === 0`, 'the drawer to finish sliding');
    await page.click('#log-stop');
    await page.waitFor(`document.querySelector('#log-subtitle').innerText.startsWith('Stopped')`, 'it to stop');
    expect((await page.text('#log-output')).match(/running make migrate/g), 'each line once').toHaveLength(1);
    expect(await page.visible('#log-stop'), 'nothing left to stop').toBe(false);
    await page.press('Escape');
    await page.waitFor(`document.querySelector('[data-run-action]').innerText.includes('Stopped')`, 'the panel to say so');

    // Out of sight, a notice says how it ended.
    await page.press('m', { meta: true, shift: true });
    await page.waitFor(`document.querySelector('#log-subtitle').innerText.startsWith('Running')`, 'the shortcut to run it again');
    await page.press('Escape');
    await page.eval(`window.vixenFake.actionPrints('ready', 'migrate', '✕ Failed with exit code 2.', { state: 'failed', exit_code: 2 })`);
    await page.waitFor(`document.querySelector('.toast')?.innerText.includes('“Run migrations” failed with exit code 2.')`, 'the notice');
    expect(await page.text('[data-run-action]')).toContain('Failed');
});

test('several actions are a menu in the side panel, and ⌘K runs them too', async () => {
    const page = await open({ ...withActions(migrate, seed) });
    await openTask(page, 'ready');
    await page.click('[data-panel-menu="actions"]');
    await page.waitFor(`document.querySelector('.context-menu')?.innerText.includes('⇧⌘M')`, 'the menu, with the shortcut');
    await page.clickText('.context-item', 'Seed the database');
    await page.waitFor(`document.querySelector('#log-output').innerText.includes('running make seed')`, 'the output');
    await page.press('Escape');
    await page.click('[data-panel-menu="actions"]');
    await page.waitFor(`document.querySelector('.context-menu')?.innerText.includes('Stop “Seed the database”')`, 'a way to stop it');
    await page.press('Escape');

    await page.press('k', { meta: true });
    await page.type('migr');
    await page.waitFor(`document.querySelector('.palette-item.active')?.innerText.includes('Run migrations')`, 'the action in ⌘K');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('run_action').at(-1)?.args.actionId === 'migrate'`, 'it to run');
    await page.press('Escape');
    // Running already: its output shows, and it isn't started twice.
    await page.press('m', { meta: true, shift: true });
    await page.waitFor(`document.querySelector('#log-output').innerText.includes('running make migrate')`, 'the output');
    expect(await page.calls('run_action')).toHaveLength(2);
});

test('an action removed from the settings while it runs can still be stopped', async () => {
    const page = await open({ ...withActions(migrate) });
    await openTask(page, 'ready');
    await page.click('[data-run-action="migrate"]');
    await page.waitFor(`document.querySelector('#log-output').innerText.includes('running make migrate')`, 'it to run');
    await page.press('Escape');
    await page.click('.side-panel [data-action="project-settings"]');
    await page.click('[data-ps-section="actions"]');
    await page.click('[data-action-remove]');
    await page.clickText('#dialog-actions button', 'Save');
    await page.waitFor(`window.vixenFake.callsOf('save_project_settings').length === 1 && document.querySelector('#dialog').hidden`, 'it to be removed');
    await page.click('[data-panel-menu="actions"]');
    await page.clickText('.context-item', 'Stop “Run migrations”');
    await page.waitFor(`!document.querySelector('[data-run-action]')`, 'it to stop and leave the panel');
    expect(await page.calls('stop_action')).toEqual([{ id: 'ready', actionId: 'migrate' }]);
});

test('a task without a worktree says so instead of running an action', async () => {
    const page = await open({ ...withActions(migrate) });
    await openTask(page, 'looking');
    await page.click('[data-run-action="migrate"]');
    await page.waitFor(`document.querySelector('.toast.error')?.innerText.includes('no worktree yet')`, 'the reason');
    await page.eval(`document.querySelector('.toast.error').remove()`);
    expect(await page.eval<boolean>(`document.querySelector('#log-drawer').classList.contains('open')`)).toBe(false);
});

test('in the terminal an action’s shortcut runs it, and a new task’s page runs none', async () => {
    const page = await open({ ...withActions(migrate) });
    await page.press('m', { meta: true, shift: true });
    await openTask(page, 'ready');
    expect(await page.calls('run_action'), 'no task was open').toEqual([]);
    await page.press('j', { meta: true });
    await page.waitFor(`document.activeElement?.closest('.xterm')`, 'the keyboard in the terminal');
    await page.press('m', { meta: true, shift: true });
    await page.waitFor(`window.vixenFake.callsOf('run_action').length === 1`, 'it to run');
    expect(await page.calls('write_terminal'), 'the shell gets nothing').toEqual([]);
});

test('a shortcut a project’s action has is offered to be replaced, and the list shows the action', async () => {
    const page = await open({ ...withActions(migrate) });
    await openTask(page, 'ready');
    await page.press('/', { meta: true });
    expect(await page.text('#dialog-body')).toContain('Run migrations');
    await page.click('[data-shortcut-change="mail"]');
    await page.press('m', { meta: true, shift: true });
    await page.waitFor(`document.querySelector('.shortcut-note')?.innerText.includes('⇧⌘M is used by “Run migrations” in shop')`, 'the action, by name');
    await page.click('[data-shortcut-replace]');
    await page.waitFor(`window.vixenFake.callsOf('save_project_settings').length === 1`, 'the action to give it up');
    expect((await page.calls('save_project_settings'))[0]).toMatchObject({ settings: { actions: [{ ...migrate, shortcut: '' }] } });
    expect((await page.calls('save_preferences')).at(-1)).toMatchObject({ preferences: { shortcuts: { mail: '⇧⌘M' } } });
});

test('clicking an open menu’s button closes it and it stays closed', async () => {
    const page = await open();
    const sleep200 = () => new Promise((done) => setTimeout(done, 200));
    await page.click('[data-action="composer-more"]');
    await page.waitFor(`document.querySelector('.context-menu')`, 'the + menu');
    await page.click('[data-action="composer-more"]');
    await sleep200();
    expect(await page.eval<boolean>(`!document.querySelector('.context-menu')`), 'the + menu stays closed').toBe(true);
    await page.click('[data-action="composer-more"]');
    await page.waitFor(`document.querySelector('.context-menu')`, 'and opens again on the next click');

    // Another button still does its own thing while a menu is open.
    await page.click('[data-toggle-group="settled"]');
    await page.waitFor(`document.querySelector('.task-group.open')`, 'the Settled group to open');
    expect(await page.eval<boolean>(`!document.querySelector('.context-menu')`), 'which closes the + menu').toBe(true);

    await page.click('[data-agent-project-menu]');
    await page.waitFor(`document.querySelector('.project-menu')`, 'the project menu');
    await page.click('[data-agent-project-menu]');
    await sleep200();
    expect(await page.visible('.project-menu'), 'the project menu stays closed').toBe(false);

    await page.click('[data-agent-model-menu]');
    await page.waitFor(`document.querySelector('.model-menu, .model-picker.open .dropdown-menu')`, 'the model menu');
    await page.click('.model-picker [data-agent-model-menu]');
    await sleep200();
    expect(await page.eval<boolean>(`!document.querySelector('.model-picker.open')`), 'the model menu stays closed').toBe(true);

    await page.press(',', { meta: true });
    await page.click('[data-section="agents"]');
    await page.click('[data-dropdown]');
    await page.waitFor(`document.querySelector('.dropdown.open')`, 'a Settings menu');
    await page.click('.dropdown.open [data-dropdown]');
    await sleep200();
    expect(await page.eval<boolean>(`!document.querySelector('.dropdown.open')`), 'the Settings menu stays closed').toBe(true);
});

test('the + menu turns on Lead and Start after as chips that turn them off again', async () => {
    const page = await open();
    await page.click('[data-action="composer-more"]');
    await page.clickText('.context-item', 'Lead a team');
    await page.waitFor(`document.querySelector('.composer-chip')?.innerText.includes('Lead')`, 'the Lead chip');
    expect(await page.visible('#lead-hint'), 'what Lead does stays hidden until the chip is hovered').toBe(false);
    await page.hover('.composer-chip[data-action="toggle-lead"]');
    await page.waitFor(`getComputedStyle(document.querySelector('#lead-hint')).opacity === '1'`, 'the explanation on hover');
    expect(await page.text('#lead-hint')).toContain('leads a team');
    expect(await page.clipped('#agent-main'), 'the explanation fits on the page').toEqual([]);
    await page.click('[data-action="composer-more"]');
    expect(
        await page.eval<string | null>(`[...document.querySelectorAll('.context-item')].find((item) => item.innerText.includes('Lead a team'))?.getAttribute('aria-checked')`),
    ).toBe('true');
    await page.press('Escape');
    await page.click('.composer-chip[data-action="toggle-lead"]');
    await page.waitFor(`!document.querySelector('.composer-chip')`, 'the chip to go');
    expect(await page.eval<boolean>(`!document.querySelector('#lead-hint')`), 'and its explanation with it').toBe(true);

    await page.click('[data-action="composer-more"]');
    await page.clickText('.context-item', 'Start after another task');
    await page.clickText('.context-item', 'Add a confirmation page after signing up');
    await page.waitFor(`document.querySelector('.composer-chip')?.innerText.includes('After Add a confirmation page')`, 'the Start after chip');
    expect(await page.clipped('#agent-main')).toEqual([]);
    await page.click('#new-agent-input');
    await page.type('Then add a receipt mail');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('create_agent').length === 1`, 'the agent to be queued');
    expect((await page.calls('create_agent'))[0]).toMatchObject({ lead: false, after: 'ready' });
});

test('an open agent’s bar holds only attaching files, the side question, the context, the model, the microphone and send until its mode is changed', async () => {
    const page = await open({}, { width: 1000, height: 700 });
    await openTask(page, 'ready');
    await page.waitFor(`document.querySelector('#agent-composer')`);
    const controls = await page.eval<number>(`document.querySelectorAll('#agent-composer .composer-bar :is(button, .dropdown)').length`);
    expect(controls, 'attaching files, the side question, the context meter, the model picker, the microphone and send').toBe(8);
    await page.click('#model-slot [data-agent-model-menu]');
    await page.click('[data-agent-permission="default"]');
    await page.waitFor(`document.querySelector('#agent-composer .mode-chip')?.innerText.includes('Ask first')`, 'the mode chip');
    expect((await page.calls('set_agent_permission_mode'))[0]).toMatchObject({ id: 'ready', permissionMode: 'default' });
    await page.click('#agent-composer .mode-chip');
    await page.waitFor(`document.querySelector('#permission-slot .access-menu [data-agent-permission="default"].selected')`, 'the chip to open its own menu on its mode');
    expect(await page.clipped('#agent-composer')).toEqual([]);
});

test('the context meter fills as the chat grows, keeps what is being typed, and empties once it is summarized', async () => {
    const chat = agent({ id: 'chat', project_id: 'shop', title: 'Long chat', base_commit: 'abc123' });
    const page = await open({ agents: [chat] }, { width: 1000, height: 700 });
    await openTask(page, 'chat');
    await page.waitFor(`document.querySelector('#agent-composer')`);
    expect(await page.eval<boolean>(`!!document.querySelector('.context-picker')`), 'nothing before the first reply').toBe(false);
    await page.eval(`document.querySelector('#agent-input').value = 'Half a thought'`);

    await page.emit('agent-changed', { ...chat, context: { used: 135_000, limit: 150_000 } });
    await page.waitFor(`document.querySelector('.context-picker.high')?.innerText.includes('90%')`, 'a nearly full meter');
    expect(await page.eval<string>(`document.querySelector('#agent-input').value`)).toBe('Half a thought');
    expect(await page.clipped('#agent-composer')).toEqual([]);

    await page.emit('agent-changed', { ...chat, context: { used: 6000, limit: 150_000 } });
    await page.waitFor(`document.querySelector('.context-picker:not(.high)')?.innerText.includes('4%')`, 'the emptied meter');
});

test('a chat being summarized says so in its status line, its card and its context meter', async () => {
    const chat = agent({ id: 'chat', project_id: 'shop', title: 'Long chat', status: 'working', running: true, base_commit: 'abc123', context: { used: 399_900, limit: 400_000 } });
    const page = await open({ agents: [chat] }, { width: 1000, height: 700 });
    await openTask(page, 'chat');
    await page.click('[data-context-menu]');
    expect(await page.text('.context-menu-panel')).toContain('399k of 400k tokens');
    await page.emit('agent-changed', { ...chat, summarizing: true });
    await page.waitFor(`document.querySelector('.status-activity')?.innerText === 'Summarizing the chat to make room…'`, 'the status line to say so');
    await page.waitFor(`document.querySelector('.task-card[data-agent="chat"] .task-activity')?.innerText === 'Summarizing the chat to make room…'`, 'its card to say so');
    expect(await page.text('.context-menu-panel')).toContain('Being summarized now');
    await page.emit('agent-changed', { ...chat, context: { used: 5000, limit: 400_000 } });
    await page.waitFor(`document.querySelector('.status-activity')?.innerText === 'Thinking…'`, 'the agent to go on');
    expect(await page.text('.context-menu-panel')).toContain('5k of 400k tokens');
});

test('clicking the context meter says what it is and summarizes the chat, keeping what is being typed', async () => {
    const chat = agent({ id: 'chat', project_id: 'shop', title: 'Long chat', status: 'idle', base_commit: 'abc123', context: { used: 272_000, limit: 400_000 } });
    const page = await open({ agents: [chat] }, { width: 1000, height: 700 });
    await openTask(page, 'chat');
    await page.click('[data-context-menu]');
    expect(await page.text('.context-menu-panel')).toContain('272k of 400k tokens');
    expect(await page.visible('.context-menu-panel p'), 'only the numbers and what can be done').toBe(false);
    expect(await page.onTop('[data-summarize]'), 'the panel isn’t cut off').toBe(true);
    const inside = `(() => { const panel = document.querySelector('.context-menu-panel').getBoundingClientRect(); return panel.left >= document.querySelector('#task-pane').getBoundingClientRect().right && panel.right <= innerWidth; })()`;
    expect(await page.eval<boolean>(inside), 'nor over the task list').toBe(true);
    await page.click('.crumb-title');
    await page.waitFor(`!document.querySelector('.context-menu-panel')`, 'a click elsewhere to close it');
    expect(await page.calls('send_to_agent'), 'looking sends nothing').toEqual([]);

    await page.click('[data-context-menu]');
    await page.emit('agent-changed', { ...chat, status: 'working', running: true });
    await page.waitFor(`document.querySelector('[data-summarize]')?.disabled`, 'no summarizing during a turn');
    expect(await page.text('[data-summarize]'), 'it says what it waits for').toContain('Possible once the agent’s turn ends.');
    await page.emit('agent-changed', chat);
    await page.waitFor(`document.querySelector('[data-summarize]')?.disabled === false`, 'the turn to end');
    await page.eval(`document.querySelector('#agent-input').value = 'Half a thought'`);
    await page.click('[data-summarize]');
    await page.waitFor(`window.vixenFake.callsOf('send_to_agent').length === 1`, 'the chat to be summarized');
    expect((await page.calls('send_to_agent'))[0]).toEqual({ id: 'chat', text: '/compact', images: [] });
    expect(await page.eval<string>(`document.querySelector('#agent-input').value`)).toBe('Half a thought');
    expect(await page.eval<boolean>(`!!document.querySelector('.context-menu-panel')`)).toBe(false);
    await page.click('[data-context-menu]');
    await page.waitFor(`document.getAnimations().every((animation) => !animation.effect?.target?.matches?.('.context-menu-panel'))`, 'the panel to have faded in');
});

test('the model button shows the provider’s mark and the version an alias last ran on', async () => {
    const opus = { provider: 'claude_code', model: 'opus' };
    const page = await open({
        kinds: [
            kind({ id: 'claude_code', name: 'Claude Code', auth: 'none', api: 'claude_code', builtin: true }),
            kind({ id: 'google', name: 'Google', auth: 'bearer', api: 'google' }),
        ],
        providers: [
            provider({
                id: 'claude_code',
                kind: 'claude_code',
                name: 'Claude Code',
                key_hint: '',
                models: ['opus', 'sonnet'],
                available: [model('opus', 'Opus'), model('sonnet', 'Sonnet')],
            }),
            provider({ id: 'g', kind: 'google', name: 'Google', models: ['gemini-flash-latest'], available: [model('gemini-flash-latest', 'Gemini Flash Latest')] }),
        ],
        preferences: { provider: 'claude_code', model: 'opus', effort: 'high' },
        agents: [agent({ id: 'done', project_id: 'shop', title: 'Earlier work', choice: opus, model: 'claude-opus-5-5', base_commit: 'abc' })],
    });
    await page.waitFor(`document.querySelector('#model-slot .dropdown-button-label')?.innerText === 'Opus 5.5'`, 'the alias named by its version');
    expect(await page.text('#model-slot .dropdown-button-detail')).toBe('High');
    expect(await page.visible('#model-slot .dropdown-button svg.provider-icon')).toBe(true);

    await page.click('#model-slot [data-agent-model-menu]');
    expect(await page.text('[data-agent-model="claude_code|opus"] .dropdown-option-label'), 'in the menu the alias keeps its own name').toBe('Opus');
    expect(await page.text('[data-agent-model="claude_code|opus"] .model-latest')).toBe('Latest');
    expect(await page.eval<number>(`document.querySelectorAll('#model-slot .model-rail-item svg.provider-icon').length`), 'each provider has its mark down the side').toBe(2);
    await page.waitFor(
        `!document.getAnimations().some((animation) => animation.playState === 'running' && animation.effect?.getTiming().iterations !== Infinity)`,
        'the menu to finish opening',
    );
    const menu = await page.box('#model-slot .model-menu');
    await page.eval(`document.querySelector('#model-slot .model-menu').dataset.first = 'yes'`);
    await page.click('[data-model-rail="g"]');
    expect(await page.eval<string>(`document.querySelector('#model-slot .model-menu')?.dataset.first`), 'the menu stays, so it doesn’t flash').toBe('yes');
    expect(await page.box('#model-slot .model-menu'), 'nor move or change size').toEqual(menu);
    await page.click('[data-agent-model="g|gemini-flash-latest"]');
    await page.waitFor(`document.querySelector('#model-slot .dropdown-button-label')?.innerText === 'Gemini Flash Latest'`, 'the other provider');
    expect(await page.clipped('#new-agent-composer')).toEqual([]);
});

test('a specific Claude version can be picked, and the menu opens again with it in view', async () => {
    const versions = ['5-6', '5-5', '5', '4-8', '4-7', '4-6'].flatMap((version) => [`claude-opus-${version}`, `claude-sonnet-${version}`]);
    const page = await open({
        kinds: [kind({ id: 'claude_code', name: 'Claude Code', auth: 'none', api: 'claude_code', builtin: true })],
        providers: [
            provider({
                id: 'claude_code',
                kind: 'claude_code',
                name: 'Claude Code',
                key_hint: '',
                models: ['opus', ...versions],
                available: [model('opus', 'Opus'), ...versions.map((id) => model(id))],
            }),
        ],
        preferences: { provider: 'claude_code', model: 'opus' },
    });
    await page.click('#model-slot [data-agent-model-menu]');
    await page.waitFor(`document.activeElement?.id === 'model-search'`, 'the search to take the keyboard');
    await page.type('opus 4-6');
    await page.waitFor(`document.querySelectorAll('.model-menu-list [data-agent-model]').length === 1`, 'the one match');
    expect(await page.text('.model-menu-list .dropdown-option-label')).toBe('Opus 4.6');
    expect(await page.eval<number>(`document.querySelectorAll('.model-menu-list .model-latest').length`), 'a version isn’t marked Latest').toBe(0);
    await page.press('1', { meta: true });
    await page.waitFor(`document.querySelector('#model-slot .dropdown-button-label')?.innerText === 'Opus 4.6'`, 'the version on the button');

    await page.click('#model-slot [data-agent-model-menu]');
    await page.waitFor(
        `(() => {
            const row = document.querySelector('[data-agent-model="claude_code|claude-opus-4-6"].selected')?.getBoundingClientRect();
            const list = document.querySelector('.model-menu-list')?.getBoundingClientRect();
            return row && list && row.top >= list.top - 1 && row.bottom <= list.bottom + 1;
        })()`,
        'the picked version to be in view',
    );
    const lefts = await page.eval<number[]>(
        `[...document.querySelectorAll('.model-menu-list .dropdown-option-label')].map((label) => Math.round(label.getBoundingClientRect().left))`,
    );
    expect(new Set(lefts).size, 'names line up, also past the nine with a shortcut').toBe(1);
    await page.press('Escape');
    await page.click('#new-agent-input');
    await page.type('Speed up search');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('create_agent').length === 1`, 'the agent to start');
    expect((await page.calls('create_agent'))[0]).toMatchObject({ choice: { provider: 'claude_code', model: 'claude-opus-4-6' } });
});

test('the model menu offers Codex and Gemini once the login shell finds them, and Settings says where they are', async () => {
    const page = await open({
        kinds: [
            kind({ id: 'claude_code', name: 'Claude Code', auth: 'none', api: 'claude_code', builtin: true }),
            kind({ id: 'codex', name: 'Codex', auth: 'none', api: 'codex', builtin: true }),
            kind({ id: 'gemini_cli', name: 'Gemini', auth: 'none', api: 'gemini_cli', builtin: true }),
        ],
        providers: [
            provider({ id: 'claude_code', kind: 'claude_code', name: 'Claude Code', key_hint: '', models: ['opus'], available: [model('opus', 'Opus')] }),
            provider({ id: 'codex', kind: 'codex', name: 'Codex', key_hint: '', models: ['gpt-6.3-astra'], available: [model('gpt-6.3-astra', 'GPT-6.3-Astra')] }),
            provider({ id: 'gemini_cli', kind: 'gemini_cli', name: 'Gemini', key_hint: '', models: ['gemini-2.5-pro'], available: [model('gemini-2.5-pro', 'Gemini 2.5 Pro')] }),
        ],
        clis: [
            { provider: 'codex', name: 'Codex', path: '/opt/homebrew/bin/codex', help: 'Found through your login shell. Run `codex` once in a terminal to sign in.' },
            { provider: 'gemini_cli', name: 'Gemini', path: '/opt/homebrew/bin/gemini', help: 'Found through your login shell. Run `gemini` once in a terminal to sign in.' },
        ],
    });
    await page.click('#model-slot [data-agent-model-menu]');
    await page.click('[data-model-rail="gemini_cli"]');
    await page.waitFor(`document.querySelector('[data-agent-model="gemini_cli|gemini-2.5-pro"]')`, 'Gemini’s models');
    expect(await page.text('[data-agent-model="gemini_cli|"]'), 'Gemini’s own default').toContain('Default');
    await page.click('[data-model-rail="codex"]');
    await page.waitFor(`document.querySelector('[data-agent-model="codex|gpt-6.3-astra"]')`, 'Codex’s models');
    expect(await page.text('[data-agent-model="codex|"]'), 'Codex’s own default').toContain('Default');
    await page.click('[data-agent-model="codex|gpt-6.3-astra"]');
    await page.waitFor(`document.querySelector('#model-slot .dropdown-button-label')?.innerText === 'GPT-6.3-Astra'`, 'the pick on the button');

    // The coding CLIs are listed in Settings' Tools section.
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="tools"]');
    await page.waitFor(`document.querySelector('[data-cli-path="codex"]')`, 'the Codex row');
    expect(await page.text('[data-cli-path="codex"]')).toBe('/opt/homebrew/bin/codex');
    expect(await page.text('[data-cli-path="gemini_cli"]')).toBe('/opt/homebrew/bin/gemini');
});

test('Codex isn’t offered when it isn’t installed, and Settings says how to install it', async () => {
    const install = 'Codex isn’t installed. Install it with `npm install -g @openai/codex`, then run `codex` once in a terminal to sign in.';
    const page = await open({
        kinds: [
            kind({ id: 'claude_code', name: 'Claude Code', auth: 'none', api: 'claude_code', builtin: true }),
            kind({ id: 'codex', name: 'Codex', auth: 'none', api: 'codex', builtin: true }),
        ],
        providers: [
            provider({ id: 'claude_code', kind: 'claude_code', name: 'Claude Code', key_hint: '', models: ['opus'], available: [model('opus', 'Opus')] }),
            provider({ id: 'codex', kind: 'codex', name: 'Codex', key_hint: '', models: ['gpt-6.3-astra'], available: [model('gpt-6.3-astra', 'GPT-6.3-Astra')] }),
        ],
        clis: [{ provider: 'codex', name: 'Codex', path: null, help: install }],
    });
    // With Claude Code the only provider left, the menu has no providers down the side at all.
    await page.click('#model-slot [data-agent-model-menu]');
    await page.waitFor(`document.querySelector('#model-slot .model-menu [data-agent-model="claude_code|opus"]')`, 'the model menu');
    expect(await page.eval<number>(`document.querySelectorAll('[data-model-rail], [data-agent-model^="codex|"]').length`), 'nothing of Codex').toBe(0);
    await page.press('Escape');

    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="tools"]');
    await page.waitFor(`document.querySelector('[data-cli-path="codex"]')`, 'the Codex row');
    expect(await page.text('[data-cli-path="codex"]')).toBe('Not installed');
    expect(await page.eval<string>(`document.querySelector('[data-cli-path="codex"]').closest('.settings-row').innerText`)).toContain(install);
});

test('Codex can be removed in Settings and added back in its place, Claude Code can’t', async () => {
    const page = await open({
        kinds: [
            kind({ id: 'claude_code', name: 'Claude Code', auth: 'none', api: 'claude_code', builtin: true }),
            kind({ id: 'codex', name: 'Codex', auth: 'none', api: 'codex', builtin: true }),
            kind({ id: 'openrouter', name: 'OpenRouter', auth: 'bearer', api: 'open_ai' }),
        ],
        providers: [
            provider({ id: 'claude_code', kind: 'claude_code', name: 'Claude Code', key_hint: '', models: ['opus'], available: [model('opus', 'Opus')] }),
            provider({ id: 'codex', kind: 'codex', name: 'Codex', key_hint: '', models: ['gpt-6.3-astra'], available: [model('gpt-6.3-astra', 'GPT-6.3-Astra')] }),
            provider({ id: 'or', kind: 'openrouter', name: 'OpenRouter' }),
        ],
    });
    const cards = () => page.eval<string[]>(`[...document.querySelectorAll('.provider-card')].map((card) => card.dataset.provider)`);
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="providers"]');
    await page.click('[data-provider-open="claude_code"]');
    await page.waitFor(`document.querySelector('[data-provider="claude_code"] .provider-body')`, 'Claude Code’s card open');
    expect(await page.eval<boolean>(`Boolean(document.querySelector('[data-remove-provider="claude_code"]'))`)).toBe(false);

    await page.click('[data-dropdown-add-provider]');
    expect(await page.eval<boolean>(`Boolean(document.querySelector('[data-add-provider="codex"]'))`), 'Codex is there already').toBe(false);
    await page.click('[data-dropdown-add-provider]');

    await page.click('[data-provider-open="codex"]');
    await page.click('[data-remove-provider="codex"]');
    await page.click('.button-danger');
    await page.waitFor(`!document.querySelector('.provider-card[data-provider="codex"]')`, 'Codex gone');
    expect(await page.calls('remove_provider')).toEqual([{ id: 'codex' }]);

    await page.click('[data-dropdown-add-provider]');
    await page.click('[data-add-provider="codex"]');
    await page.waitFor(`document.querySelector('.provider-card.open[data-provider="codex"]')`, 'Codex back, opened');
    expect(await cards()).toEqual(['claude_code', 'codex', 'or']);
    expect(await page.calls('refresh_provider_models'), 'a CLI’s models aren’t fetched').toEqual([]);
});

test('the model and project menus stay inside a short window', async () => {
    const claude = provider({
        id: 'claude_code',
        kind: 'claude_code',
        name: 'Claude Code',
        key_hint: '',
        models: ['fable', 'opus', 'sonnet', 'haiku'],
        available: [model('fable', 'Fable'), model('opus', 'Opus'), model('sonnet', 'Sonnet'), model('haiku', 'Haiku')],
    });
    const page = await open(
        {
            kinds: [
                kind({ id: 'claude_code', name: 'Claude Code', auth: 'none', api: 'claude_code', builtin: true }),
                kind({ id: 'openrouter', name: 'OpenRouter', auth: 'bearer', api: 'open_ai' }),
            ],
            providers: [claude, provider({ id: 'or', models: ['a', 'b', 'c', 'd'], available: [model('a'), model('b'), model('c'), model('d')] })],
            projects: fiftyProjects,
        },
        { width: 1100, height: 560 },
    );
    const inWindow = (selector: string) =>
        page.eval<boolean>(
            `(() => { const box = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect(); return box.top >= 0 && box.bottom <= innerHeight; })()`,
        );
    await page.click('#model-slot [data-agent-model-menu]');
    expect(await inWindow('#model-slot .dropdown-menu'), 'the whole model menu shows').toBe(true);
    expect(await inWindow('.model-menu [data-agent-permission="auto"]'), 'its permissions stay in view').toBe(true);
    expect(await inWindow('#model-search'), 'its search stays in view').toBe(true);
    expect(await page.clipped('#model-slot .dropdown-menu')).toEqual([]);
    await page.press('Escape');

    await page.click('.access-button');
    expect(await inWindow('.access-menu'), 'the whole permission menu shows').toBe(true);
    await page.press('Escape');

    await page.click('[data-agent-project-menu]');
    expect(await inWindow('.project-menu'), 'the whole project menu shows').toBe(true);
    expect(await inWindow('#project-search')).toBe(true);
});

test('the menus of the message box open at their own button, say what each choice does, and leave the box in view', async () => {
    const page = await open({}, { width: 1000, height: 700 });
    await page.click('[data-action="composer-more"]');
    const [plus, more] = await Promise.all([page.box('[data-action="composer-more"]'), page.box('.context-menu')]);
    expect(more.y + more.height, 'over its button').toBeLessThanOrEqual(plus.y);
    expect(await page.eval<number>(`document.querySelectorAll('.context-menu .context-item:not(:has(small)), .context-menu .context-item:not(:has(svg))').length`)).toBe(0);
    await page.press('Escape');

    await page.click('.access-button');
    const [access, modes] = await Promise.all([page.box('.access-button'), page.box('.access-menu')]);
    expect(Math.abs(modes.x + modes.width - (access.x + access.width)), 'in line with its button').toBeLessThan(2);
    expect(await page.text('.access-menu')).toContain('Nothing changes until you approve a plan.');
    expect(await page.eval<string>(`document.querySelector('.access-menu [aria-checked="true"]').dataset.agentPermission`)).toBe('auto');
    expect(await page.clipped('.access-menu')).toEqual([]);
    await page.click('.access-button');
    expect(await page.visible('.access-menu'), 'its button closes it').toBe(false);

    await page.click('[data-agent-project-menu]');
    for (const action of ['add-project', 'new-project']) expect(await page.onTop(`.project-menu [data-action="${action}"]`), action).toBe(true);
    expect(await page.clipped('.project-menu')).toEqual([]);
    await page.press('Escape');

    await page.click('#model-slot [data-agent-model-menu]');
    for (const part of ['#model-search', '[data-agent-effort="high"]', '.model-menu [data-agent-permission="allowAll"]']) expect(await page.onTop(part), part).toBe(true);
    expect(await page.clipped('.model-menu'), 'even the model’s name beside Effort is whole').toEqual([]);
    expect(await page.eval<boolean>(`(() => { const name = document.querySelector('.model-col-model'); return name.scrollWidth <= name.clientWidth; })()`)).toBe(true);
    await page.press('Escape');

    await openTask(page, 'ready');
    const tops = await page.eval<number[]>(
        `[...document.querySelectorAll('#agent-composer .composer-bar button')].map((button) => button.getBoundingClientRect()).map((box) => Math.round(box.top + box.height / 2))`,
    );
    expect(Math.max(...tops) - Math.min(...tops), 'an open task’s buttons are on one row').toBeLessThan(4);
});

test('effort is picked in the model menu and named next to the model', async () => {
    const page = await open();
    await page.click('#model-slot [data-agent-model-menu]');
    expect(await page.text('.model-none'), 'with no provider set up, where to add one').toBe('Add a provider in Settings for more models.');
    await page.press('Escape');
    expect(await page.eval<number>(`document.querySelectorAll('.effort-picker').length`), 'no separate effort picker').toBe(0);
    await page.click('#model-slot [data-agent-model-menu]');
    await page.click('[data-agent-effort="high"]');
    await page.waitFor(`document.querySelector('#model-slot .dropdown-button-detail')?.innerText === 'High'`, 'the label to name the effort');
    await page.press('Escape');
    await page.click('#new-agent-input');
    await page.type('Refactor checkout');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('create_agent').length === 1`, 'the agent to start');
    expect((await page.calls('create_agent'))[0]).toMatchObject({ effort: 'high' });
});

test('the usage card adds up the week’s spending by its costliest projects, even without a Claude plan', async () => {
    const spending = {
        since: '2026-12-12',
        total_usd: 12.5,
        projects: [
            { id: 'shop', cost_usd: 10 },
            { id: 'blog', cost_usd: 2.5 },
        ],
        providers: [
            { id: 'claude_code', cost_usd: 8 },
            { id: 'openrouter', cost_usd: 4.5 },
        ],
        code_map: { tokens: 1_234_000, cost_usd: 3.4 },
    };
    const page = await open({ usage: null, spending, projects: [project({ id: 'blog', name: 'blog', path: '/Users/me/code/blog' })] });
    await page.waitFor(`!document.querySelector('#usage').hidden`, 'the card’s button, with spending alone');
    expect(await page.eval<boolean>(`!!document.querySelector('#usage-ring .usage-coin')`), 'a coin, as there is no plan to show').toBe(true);
    await page.click('#usage-ring');
    const rows = await page.eval<string[]>(`[...document.querySelectorAll('#usage-spending .spending-row')].map((row) => row.innerText.replace(/\\s+/g, ' ').trim())`);
    expect(rows, 'projects only: providers are in the usage history').toEqual(['Shop $10.00', 'Blog $2.50']);
    expect(await page.eval<number>(`document.querySelectorAll('#usage-spending .usage-bar').length`), 'no bars for spending').toBe(0);
    expect(await page.text('#usage-spending')).toContain('Spent in the last 7 days');
    expect(await page.text('#usage-spending')).toContain('$12.50');
    expect(await page.text('#usage-card'), 'the code map’s savings are in the usage history').not.toContain('code map');
    expect(await page.eval<boolean>(`!document.querySelector('#usage-spending .usage-more')`), 'every project shows').toBe(true);
    expect(await page.text('#usage-card'), 'no plan to show').not.toContain('This session');
    expect(await page.clipped('#usage-card')).toEqual([]);

    await page.emit('spending-changed', { ...spending, total_usd: 13, projects: [{ id: 'shop', cost_usd: 13 }], providers: [{ id: 'claude_code', cost_usd: 13 }] });
    await page.waitFor(`document.querySelector('#usage-spending')?.innerText.includes('$13.00')`, 'a new turn’s cost to add up');

    const many = ['a', 'b', 'c', 'd', 'e'].map((id, index) => ({ id, cost_usd: 5 - index }));
    await page.emit('spending-changed', { ...spending, total_usd: 15, projects: many });
    await page.waitFor(`document.querySelectorAll('#usage-spending .spending-row').length === 3`, 'only the costliest three projects');
    expect(await page.text('#usage-spending .usage-more'), 'the rest are in the history').toBe('2 more projects in the usage history');
});

test('the usage history charts each day, lists the costliest tasks and models, says how often tasks were merged, and changes its range', async () => {
    const page = await open();
    await page.click('#usage-ring');
    await page.click('[data-usage-history]');
    await page.waitFor(`document.querySelectorAll('#usage-chart .usage-chart-bar').length === 30`, 'a bar for each of the last 30 days');
    expect(await page.visible('#usage-card'), 'the card makes way').toBe(false);
    expect(await page.text('#dialog-title')).toBe('Usage history');
    expect(await page.text('#usage-history-total')).toBe('$465.00');
    expect(await page.text('#usage-history')).toContain('Merged 3 of 4 finished tasks (75%)');
    expect(await page.text('#usage-history-saved')).toBe('The code map saved about 2.5M tokens, about $6.25.');
    const rows = await page.eval<string[]>(`[...document.querySelectorAll('#usage-history .spending-row')].map((row) => row.innerText.replace(/\\s+/g, ' ').trim())`);
    expect(rows).toEqual([
        'Add a confirmation page Shop · Merged $3.00',
        'Try a new font Shop · Discarded $1.00',
        'Shop $465.00',
        'Claude Code $465.00',
        'claude-opus-5-5 $464.00',
        'Claude Code default $1.00',
        'claude-opus-5-5 3 good · 1 bad',
    ]);
    expect(await page.eval<string>(`document.querySelector('#usage-chart .usage-chart-bar:last-child span').style.height`), 'the costliest day is the tallest').toBe('100%');
    expect(await page.clipped('.dialog')).toEqual([]);
    expect(
        await page.eval<number>(
            `[...document.querySelectorAll('#usage-history .spending-group')].filter((group) => group.querySelectorAll('.spending-row').length === 1 && group.querySelector('.usage-bar')).length`,
        ),
        'no full bar beside a single row',
    ).toBe(0);
    expect(
        await page.eval<boolean>(`document.querySelector('#usage-history').scrollHeight > document.querySelector('#usage-history').clientHeight`),
        'all of it shows at once',
    ).toBe(false);
    await page.resize(1000, 480);
    const dialog = await page.box('.dialog');
    expect(dialog.y, 'a short window scrolls the history, not the dialog').toBeGreaterThanOrEqual(0);
    expect(dialog.y + dialog.height).toBeLessThanOrEqual(480);
    await page.resize(1240, 800);

    expect(await page.text('#usage-range-label'), 'the range opens on the month').toBe('Last 30 days');
    await page.pick('usage-range', '365');
    expect(await page.text('#usage-range-label')).toBe('Last year');
    await page.waitFor(`document.querySelectorAll('#usage-chart .usage-chart-bar').length === 53`, 'a bar a week for a year');
    expect((await page.calls('usage_history')).map((call) => call.days)).toEqual([30, 365]);

    // A slow year answers after the week picked next: the week stays.
    await page.eval(`window.vixenFake.hold('usage_history')`);
    await page.pick('usage-range', '30');
    await page.pick('usage-range', '7');
    await page.waitFor(`window.vixenFake.callsOf('usage_history').length === 4`, 'both ranges to be asked for');
    await page.eval(`window.vixenFake.release('usage_history', true)`);
    await page.waitFor(`document.querySelectorAll('#usage-chart .usage-chart-bar').length === 7`, 'the week, not the month that answered after it');

    // The month, a quarter, the month again: the first month's answer, come last, is old.
    await page.eval(`window.vixenFake.hold('usage_history')`);
    for (const days of ['30', '90', '30']) {
        await page.pick('usage-range', days);
    }
    await page.waitFor(`window.vixenFake.callsOf('usage_history').length === 7`, 'the three ranges to be asked for');
    await page.eval(
        `window.usageShown = 0; new MutationObserver((changes) => { window.usageShown += changes.length; }).observe(document.querySelector('#usage-history'), { childList: true })`,
    );
    await page.eval(`window.vixenFake.release('usage_history', true)`);
    await page.waitFor(`document.querySelectorAll('#usage-chart .usage-chart-bar').length === 30`, 'the month');
    expect(await page.eval<number>(`window.usageShown`), 'only the newest answer shows').toBe(1);
    await page.press('Escape');
    await page.waitFor(`document.querySelector('#dialog').hidden`, 'the dialog to close');
});

test('a busy usage history stays short in a tall window, with the rest of the tasks behind a button', async () => {
    const page = await open({ busyHistory: true }, { height: 1200 });
    await page.click('#usage-ring');
    await page.click('[data-usage-history]');
    await page.waitFor(`document.querySelector('.usage-show-rest')`, 'the history');
    const tasks = `[...document.querySelectorAll('#usage-history .spending-row')].filter((row) => row.innerText.startsWith('Task ') && row.checkVisibility()).length`;
    const scrolls = `document.querySelector('#usage-history').scrollHeight > document.querySelector('#usage-history').clientHeight`;
    expect(await page.eval<number>(tasks)).toBe(5);
    expect(await page.text('.usage-show-rest')).toBe('Show 5 more');
    expect((await page.box('.dialog')).height).toBeLessThanOrEqual(700);

    await page.click('.usage-show-rest');
    expect(await page.eval<number>(tasks)).toBe(10);
    expect(await page.text('.usage-show-rest')).toBe('Show fewer');
    expect(await page.eval<boolean>(scrolls), 'the history scrolls instead of growing').toBe(true);
    expect((await page.box('.dialog')).height).toBeLessThanOrEqual(700);

    await page.click('.usage-show-rest');
    expect(await page.eval<number>(tasks)).toBe(5);
});

test('a usage history recorded for only a few days charts those days, and says what was spent before tasks were counted', async () => {
    const page = await open({ recordedDays: 3 });
    await page.click('#usage-ring');
    await page.click('[data-usage-history]');
    await page.waitFor(`document.querySelectorAll('#usage-chart .usage-chart-bar').length === 3`, 'a bar for each day recorded');
    expect(await page.text('#usage-history-since')).toBe('Counted since 28 Jan');
    expect(await page.text('.usage-chart-axis')).toMatch(/28 Jan\s+2 Feb/);
    expect(await page.text('#usage-history')).toContain('Costliest tasks');
    expect(await page.text('.usage-before-tasks')).toBe('$87.00 more from before tasks were counted');
    expect(await page.clipped('.dialog')).toEqual([]);
});

test('a setting that is on or off is a switch that slides, by its label or the keyboard', async () => {
    const page = await open();
    await page.click('[data-project-settings="shop"]');
    await page.click('[data-ps-section="app"]');
    const slid = `document.querySelector('#ps-db').checked && new DOMMatrix(getComputedStyle(document.querySelector('#ps-db'), '::before').transform).m41 === 14`;
    expect(await page.eval<boolean>(slid)).toBe(false);
    await page.clickText('.field-label', 'Own database for each agent');
    await page.waitFor(slid, 'the knob to slide over');
    await page.eval(`document.querySelector('#ps-db').focus()`);
    await page.press(' ');
    expect(await page.eval<boolean>(`document.querySelector('#ps-db').checked`)).toBe(false);
});

test('scrollbars are thin and in the app’s colour, with nothing behind them', async () => {
    const page = await open();
    const [width, thumb, track, corner] = await page.eval<string[]>(`(() => {
        const part = (name) => getComputedStyle(document.querySelector('#task-list'), '::-webkit-scrollbar' + name);
        return [part('').width, part('-thumb').backgroundColor, part('-track').backgroundColor, part('-corner').backgroundColor];
    })()`);
    expect(width).toBe('10px');
    const [red = 0, green = 0, blue = 0] = (thumb?.match(/[\d.]+/g) ?? []).map(Number);
    expect(blue, `purple, not ${thumb}`).toBeGreaterThan(Math.max(red, green));
    expect([track, corner]).toEqual(['rgba(0, 0, 0, 0)', 'rgba(0, 0, 0, 0)']);
});

test('opening the usage card keeps the window’s content', async () => {
    const page = await open();
    const before = await page.text('#agent-main');
    await page.click('#usage-ring');
    expect(await page.visible('#usage-card')).toBe(true);
    expect(await page.text('#usage-card')).toContain('This session');
    expect(await page.text('#usage-card .usage-row .usage-text'), 'the reset time on the meter’s own line').toMatch(/This session\s+(resets in .+|just reset)\s+\d+%/);
    expect(await page.clipped('#usage-card')).toEqual([]);
    expect(await page.text('#usage-card'), 'no footnotes').not.toContain('Updated whenever');
    expect(await page.text('#usage-card')).not.toContain('API prices');
    expect(await page.visible('#view-agents')).toBe(true);
    expect(await page.text('#agent-main')).toBe(before);
    await page.press('Escape');
    expect(await page.visible('#usage-card')).toBe(false);
});

test('a limit clicked in the menu bar opens the usage card, or the history without one', async () => {
    const page = await open();
    await page.emit('navigate', 'usage');
    await page.waitFor(`!document.querySelector('#usage-card').hidden`, 'the usage card');
    await page.emit('navigate', 'usage');
    expect(await page.visible('#usage-card'), 'a second click leaves it open').toBe(true);

    // Signed out, there's no plan left to show, and nothing was spent.
    const bare = await open({ usage: null, spending: { since: '2026-12-12', total_usd: 0, projects: [], providers: [], code_map: { tokens: 0, cost_usd: 0 } } });
    await bare.emit('navigate', 'usage');
    await bare.waitFor(`document.querySelector('#usage-history')`, 'the usage history');
});

test('the plan limits in the menu bar are found in Settings and switch off', async () => {
    const page = await open();
    await searchSettings(page, 'menu bar usage');
    expect(await settingsFound(page)).toEqual(['Plan limits in the menu bar']);
    await page.click('.settings-result');
    await page.waitFor(`${litRow} === 'Plan limits in the menu bar'`, 'the row to light up');
    expect(await page.eval(`document.querySelector('[data-toggle-pref="usage_in_menu_bar"]').getAttribute('aria-checked')`)).toBe('true');
    await page.click('[data-toggle-pref="usage_in_menu_bar"]');
    await page.waitFor(`document.querySelector('[data-toggle-pref="usage_in_menu_bar"]').getAttribute('aria-checked') === 'false'`, 'it to be off');
    const saved = (await page.calls('save_preferences')).at(-1) as { preferences: { usage_in_menu_bar: boolean } };
    expect(saved.preferences.usage_in_menu_bar).toBe(false);
});

test('a setting that couldn’t be saved goes back without undoing one changed meanwhile', async () => {
    const page = await open();
    await searchSettings(page, 'menu bar usage');
    await page.click('.settings-result');
    await page.waitFor(`${litRow} === 'Plan limits in the menu bar'`, 'the row to light up');
    const others = `[...document.querySelectorAll('[data-toggle-pref]')].map((toggle) => toggle.dataset.togglePref).filter((key) => !['usage_in_menu_bar', 'open_at_login', 'coding_agents_mcp'].includes(key))`;
    const [other] = await page.eval<string[]>(others);
    const isOn = (key: string) => page.eval<string>(`document.querySelector('[data-toggle-pref="${key}"]').getAttribute('aria-checked')`);
    const [first, second] = [await isOn('usage_in_menu_bar'), await isOn(other)];
    await page.eval(`window.vixenFake.refuse('save_preferences', 'The disk is full.', 1); window.vixenFake.hold('save_preferences')`);
    await page.click('[data-toggle-pref="usage_in_menu_bar"]');
    await page.click(`[data-toggle-pref="${other}"]`);
    await page.eval(`window.vixenFake.release('save_preferences')`);
    await page.waitFor(`document.querySelector('.toast.error')`, 'why it failed');
    await page.waitFor(`document.querySelector('[data-toggle-pref="usage_in_menu_bar"]').getAttribute('aria-checked') === '${first}'`, 'it to go back');
    expect(await isOn(other), 'the other setting stays changed').not.toBe(second);
    await page.eval(`document.querySelector('.toast.error').remove()`);
});

test('a limit for all agents is found in Settings, takes an amount of your own, and refuses what isn’t one', async () => {
    const page = await open();
    await searchSettings(page, 'daily spending');
    expect(await settingsFound(page)).toContain('Daily limit');
    await page.eval(`document.querySelector('#settings-search').value = ''`);
    await searchSettings(page, 'weekly budget');
    expect(await settingsFound(page)).toEqual(['Weekly limit']);
    await page.eval(`document.querySelector('#settings-search').value = ''`);
    await searchSettings(page, 'daily limit');
    await page.click('.settings-result');
    await page.click('[data-dropdown="daily_limit"]');
    await page.click('[data-pref="daily_limit"][data-value="custom"]');
    await page.waitFor(`document.activeElement?.id === 'custom-limit-daily_limit'`, 'the field to type in');
    await page.type('0');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('.toast.error')?.innerText.includes('Use an amount')`, 'what to type instead');
    await page.eval(`document.querySelector('.toast.error').remove()`);
    expect(await page.calls('save_preferences'), 'not an amount').toEqual([]);
    await page.eval(`document.querySelector('#custom-limit-daily_limit').select()`);
    await page.type('$7,5');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('[data-dropdown="daily_limit"]')?.innerText.trim() === '$7.50'`, 'the amount to show');
    const saved = (await page.calls('save_preferences')).at(-1) as { preferences: { daily_limit: string; weekly_limit: string } };
    expect(saved.preferences).toMatchObject({ daily_limit: '7.50', weekly_limit: '' });
    expect(await page.clipped('#view-settings')).toEqual([]);
});

test('tasks held by the limit for all agents say why, with a way to go on or change it', async () => {
    const spending = { since: '2026-12-12', total_usd: 20, projects: [], providers: [], code_map: { tokens: 0, cost_usd: 0 }, reached: { period: 'day' as const, limit_usd: 20 } };
    const stopped = agent({ id: 'stopped', project_id: 'shop', title: 'Work all night', limit_wait: { until: 0, whole_plan: false, spending: true } });
    const next = agent({ id: 'next', project_id: 'shop', title: 'Next task', status: 'queued' });
    const page = await open({ agents: [stopped, next], transcripts: { stopped: [], next: [] }, spending }, { width: 1000, height: 700 });
    for (const id of ['stopped', 'next']) {
        await page.click(`.task-card[data-agent="${id}"]`);
        await page.waitFor(`document.querySelector('.status-line')?.innerText.includes('The daily limit of $20 is reached.')`, `why ${id} waits`);
        expect(await page.clipped('#agent-main')).toEqual([]);
    }
    await page.click('[data-action="go-on-over-limit"]');
    expect(await page.calls('go_on_over_limit')).toHaveLength(1);
    await page.emit('spending-changed', { ...spending, reached: undefined });
    await page.waitFor(`document.querySelector('.status-line')?.innerText.includes('Starts when another agent finishes')`, 'the limit to be out of the way');
    await page.emit('spending-changed', spending);
    await page.click('[data-action="change-limit"]');
    await page.waitFor(`document.querySelector('#view-settings.active [data-dropdown="daily_limit"]')`, 'the setting');
});

/** Open the Services view and wait for its languages. */
async function openLanguages(page: Page): Promise<void> {
    await openServices(page, 'languages');
}

test('each language is a card with its versions, with other tools’ folded away and never to remove', async () => {
    const page = await open();
    await openLanguages(page);
    expect(await page.text('[data-language="php"].language-card')).toContain('2 versions · 1 to update');
    expect(await page.text('[data-language="php"].language-card')).toContain('Used by your login shell and shop');
    expect(await page.text('[data-language="node"].language-card')).toContain('No longer in Homebrew');
    expect(await page.text('[data-language="node"].language-card')).not.toContain('nvm');
    await page.click('[data-language-all="node"]');
    await page.waitFor(`document.querySelectorAll('.language-card[data-language="node"] .language-version').length === 4`, 'every Node');
    expect(await page.clipped('#languages')).toEqual([]);
    await page.click('[data-version="nvm:24.1.0"] [data-language-menu]');
    await page.waitFor(`document.querySelector('.context-menu')`, 'its menu');
    expect(await page.text('.context-menu')).not.toContain('Remove');
});

test('the Services page keeps its tab and its place, and arrow keys move between tabs', async () => {
    const page = await open({}, { width: 1000, height: 300 });
    await openServices(page, 'languages');
    // Vixen's window is WebKit, which scrolls to the top when a size container is drawn again. Chrome doesn't.
    const containers = `(() => { const found = []; for (let e = document.querySelector('.language-card'); e; e = e.parentElement) if (getComputedStyle(e).containerType !== 'normal') found.push(e.className); return found; })()`;
    expect(await page.eval<string[]>(containers)).toEqual([]);
    const place = `document.querySelector('#view-services .page-body').scrollTop`;
    await page.eval(`document.querySelector('#view-services .page-body').scrollTop = 120`);
    await page.emit('languages-changed', null);
    await page.waitFor(`window.vixenFake.callsOf('list_languages').length > 1`, 'the languages again');
    expect(await page.eval<number>(place)).toBe(120);

    await page.click('[data-services-tab="languages"]');
    await page.press('ArrowRight');
    expect(await page.eval<string>(`document.activeElement.dataset.servicesTab`)).toBe('services');
    expect([await page.visible('#service-groups'), await page.visible('#languages'), await page.visible('#start-all')]).toEqual([true, false, true]);
    await page.press('ArrowRight');
    await page.click('.nav-item[data-view="mail"]');
    await page.click('.nav-item[data-view="services"]');
    expect([await page.visible('#languages'), await page.visible('#start-all')]).toEqual([true, false]);
});

test('a version is installed through Homebrew while the page shows how far it is', async () => {
    const page = await open();
    await openLanguages(page);
    await page.click('[data-language-add="php"]');
    await page.clickText('.context-menu button', 'PHP 8.5');
    await page.waitFor(`document.querySelector('[data-line="8.5"]')?.innerText.includes('Installing… Pouring php@8.5')`, 'how far it is');
    await page.waitFor(`document.querySelector('[data-version="homebrew:8.5"]')`, 'the new version');
    expect(await page.calls('install_language')).toEqual([{ language: 'php', line: '8.5' }]);
});

test('removing a version that runs something says what, and waits for a yes', async () => {
    const page = await open();
    await openLanguages(page);
    await page.click('[data-version="homebrew:8.4"] [data-language-menu]');
    await page.clickText('.context-menu button', 'Remove…');
    await page.waitFor(`document.querySelector('.dialog')?.innerText.includes('Your login shell and shop run on it.')`, 'what runs on it');
    await page.clickText('#dialog-actions button', 'Cancel');
    expect(await page.calls('remove_language')).toEqual([]);
    await page.click('[data-version="homebrew:8.4"] [data-language-menu]');
    await page.clickText('.context-menu button', 'Remove…');
    await page.clickText('#dialog-actions button', 'Remove Anyway');
    await page.waitFor(`!document.querySelector('[data-version="homebrew:8.4"]')`, 'it to go');
    expect(await page.calls('remove_language')).toEqual([{ language: 'php', id: 'homebrew:8.4', evenInUse: true }]);
});

test('a project’s settings show what each language runs on, install what’s missing and save a pick', async () => {
    const page = await open({}, { width: 1000, height: 700 });
    await openTask(page, 'ready');
    await page.click('.side-panel [data-action="project-settings"]');
    await page.click('[data-ps-section="languages"]');
    await page.waitFor(
        `document.querySelector('[data-project-language="php"]')?.innerText.includes('Asks for ~8.3.0 in composer.json. Runs 8.3.20 from Herd.')`,
        'what PHP runs on',
    );
    expect(await page.text('[data-project-language="node"]')).toContain('which isn’t installed');
    await page.clickText('[data-project-language="node"] button', 'Install Node 22');
    await page.waitFor(`document.querySelector('[data-project-language="node"]')?.innerText.includes('Runs 22.21.0 from Homebrew.')`, 'the new Node to fit');

    await page.click('[data-project-language="php"] [data-select-toggle]');
    await page.clickText('[data-project-language="php"] .dropdown-option', '8.4.12 from Homebrew');
    await page.waitFor(`document.querySelector('[data-project-language="php"]')?.innerText.includes('Runs your pick, 8.4.12')`, 'the pick');
    expect(await page.clipped('#dialog')).toEqual([]);
    await page.clickText('#dialog-actions button', 'Save');
    await page.waitFor(`window.vixenFake.callsOf('save_project_settings').length === 1`, 'the settings to be saved');
    expect((await page.calls('save_project_settings'))[0]).toMatchObject({ settings: { languages: { php: 'homebrew:8.4' } } });
});

test('a PHP’s limits are saved, and Xdebug is installed and switched off without losing what was typed', async () => {
    const page = await open({}, { width: 1000, height: 700 });
    await openLanguages(page);
    await page.click('[data-version="homebrew:8.4"] [data-language-menu]');
    await page.clickText('.context-menu button', 'PHP Settings…');
    await page.waitFor(`document.querySelector('#php-extensions')`, 'the settings');
    await page.click('[data-php-limit="memory_limit"]');
    await page.type('1G');
    await page.click('[data-php-add="xdebug"]');
    await page.waitFor(`document.querySelector('[data-php-extension="xdebug"]').innerText.includes('Installing… Building')`, 'how far it is');
    await page.waitFor(`document.querySelector('#php-xdebug')?.checked`, 'Xdebug to be on');
    expect(await page.clipped('#dialog')).toEqual([]);
    await page.click('#php-xdebug');
    await page.clickText('#dialog-actions button', 'Save');
    await page.waitFor(`window.vixenFake.callsOf('save_php_settings').length === 1`, 'the settings to be saved');
    expect(await page.calls('save_php_settings')).toEqual([{ id: 'homebrew:8.4', settings: { limits: { memory_limit: '1G' }, xdebug: false } }]);
});

test('each button in the sidebar footer shows its view', async () => {
    const page = await open();
    for (const view of ['mail', 'webhooks', 'requests', 'services', 'settings']) {
        await page.click(`.nav-item[data-view="${view}"]`);
        await page.waitFor(`document.querySelector('#view-${view}.active')`, `the ${view} view`);
        expect((await page.text(`#view-${view}`)).length, view).toBeGreaterThan(20);
        expect(await page.clipped(`#view-${view}`), view).toEqual([]);
    }
    await page.click('[data-action="new-task"]');
    await page.waitFor(`document.querySelector('#view-agents.active')`, 'the agents view');
    expect(await page.text('#agent-main')).toContain('What should we build in Shop?');
});

test('a task that only reads shows no branch and no worktree rows', async () => {
    const page = await open();
    await openTask(page, 'looking');
    await page.waitFor(`document.querySelector('.side-panel')`);
    const panel = await page.text('.side-panel');
    expect(panel).toContain('No worktree yet');
    expect(panel).not.toContain('vixen/explain-how-checkout-works');
    expect(panel).not.toContain('Changes');
    expect(await page.visible('#panel-code-map-saved'), 'the code map saved it nothing yet').toBe(false);
    expect(await page.eval<string>(`document.querySelector('.task-card[data-agent="looking"]').title`)).toContain('No branch yet');
});

test('a task that used tokens says so while the code map saved it nothing', async () => {
    const tokens = { input: 1200, cache_read: 40_000, cache_write: 0, output: 800 };
    const page = await open({ agents: [agent({ id: 'reader', project_id: 'shop', title: 'Read it all', base_commit: 'abc123', tokens })] });
    await openTask(page, 'reader');
    await page.waitFor(`document.querySelector('#panel-code-map-saved')`, 'the savings row');
    expect(await page.text('#panel-code-map-saved')).toMatch(/Saved\s+Nothing yet/);
});

test('the panel beside a task copies its names, and its menus line up with what opened them', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.waitFor(`document.querySelector('.panel-copy .panel-branch')`, 'the branch');
    await page.eval(`Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: async (text) => { window.copied = text; } } })`);
    await page.click('.panel-copy:has(.panel-branch)');
    await page.waitFor(`window.copied === 'vixen/add-a-confirmation-page-after-signing-up'`, 'the whole branch name');
    await page.clickText('.panel-copy', 'Database');
    await page.waitFor(`window.copied.startsWith('shop_add_a_confirmation')`, 'the database name');

    for (const [button, box] of [
        ['[data-panel-menu="finish"]', '.finish-actions'],
        ['[data-panel-menu="app"]', '[data-panel-menu="app"]'],
    ]) {
        await page.click(button);
        await page.waitFor(`document.querySelector('.context-menu')`, 'the menu');
        const right = (selector: string) => page.eval<number>(`Math.round(document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect().right)`);
        expect(await right('.context-menu'), button).toBe(await right(box));
        expect(await page.eval<number>(`document.querySelectorAll('.context-item:not(:has(> svg))').length`), 'every item has an icon').toBe(0);
        const expanded = `document.querySelector(${JSON.stringify(button)}).getAttribute('aria-expanded')`;
        expect(await page.eval(expanded), 'its button shows it is open').toBe('true');
        await page.press('Escape');
        expect(await page.eval(expanded), 'and closed again').toBeNull();
    }
});

test('a right-click menu taller than the smallest window scrolls to its last item', async () => {
    const page = await open({}, { width: 940, height: 560 });
    await openTask(page, 'ready');
    await page.eval(`(() => {
        const card = document.querySelector('.task-card[data-agent="ready"]');
        const box = card.getBoundingClientRect();
        card.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: box.left + 20, clientY: box.top + 10 }));
    })()`);
    const bounds = `(() => { const box = document.querySelector('.context-menu').getBoundingClientRect(); return box.top >= 0 && box.bottom <= innerHeight; })()`;
    expect(await page.eval<boolean>(bounds), 'it stays inside the window').toBe(true);
    await page.eval(
        `(() => { const menu = document.querySelector('.context-menu'); menu.scrollTop = menu.scrollHeight; return new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))); })()`,
    );
    const last = `(() => { const box = [...document.querySelectorAll('.context-item')].at(-1)?.getBoundingClientRect(); return !!box && box.bottom <= innerHeight; })()`;
    expect(await page.eval<boolean>(last), 'scrolling keeps it open, down to the last item').toBe(true);
});

test('the copy button sits beside the message, not between it and its file', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.waitFor(`document.querySelector('.message-user .file-chip')`, 'the message with a file');
    await page.hover('.message-user .bubble');
    const [bubble, copy] = [await page.box('.message-user .bubble'), await page.box('.message-user .message-copy')];
    expect(Math.abs(bubble.y + bubble.height / 2 - (copy.y + copy.height / 2)), 'level with a message of one line').toBeLessThan(1.5);
    expect(copy.x + copy.width).toBeLessThanOrEqual(bubble.x);
});

test('an opened tool call reads as what it did, without JSON, and code can be copied', async () => {
    const tool = (id: string, name: string, summary: string, input: Record<string, string>, output: string, is_error = false): Entry => ({
        kind: 'tool',
        id,
        name,
        summary,
        input,
        output,
        is_error,
    });
    const entries: Entry[] = [
        { kind: 'user', text: 'Round the total' },
        tool('1', 'Edit', 'cart.ts', { file_path: '/w/cart.ts', old_string: 'let a;\nreturn sum;', new_string: 'let a;\nreturn <b>round(sum);' }, 'The file has been updated'),
        tool('2', 'Bash', 'npm test', { command: 'npm test', description: 'Run the tests' }, 'It broke', true),
        { kind: 'assistant', text: 'Done:\n\n```ts\nround(sum);\n```' },
    ];
    const page = await open({ agents: [agent({ id: 'round', project_id: 'shop', title: 'Round it', base_commit: 'abc', status: 'working' })], transcripts: { round: entries } });
    await openTask(page, 'round');
    await page.click('.tool-group-row');
    await page.waitFor(`document.querySelectorAll('.tool-row').length === 2`, 'the calls');
    await page.eval(`document.querySelector('.tool-row').click()`);
    await page.waitFor(`document.querySelector('.tool-changes')`, 'the change');
    await page.eval(`document.querySelectorAll('.tool-row')[1].click()`);
    await page.waitFor(`document.querySelector('.tool-output.error')`, 'the output');
    expect(await page.eval<string[]>(`[...document.querySelectorAll('.tool-changes > div')].map((line) => line.className + ' ' + line.querySelector('code').textContent)`)).toEqual(
        ['context let a;', 'removed return sum;', 'added return <b>round(sum);'],
    );
    expect(
        await page.eval<string[]>(`[...document.querySelectorAll('.tool-detail')].map((detail) => detail.innerText.includes('{') || detail.innerText.includes('npm test'))`),
        'no JSON, and nothing the row says already',
    ).toEqual([false, false]);
    expect(await page.text('.tool.error .tool-detail')).toMatch(/Run the tests\s+It broke/);
    expect(await page.hardToRead('.tool-list')).toEqual([]);

    await page.eval(`Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: async (text) => { window.copied = text; } } })`);
    await page.hover('.md-block');
    await page.click('.md-copy');
    await page.waitFor(`window.copied === 'round(sum);'`, 'the code');
    await page.waitFor(`document.querySelector('.toast')`, 'the notice');
    const clear = `document.querySelector('.toasts').getBoundingClientRect().bottom <= document.querySelector('#agent-composer').getBoundingClientRect().top`;
    expect(await page.eval<boolean>(clear), 'the notice leaves the message box free').toBe(true);
});

test('a task with a worktree shows its branch, app and Changes', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.waitFor(`document.querySelector('.side-panel')?.innerText.includes('+2')`, 'the Changes count');
    const panel = await page.text('.side-panel');
    expect(panel).toContain('vixen/add-a-confirmation-page-after-signing-up');
    expect(panel).toContain('shop_add_a_confirmation_page');
    expect(await page.text('#panel-code-map-saved'), 'what the code map saved this chat').toMatch(/Saved\s+120k tokens · \$0\.48/);
    const fits = `(() => { const value = document.querySelector('#panel-code-map-saved .panel-value'); return value.scrollWidth <= value.clientWidth + 1; })()`;
    expect(await page.eval<boolean>(fits), 'it fits the panel, dollars and all').toBe(true);
    expect(await page.text('#agent-main')).toContain('confirmation page');
});

test('Changes keeps loading for the open task while the task before’s changes answer late', async () => {
    const task = (id: string, title: string) => agent({ id, project_id: 'shop', title, base_commit: 'abc123', changed_files: ['server.js'] });
    const page = await open({ agents: [task('first', 'Serve the confirmation page'), task('other', 'Tidy the server')] });
    await page.eval(`window.vixenFake.hold('agent_diff')`);
    await openTask(page, 'first');
    await page.waitFor(`window.vixenFake.callsOf('agent_diff').length === 1`, 'the first task’s changes to load');
    await openTask(page, 'other');
    await page.waitFor(`window.vixenFake.callsOf('agent_diff').length === 2`, 'the other task’s changes to load');
    await page.eval(`window.vixenFake.releaseOldest('agent_diff')`);
    // What the late answer would change shows within a frame or two.
    await sleep(200);
    expect(await page.eval<boolean>(`!!document.querySelector('.panel-row[data-agent-view="changes"] .spinner')`), 'still loading').toBe(true);
    await page.eval(`window.vixenFake.release('agent_diff')`);
    await page.waitFor(`!document.querySelector('.panel-row[data-agent-view="changes"] .spinner')`, 'the changes to load');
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

test('Settings moves the terminal below the conversation and back, with the same shell', async () => {
    const page = await open({}, { width: 1240, height: 800 });
    await openTask(page, 'ready');
    await page.press('j', { meta: true });
    await page.waitFor(`document.querySelector('#terminal-panel .xterm')`, 'the terminal');
    const side = await page.box('#terminal-panel');
    expect(side.x, 'beside the conversation by default').toBeGreaterThanOrEqual((await page.box('.agent-column')).x + (await page.box('.agent-column')).width - 1);

    const pick = async (position: string) => {
        await page.click('.nav-item[data-view="settings"]');
        await page.click(`[data-pref="terminal_position"][data-value="${position}"]`);
        await page.waitFor(`document.querySelector('[data-pref="terminal_position"][data-value="${position}"]').getAttribute('aria-checked') === 'true'`, 'the choice to show');
        await page.waitFor(`window.vixenFake.callsOf('save_preferences').at(-1)?.args.preferences.terminal_position === '${position}'`, 'the choice to be saved');
        await openTask(page, 'ready');
        await page.waitFor(`document.querySelector('#terminal-panel .xterm')`, 'the terminal again');
        // The view slides in a few pixels as it opens.
        await page.waitFor(`document.getAnimations().every((animation) => animation.animationName !== 'fade-in')`, 'the view to finish opening');
    };
    await pick('bottom');
    const [column, below] = [await page.box('.agent-column'), await page.box('#terminal-panel')];
    expect(below.y, 'under the conversation').toBeGreaterThanOrEqual(column.y + column.height - 1);
    expect(below.width, 'as wide as the conversation').toBeCloseTo(column.width, 0);
    expect(below.y + below.height, 'inside the window').toBeLessThanOrEqual(801);
    expect(await page.visible('#agent-input')).toBe(true);

    await pick('side');
    expect((await page.box('#terminal-panel')).x).toBeCloseTo(side.x, 0);
    expect((await page.calls('open_terminal')).length, 'one shell all along').toBe(1);
});

test('in the terminal ⌘K clears it rather than opening the palette, and ⌘. doesn’t stop the agent', async () => {
    const working = agent({ id: 'busy', project_id: 'shop', title: 'Speed up the cart', status: 'working', running: true, base_commit: 'abc' });
    const page = await open({ agents: [working] });
    await openTask(page, 'busy');
    await page.press('j', { meta: true });
    await page.waitFor(`document.activeElement?.closest('.xterm')`, 'the keyboard in the terminal');
    await page.type('ls');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('#terminal-panel .xterm-rows')?.innerText.includes('ran: ls')`, 'the shell to answer');

    await page.press('k', { meta: true });
    await page.waitFor(`!document.querySelector('#terminal-panel .xterm-rows')?.innerText.includes('ran: ls')`, 'the screen to be cleared');
    expect(await page.visible('#palette'), 'no palette').toBe(false);
    await page.press('.', { meta: true });
    await sleep(200);
    expect(await page.calls('stop_agent')).toEqual([]);
    expect(await page.eval(`!!document.activeElement?.closest('.xterm')`), 'the keyboard stays in the terminal').toBe(true);
});

test('the shell hears the terminal’s size when the window changes while it starts', async () => {
    const page = await open({}, { width: 1240, height: 800 });
    await openTask(page, 'ready');
    await page.eval(`window.vixenFake.hold('open_terminal')`);
    await page.press('j', { meta: true });
    await page.waitFor(`window.vixenFake.callsOf('open_terminal').length === 1`, 'the shell to be starting');
    const [opened] = await page.calls('open_terminal');
    const wide = (await page.box('#terminal-panel .xterm-screen')).width;

    await page.resize(1000, 600);
    await page.waitFor(`document.querySelector('#terminal-panel .xterm-screen').getBoundingClientRect().width < ${wide}`, 'the screen to fit the smaller window');
    await page.eval(`window.vixenFake.release('open_terminal')`);
    await page.waitFor(`window.vixenFake.callsOf('resize_terminal').length > 0`, 'the shell to hear the new size');

    const told = (await page.calls('resize_terminal')).at(-1) ?? {};
    const narrow = (await page.box('#terminal-panel .xterm-screen')).width;
    expect(Number(told.cols)).toBe(Math.round((Number(opened.cols) * narrow) / wide));
    expect(Number(told.rows)).toBeLessThan(Number(opened.rows));
});

/** Open the ready task's browser pane and wait for its page. */
async function openBrowserPane(page: Page): Promise<void> {
    await openTask(page, 'ready');
    await page.click('[data-action="toggle-browser"]');
    await page.waitFor(`document.querySelector('.browser-page img')?.naturalWidth > 0 && !document.querySelector('.browser-page').hidden`, 'the page’s picture');
}

/** The mouse and keys passed on to the page so far, in order. */
const passedOn = `window.vixenFake.callsOf('use_browser_pane').flatMap((call) => call.args.inputs)`;

test('Open in your browser opens the page, also on sample data without a backend', async () => {
    const page = await open();
    await openBrowserPane(page);
    await page.click('[data-pane="outside"]');
    await page.waitFor(`window.vixenFake.callsOf('open_url').length === 1`, 'the page to open');
    expect(await page.calls('open_url')).toEqual([{ url: 'http://127.0.0.1:8001/' }]);

    const preview = await open(null);
    await preview.click('[data-toggle-group="settled"]');
    await openBrowserPane(preview);
    await preview.eval(`window.open = (url) => { window.openedTab = url; return null; }`);
    await preview.click('[data-pane="outside"]');
    await preview.waitFor(`window.openedTab?.startsWith('blob:')`, 'the sample page in a tab');
});

test('the browser opens the task’s app beside the chat, and passes the mouse and keys on to it', async () => {
    const page = await open();
    await openBrowserPane(page);
    expect(await page.visible('#side-panel'), 'it takes the panel’s place').toBe(false);
    expect((await page.calls('open_browser_pane'))[0]).toMatchObject({ id: 'ready', url: null });
    expect(await page.eval<string>(`document.querySelector('.browser-address').value`)).toBe('127.0.0.1:8001');
    expect(await page.clipped('#agent-main')).toEqual([]);

    await page.click('.browser-page');
    await page.press('h');
    await page.press('a', { meta: true });
    await page.type('é');
    await page.waitFor(`${passedOn}.some((input) => input.kind === 'text')`, 'the text to reach the page');
    const inputs = await page.eval<{ kind: string; action?: string; down?: boolean; text?: string; commands?: string[] }[]>(passedOn);
    expect(inputs.filter((input) => input.kind === 'mouse' && input.action !== 'move').map((input) => input.action)).toEqual(['down', 'up']);
    expect(inputs.filter((input) => input.down).map((input) => input.commands?.[0] ?? input.text)).toEqual(['h', 'selectAll']);
    expect(await page.eval<string>(`document.querySelector('#agent-input').value`), 'nothing is typed in the message').toBe('');

    await page.press('B', { meta: true, shift: true, code: 'KeyB' });
    await page.waitFor(`!document.querySelector('.browser-panel') && document.querySelector('#side-panel')`, 'the panel to come back');
});

test('an address being typed in the browser goes on where it was when the task is drawn again', async () => {
    const page = await open();
    await openBrowserPane(page);
    await page.click('.browser-address');
    await page.eval(`document.querySelector('.browser-address').select()`);
    await page.type('/ca');
    await page.eval(`window.drawnBefore = document.querySelector('#agent-main .topbar')`);
    await page.eval(`document.querySelector('#view-tabs [data-agent-view="changes"]').click()`);
    await page.waitFor(`document.querySelector('#agent-main .topbar') !== window.drawnBefore`, 'the task to be drawn again');
    await page.type('rt');
    expect(await page.eval(`document.querySelector('.browser-address').value`)).toBe('/cart');
});

test('an address typed in the browser opens there, and one that fails says why and can be tried again', async () => {
    const page = await open();
    await openBrowserPane(page);
    await page.eval(`window.vixenFake.refuse('open_browser_pane', 'Nothing answers at /cart.', 1)`);
    await page.eval(`document.querySelector('.browser-address').select()`);
    await page.click('.browser-address');
    await page.eval(`document.querySelector('.browser-address').select()`);
    await page.type('/cart');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('.browser-note')?.innerText.includes('Nothing answers at /cart.')`, 'the reason');
    expect(await page.eval(`document.querySelector('.browser-address').value`), 'the address that failed, not the page before it').toBe('/cart');
    await page.click('[data-pane="retry"]');
    await page.waitFor(`document.querySelector('.browser-address').value === '127.0.0.1:8001/cart'`, 'the page');
    expect((await page.calls('open_browser_pane')).map((call) => call.url)).toEqual([null, '/cart', '/cart']);
    expect(await page.visible('.browser-note')).toBe(false);
});

test('a comment on an element of the page goes to the agent once, with a picture', async () => {
    const page = await open();
    await openBrowserPane(page);
    await page.click('[data-pane="pick"]');
    const box = await page.box('.browser-page');
    const at = { x: box.x + 60, y: box.y + 118, button: 'left', clickCount: 1 };
    await page.mouse('mouseMoved', { ...at, button: 'none', clickCount: 0 });
    await page.waitFor(`!document.querySelector('.browser-outline').hidden`, 'the element to be outlined');
    expect(await page.text('.browser-outline')).toBe('button.pay');
    await page.mouse('mousePressed', at);
    await page.mouse('mouseReleased', at);
    await page.waitFor(`document.activeElement?.dataset.part === 'comment'`, 'the comment box');
    expect(await page.eval(`${passedOn}.some((input) => input.action === 'down' || input.action === 'up')`), 'the page isn’t clicked').toBe(false);
    await page.type('Make it blue');
    // The task being drawn again loses nothing.
    await page.click('[data-agent-view="changes"]');
    await page.click('[data-agent-view="chat"]');
    expect(await page.eval<string>(`document.querySelector('[data-part="comment"]').value`)).toBe('Make it blue');
    await page.click('[data-part="comment"]');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('[data-pane="send-comments"]')`, 'Send');
    await page.eval(
        `(() => { const send = document.querySelector('[data-pane="send-comments"]'); send.click(); document.querySelector('[data-pane="send-comments"]')?.click(); })()`,
    );
    await page.waitFor(`document.querySelector('.browser-comments').hidden`, 'the comment to be sent');
    const sent = await page.calls('send_to_agent');
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({ id: 'ready', images: [{ media_type: 'image/jpeg' }] });
    expect(String(sent[0]?.text)).toContain('1. Make it blue');
});

test('a dialog of the page waits for the user’s answer', async () => {
    const page = await open();
    await openBrowserPane(page);
    await page.eval(`window.vixenFake.page({ dialog: { kind: 'confirm', message: '<b>Delete it?</b>', text: '' } })`);
    await page.waitFor(`document.querySelector('.browser-dialog')?.innerText.includes('<b>Delete it?</b>')`, 'the question, as text');
    await page.click('[data-pane="dialog-cancel"]');
    await page.waitFor(`document.querySelector('.browser-dialog').hidden`, 'the dialog to go');
    expect(await page.calls('answer_page_dialog')).toMatchObject([{ id: 'ready', accept: false }]);
});

test('without Vixen’s browser the pane offers the download, then opens the app', async () => {
    const page = await open({ noBrowser: true });
    await openTask(page, 'ready');
    await page.click('[data-action="toggle-browser"]');
    await page.waitFor(`document.querySelector('[data-pane="download"]')`, 'the offer');
    expect(await page.calls('open_browser_pane'), 'nothing is downloaded unasked').toEqual([]);
    await page.click('[data-pane="download"]');
    await page.waitFor(`document.querySelector('.browser-page img')?.naturalWidth > 0`, 'the app');
});

test('a page shown wider than the pane still gets clicks where they were made', async () => {
    const page = await open();
    await openBrowserPane(page);
    await page.click('[data-pane="size"]');
    await page.clickText('.context-menu button', 'Desktop');
    await page.waitFor(`window.vixenFake.callsOf('resize_browser_pane').at(-1)?.args.width === 1280`, 'the page to be laid out wider');
    await page.waitFor(`document.querySelector('.browser-page img').naturalWidth === 2560`, 'its picture');
    const box = await page.box('.browser-page');
    const at = { x: box.x + box.width / 2, y: box.y + 50, button: 'left', clickCount: 1 };
    await page.mouse('mousePressed', at);
    await page.mouse('mouseReleased', at);
    await page.waitFor(`${passedOn}.some((input) => input.action === 'up')`, 'the click');
    const x = await page.eval<number>(`${passedOn}.find((input) => input.action === 'down').x`);
    expect(Math.abs(x - 640)).toBeLessThan(2);
});

test('a page shown as on a phone is told so, and a comment lands on the element of a page zoomed out to fit', async () => {
    const page = await open();
    await openBrowserPane(page);
    await page.click('[data-pane="size"]');
    await page.clickText('.context-menu button', 'Phone');
    await page.waitFor(`window.vixenFake.callsOf('resize_browser_pane').at(-1)?.args.device === 'phone'`, 'the phone');
    expect((await page.calls('resize_browser_pane')).at(-1)).toMatchObject({ width: 390, device: 'phone' });
    await page.waitFor(`document.querySelector('.browser-page').getBoundingClientRect().width === 390`, 'the page as wide as a phone');

    // A page that isn't made for phones: 1 of its points is half a point of the screen.
    await page.eval(`window.vixenFake.zoomPage(0.5)`);
    await page.waitFor(`document.querySelector('.browser-page img').naturalWidth === 780`, 'its picture');
    await page.click('[data-pane="pick"]');
    const box = await page.box('.browser-page');
    const at = { x: box.x + 50, y: box.y + 100, button: 'left', clickCount: 1 };
    await page.mouse('mousePressed', at);
    await page.mouse('mouseReleased', at);
    await page.waitFor(`document.activeElement?.dataset.part === 'comment'`, 'the comment box');
    const asked = (await page.calls('inspect_browser_pane')).at(-1);
    expect([Math.round(Number(asked?.x)), Math.round(Number(asked?.y))], 'in the page’s own points').toEqual([100, 200]);
    const outline = await page.box('.browser-outline');
    expect([outline.x - box.x, outline.width], 'the button at 24, 120 wide, drawn at half').toEqual([12, 60]);

    await page.click('[data-pane="size"]');
    await page.clickText('.context-menu button', 'Fit the Pane');
    await page.waitFor(`window.vixenFake.callsOf('resize_browser_pane').at(-1)?.args.device === 'desktop'`, 'the desktop again');
});

test('in the smallest window the browser leaves the chat room, and all its buttons and a comment fit', async () => {
    const page = await open({}, { width: 940, height: 640, scheme: 'light' });
    await openBrowserPane(page);
    await page.click('[data-pane="pick"]');
    const box = await page.box('.browser-page');
    const at = { x: box.x + 60, y: box.y + 118, button: 'left', clickCount: 1 };
    await page.mouse('mousePressed', at);
    await page.mouse('mouseReleased', at);
    await page.waitFor(`document.activeElement?.dataset.part === 'comment'`, 'the comment box');
    expect(
        await page.eval(
            `[...document.querySelectorAll('.browser-host button, .browser-host .browser-address')].every((part) => { const box = part.getBoundingClientRect(); return !box.width || (box.left >= 0 && box.right <= innerWidth && box.bottom <= innerHeight); })`,
        ),
    ).toBe(true);
    expect((await page.box('.composer-dock')).width).toBeGreaterThan(280);
    expect((await page.box('.browser-address')).width).toBeGreaterThan(80);
});

/** Drag the line of `name` by `x` and `y`, in a few steps as a hand would. `during` runs before the mouse is let go. */
async function dragLine(page: Page, name: string, x: number, y: number, during: () => Promise<void> = async () => {}): Promise<void> {
    const visible = `[...document.querySelectorAll('[data-resize="${name}"]')].find((line) => line.getClientRects().length && !line.closest('[aria-hidden="true"]'))`;
    const line = await page.eval<{ x: number; y: number }>(
        `(() => { const box = ${visible}.getBoundingClientRect(); return { x: box.x + (box.width ? box.width / 2 : 1), y: box.y + (box.height ? box.height / 2 : 1) }; })()`,
    );
    const at = (part: number) => ({ x: line.x + x * part, y: line.y + y * part, button: 'left', clickCount: 1, buttons: 1 });
    await page.mouse('mousePressed', at(0));
    for (const part of [0.1, 0.5, 1]) await page.mouse('mouseMoved', at(part));
    await during();
    await page.mouse('mouseReleased', { ...at(1), buttons: 0 });
}

test('dragging the line beside the browser makes it bigger, and the page and the next visit follow', async () => {
    const page = await open({}, { width: 1500, height: 800 });
    await openBrowserPane(page);
    const width = async () => (await page.box('#browser-panel')).width;
    const before = await width();
    await dragLine(page, 'browser', -150, 0, async () => {
        // The conversation being drawn again mustn't end the drag.
        await page.eval(`document.querySelector('[data-agent-view="changes"]').click()`);
        expect(await width()).toBeCloseTo(before + 150, 0);
    });
    expect(await width()).toBeCloseTo(before + 150, 0);
    const stage = await page.eval<number>(`document.querySelector('.browser-host [data-part="stage"]').clientWidth`);
    await page.waitFor(`window.vixenFake.callsOf('resize_browser_pane').at(-1)?.args.width === ${stage}`, 'the page to be laid out wider');
    await page.mouse('mouseMoved', { x: 700, y: 400, button: 'none', clickCount: 0 });
    expect(await width(), 'let go').toBeCloseTo(before + 150, 0);

    await page.click('[data-action="toggle-browser"]');
    await page.click('[data-action="toggle-browser"]');
    await page.waitFor(`document.querySelector('#browser-panel')`, 'the browser again');
    expect(await width(), 'as it was left').toBeCloseTo(before + 150, 0);
    expect(await page.eval(`localStorage.getItem('vixen.size--browser-width')`)).toBe(String(Math.round(before + 150)));

    await dragLine(page, 'browser', -1000, 0);
    expect((await page.box('.agent-column')).width, 'the chat keeps room').toBeCloseTo(320, 0);
    await page.resize(940, 640);
    expect((await page.box('.agent-column')).width, 'in a smaller window too').toBeGreaterThan(280);
    await page.resize(1500, 800);

    await page.rightClick('[data-resize="browser"]');
    await page.clickText('.context-menu button', 'Reset Size');
    expect(await width()).toBeCloseTo(before, 0);
    expect(await page.eval(`localStorage.getItem('vixen.size--browser-width')`)).toBeNull();
});

test('the sidebar, the terminal, the lists and the drawers can be resized too', async () => {
    const page = await open({}, { width: 1500, height: 800 });
    const grows = async (name: string, pane: string, x: number, y: number) => {
        const before = await page.box(pane);
        await dragLine(page, name, x, y);
        const after = await page.box(pane);
        expect(after.width - before.width, `${name}, width`).toBeCloseTo(y ? 0 : 60, 0);
        expect(after.height - before.height, `${name}, height`).toBeCloseTo(y ? 60 : 0, 0);
    };
    await grows('sidebar', '#task-pane', 60, 0);
    await dragLine(page, 'sidebar', -400, 0);
    expect((await page.box('#task-pane')).width).toBe(220);
    expect(await page.clipped('.sidebar-footer'), 'its buttons still fit').toEqual([]);

    await openTask(page, 'ready');
    await page.click('[data-action="toggle-panel"]');
    await page.press('j', { meta: true });
    await page.waitFor(`document.querySelector('#terminal-panel .xterm')`, 'the terminal');
    await grows('terminal', '#terminal-panel', -60, 0);
    await page.eval(`document.querySelector('.agent-split').classList.add('terminal-below')`);
    await grows('terminal', '#terminal-panel', 0, -60);

    await page.click('.nav-item[data-view="mail"]');
    await grows('list', '.view.active .mail-list-pane', 60, 0);
    const list = (await page.box('.view.active .mail-list-pane')).width;
    await page.click('.nav-item[data-view="webhooks"]');
    expect((await page.box('.view.active .mail-list-pane')).width, 'both lists alike').toBe(list);

    await openServices(page);
    await page.eval(`(() => { const drawer = document.querySelector('#log-drawer'); drawer.classList.add('open'); drawer.setAttribute('aria-hidden', 'false'); })()`);
    await page.waitFor(`document.querySelector('#log-drawer').getAnimations().length === 0`, 'the drawer to slide in');
    await grows('drawer', '#log-drawer', -60, 0);
});

test('the arrow keys resize a pane, and a double-click gives it its own size back', async () => {
    const page = await open();
    await page.eval(`document.querySelector('[data-resize="sidebar"]').focus()`);
    await page.press('ArrowRight');
    expect((await page.box('#task-pane')).width).toBe(288);
    expect(await page.eval(`document.activeElement.getAttribute('aria-valuenow')`)).toBe('288');
    const line = await page.box('[data-resize="sidebar"]');
    for (const clickCount of [1, 2]) {
        const at = { x: line.x + 1, y: line.y + 300, button: 'left', clickCount };
        await page.mouse('mousePressed', { ...at, buttons: 1 });
        await page.mouse('mouseReleased', at);
    }
    expect((await page.box('#task-pane')).width).toBe(272);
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

test('long chats are summarized at 400k tokens unless Settings says otherwise', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="agents"]');
    const button = `[...document.querySelectorAll('.setting-row, .settings-row, .row')].find((row) => row.innerText.includes('Summarize long chats at'))`;
    await page.waitFor(button, 'the setting');
    expect(await page.eval<string>(`${button}.innerText`)).toContain('400k tokens');
});

test('Allow all can be picked for a new task and in Settings', async () => {
    const page = await open();
    expect(await page.text('.composer-under .access-button'), 'under the box, beside the project').toBe('Auto');
    await page.click('.composer-under .access-button');
    await page.click('[data-agent-permission="allowAll"]');
    await page.waitFor(`document.querySelector('.access-button')?.innerText === 'Allow all'`, 'the mode under the box');
    await page.click('#new-agent-input');
    await page.type('Clean up the cart');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('create_agent').length === 1`, 'the task to be asked for');
    const [created] = await page.calls('create_agent');
    expect(created.permissionMode).toBe('allowAll');

    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="agents"]');
    await page.click('[data-pref="permission_mode"][data-value="allowAll"]');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').length > 0`);
    const saved = (await page.calls('save_preferences')).at(-1) as { preferences: { permission_mode: string } };
    expect(saved.preferences.permission_mode).toBe('allowAll');
});

test('an error thrown in the window is reported once, and a refused command’s message is not', async () => {
    const page = await open();
    await page.eval(`(() => {
        void Promise.reject('Choose a port of 1024 or higher.');
        for (const n of [1, 2]) setTimeout(() => { throw new TypeError('agent is undefined'); }, 0);
        setTimeout(() => { window.thrownTwice = true; }, 0);
    })()`);
    await page.waitFor('window.thrownTwice === true', 'both errors to be thrown');
    await page.waitFor(`window.vixenFake.callsOf('report_window_error').length > 0`, 'the error to be reported');
    const reports = (await page.calls('report_window_error')) as { error: { name: string; message: string; frames: unknown[] } }[];
    expect(reports.map((report) => [report.error.name, report.error.message])).toEqual([['TypeError', 'agent is undefined']]);
    expect(reports[0].error.frames.length).toBeGreaterThan(0);
    // Thrown on purpose: they aren't the page's problems.
    page.errors.length = 0;
});

test('error reports can be turned off in Settings', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-toggle-pref="error_reports"]');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').length > 0`, 'the setting to be saved');
    const saved = (await page.calls('save_preferences')).at(-1) as { preferences: { error_reports: boolean } };
    expect(saved.preferences.error_reports).toBe(false);
});

test('notifications reach a phone through ntfy once its topic is saved, and a test that doesn’t arrive says why', async () => {
    const page = await open({ phoneRefuses: 'ntfy refused the notification (403 Forbidden).' });
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="notifications"]');
    expect(await page.text('#phone-row')).toContain('Also notify about tasks on your phone with ntfy or Pushover.');
    await page.click('[data-dropdown="phone"]');
    await page.click('.dropdown.open [data-pref="phone"][data-value="ntfy"]');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').some((call) => call.args.preferences.phone === 'ntfy')`, 'ntfy to be chosen');
    await page.waitFor(`document.querySelector('#phone-row')?.innerText.includes('Subscribe to a hard-to-guess topic')`, 'how to set it up');
    expect(await page.visible('[data-test-phone]'), 'nothing to test before a topic').toBe(false);

    await page.click('[data-phone-form="ntfy"] input[name="address"]');
    await page.type('vixen-x7Q');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('#phone-row')?.innerText.includes('Sends to ntfy.sh/…x7Q.')`, 'where it sends');
    expect((await page.calls('set_phone_address')).at(-1)).toEqual({ service: 'ntfy', address: 'vixen-x7Q', token: '' });
    await page.waitFor(`!document.querySelector('.toast')`, 'the toast to go');

    await page.eval(`window.vixenFake.hold('test_phone')`);
    await page.click('[data-test-phone]');
    await page.waitFor(`document.querySelector('[data-test-phone]')?.disabled`, 'no second test while one is on its way');
    await page.eval(`window.vixenFake.release('test_phone')`);
    await page.waitFor(
        `document.querySelector('#phone-row')?.innerText.includes('The last one didn’t arrive: ntfy refused the notification (403 Forbidden).')`,
        'why it didn’t arrive',
    );

    await page.click('[data-dropdown="phone"]');
    await page.click('.dropdown.open [data-pref="phone"][data-value="pushover"]');
    await page.waitFor(`document.querySelector('#phone-row')?.innerText.includes('pushover.net')`, 'Pushover’s own setup');
    expect(await page.text('#phone-row'), 'ntfy’s topic and error stay with ntfy').not.toContain('ntfy.sh');
    expect(await page.visible('[data-test-phone]'), 'nothing to test before Pushover’s keys').toBe(false);
    await page.click('[data-dropdown="phone"]');
    await page.click('.dropdown.open [data-pref="phone"][data-value="ntfy"]');
    await page.waitFor(`document.querySelector('#phone-row')?.innerText.includes('The last one didn’t arrive')`, 'ntfy’s error back');
    await page.click('[data-phone-form="ntfy"] input[name="address"]');
    await page.type('vixen-y8R');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('#phone-row')?.innerText.includes('Sends to ntfy.sh/…y8R.')`, 'a new topic to clear the old error');
    await page.waitFor(`!document.querySelector('.toast')`, 'the toast over the last rows to go');

    await page.click('[data-dropdown="phone_when"]');
    await page.click('.dropdown.open [data-pref="phone_when"][data-value="always"]');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').some((call) => call.args.preferences.phone_when === 'always')`, 'always to be saved');
    expect(await page.clipped('#view-settings')).toEqual([]);
});

test('each event is picked for the Mac and the phone apart, and being away for the phone takes as long as picked', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="notifications"]');
    expect(await page.eval(`document.querySelectorAll('[data-events="mac_events"]:checked').length`), 'all on until switched off').toBe(4);
    expect(await page.visible('[data-events="phone_events"]'), 'no phone yet').toBe(false);
    await page.click('[data-dropdown="phone"]');
    await page.click('.dropdown.open [data-pref="phone"][data-value="ntfy"]');
    await page.waitFor(`document.querySelectorAll('[data-events="phone_events"]:checked').length === 4`, 'the phone’s events');

    await page.click('[data-events="phone_events"][data-event="finished"]');
    const saved = `window.vixenFake.callsOf('save_preferences').at(-1).args.preferences`;
    await page.waitFor(`${saved}.phone_events.finished === false`, 'the phone to stay quiet about finished tasks');
    expect(await page.eval(`${saved}.mac_events.finished`), 'the Mac still tells').toBe(true);
    expect(await page.eval(`document.activeElement.dataset.events + ' ' + document.activeElement.dataset.event`), 'the keyboard stays where it was').toBe('phone_events finished');

    await page.click('[data-dropdown="phone_away_after"]');
    await page.click('.dropdown.open [data-pref="phone_away_after"][data-value="15"]');
    await page.waitFor(`${saved}.phone_away_after === '15'`, 'the time to be saved');
    expect(await page.text('#settings-content')).toContain('Away means this Mac went unused for 15 minutes.');
    await page.click('[data-dropdown="phone_when"]');
    await page.click('.dropdown.open [data-pref="phone_when"][data-value="always"]');
    await page.waitFor(`!document.querySelector('[data-dropdown="phone_away_after"]')`, 'no time to pick when it always hears');
    expect(await page.clipped('#view-settings')).toEqual([]);
});

test('quiet hours show their times once on, and the settings search finds them', async () => {
    const page = await open();
    await searchSettings(page, 'do not disturb');
    expect((await settingsFound(page)).join(' ')).toContain('Quiet hours');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('[data-toggle-pref="quiet_hours"]')`, 'the row');
    expect(await page.visible('[data-dropdown="quiet_from"]')).toBe(false);
    await page.click('[data-toggle-pref="quiet_hours"]');
    await page.waitFor(`document.querySelector('.quiet-times')?.closest('.settings-row').innerText.includes('Ends the next day.')`, 'from 22:00 to 08:00');
    await page.click('[data-dropdown="quiet_to"]');
    await page.click('.dropdown.open [data-pref="quiet_to"][data-value="23:30"]');
    const saved = `window.vixenFake.callsOf('save_preferences').at(-1).args.preferences`;
    await page.waitFor(`${saved}.quiet_hours && ${saved}.quiet_from === '22:00' && ${saved}.quiet_to === '23:30'`, 'the times to be saved');
    expect(await page.text('#settings-content')).not.toContain('Ends the next day.');
    expect(await page.clipped('#view-settings')).toEqual([]);
});

test('keeping the Mac awake while tasks work is on until turned off in Settings', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="agents"]');
    expect(await page.eval(`document.querySelector('[data-toggle-pref="keep_awake"]').getAttribute('aria-checked')`)).toBe('true');
    await page.click('[data-toggle-pref="keep_awake"]');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').length > 0`, 'the setting to be saved');
    const saved = (await page.calls('save_preferences')).at(-1) as { preferences: { keep_awake: boolean } };
    expect(saved.preferences.keep_awake).toBe(false);
});

test('Vixen is added to coding agents outside it from Settings, and the row says where', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="tools"]');
    const row = `document.querySelector('[data-toggle-pref="coding_agents_mcp"]').closest('.settings-row')`;
    expect(await page.eval(`document.querySelector('[data-toggle-pref="coding_agents_mcp"]').getAttribute('aria-checked')`), 'off until turned on').toBe('false');
    expect(await page.eval<string>(`${row}.innerText`)).toContain('Use Vixen in your coding agents (MCP)');
    await page.click('[data-toggle-pref="coding_agents_mcp"]');
    await page.waitFor(`${row}.innerText.includes('Added to Claude Code and Cursor.')`, 'where Vixen was added');
    expect((await page.calls('set_coding_agents_mcp')).at(-1)).toEqual({ enabled: true });
    expect(await page.calls('save_preferences'), 'its own command saves it').toEqual([]);
    await page.click('[data-toggle-pref="coding_agents_mcp"]');
    await page.waitFor(`document.querySelector('[data-toggle-pref="coding_agents_mcp"]').getAttribute('aria-checked') === 'false'`, 'the switch to go off');
    expect((await page.calls('set_coding_agents_mcp')).at(-1)).toEqual({ enabled: false });
});

test('splitting big requests, telling agents about conflicts and pulling before a task starts are on until turned off in Settings', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="agents"]');
    for (const key of ['split_requests', 'tell_conflicts', 'pull_base_branch']) {
        expect(await page.eval(`document.querySelector('[data-toggle-pref="${key}"]').getAttribute('aria-checked')`), key).toBe('true');
        await page.click(`[data-toggle-pref="${key}"]`);
        await page.waitFor(`window.vixenFake.callsOf('save_preferences').some((call) => call.args.preferences.${key} === false)`, `${key} to be turned off`);
    }
});

test('Settings picks how commit messages and pull requests are written, with instructions of your own', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="git"]');
    expect(await page.text('[data-dropdown="writing_style"]'), 'the repository’s style unless changed').toBe('Repository’s style');
    expect(await page.eval(`document.querySelector('[data-toggle-pref="follow_pull_request_template"]').getAttribute('aria-checked')`)).toBe('true');
    expect(await page.eval(`!!document.querySelector('#settings-writing-instructions')`), 'no field for a style that needs none').toBe(false);

    await page.click('[data-dropdown="writing_style"]');
    await page.click('.dropdown.open [data-pref="writing_style"][data-value="own"]');
    await page.waitFor(`!!document.querySelector('#settings-writing-instructions')`, 'the field for the instructions');
    await page.click('#settings-writing-instructions');
    await page.type('Start with <b>the ticket</b>.');
    // Switched while the text is still waiting to be saved: both are kept.
    await page.click('[data-toggle-pref="follow_pull_request_template"]');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').at(-1)?.args.preferences.follow_pull_request_template === false`, 'the switch to be saved');
    const saved = (await page.calls('save_preferences')).at(-1);
    expect(saved?.preferences).toMatchObject({ writing_style: 'own', writing_instructions: 'Start with <b>the ticket</b>.', follow_pull_request_template: false });
    expect(await page.eval<string>(`document.querySelector('#settings-writing-instructions').value`)).toBe('Start with <b>the ticket</b>.');
    expect(await page.eval<number>(`document.querySelector('#settings-writing-instructions').maxLength`)).toBe(2000);
    expect(await page.clipped('#settings-git')).toEqual([]);
});

test('how pull requests merge is picked in Settings, and a project can pick its own', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="git"]');
    expect(await page.text('[data-dropdown="merge_method"]'), 'as before unless changed').toBe('Automatic');
    await page.click('[data-dropdown="merge_method"]');
    await page.click('.dropdown.open [data-pref="merge_method"][data-value="squash"]');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').at(-1)?.args.preferences.merge_method === 'squash'`, 'the way to merge to be saved');
    expect(await page.text('#settings-git')).toContain('If GitHub refuses, Vixen stops and tells you.');

    await openTask(page, 'ready');
    await page.click('[data-action="project-settings"]');
    await page.waitFor(`!!document.querySelector('#ps-merge')`, 'the project settings to open');
    await page.click('[data-ps-section="git"]');
    expect(await page.text('#ps-merge-label')).toBe('As in Settings');
    await page.pick('ps-merge', 'rebase');
    expect(await page.text('#ps-merge-label')).toBe('Rebase');
    expect(await page.clipped('#dialog')).toEqual([]);
    await page.clickText('#dialog button', 'Save');
    await page.waitFor(`window.vixenFake.callsOf('save_project_settings').length === 1`, 'the project settings to be saved');
    expect((await page.calls('save_project_settings'))[0]?.settings).toMatchObject({ merge_method: 'rebase', check_tries: 3 });
});

test('a project picks what its own agents start with, and the new-task box shows it', async () => {
    const page = await open({
        kinds: [kind({ id: 'claude_code', name: 'Claude Code', auth: 'none', api: 'claude_code', builtin: true })],
        providers: [
            provider({
                id: 'claude_code',
                kind: 'claude_code',
                name: 'Claude Code',
                key_hint: '',
                models: ['opus', 'sonnet'],
                available: [model('opus', 'Opus'), model('sonnet', 'Sonnet')],
            }),
        ],
        preferences: { provider: 'claude_code', model: 'sonnet' },
    });
    await openTask(page, 'ready');
    await page.click('[data-action="project-settings"]');
    await page.waitFor(`!!document.querySelector('#ps-model')`, 'the project settings to open');
    const shown = async (section: string, ids: string[]) => {
        await page.click(`[data-ps-section="${section}"]`);
        for (const id of ids) expect(await page.text(`#${id}-label`), id).toBe('As in Settings');
    };
    await shown('permissions', ['ps-permission']);
    await shown('git', ['ps-prefix-from']);
    await shown('agents', ['ps-model', 'ps-effort', 'ps-budget']);
    expect(await page.eval(`document.querySelector('#ps-prefix').hidden`)).toBe(true);
    await page.pick('ps-model', 'claude_code|opus');
    await page.pick('ps-effort', 'low');
    await page.pick('ps-budget', '');
    await page.click('[data-ps-section="permissions"]');
    await page.pick('ps-permission', 'plan');
    await page.click('[data-ps-section="git"]');
    await page.pick('ps-prefix-from', 'own');
    expect(await page.eval(`document.activeElement.id`), 'the prefix is typed right away').toBe('ps-prefix');
    await page.eval(`document.querySelector('#ps-prefix').value = 'shop/'; document.querySelector('#ps-instructions').value = 'Use pnpm.'`);
    expect(await page.clipped('#dialog')).toEqual([]);
    await page.clickText('#dialog button', 'Save');
    await page.waitFor(`window.vixenFake.callsOf('save_project_settings').length === 1`, 'the project settings to be saved');
    expect((await page.calls('save_project_settings'))[0]?.settings).toMatchObject({
        defaults: {
            model: { provider: 'claude_code', model: 'opus' },
            effort: 'low',
            permission_mode: 'plan',
            agent_budget: '',
            instructions: 'Use pnpm.',
            branch_prefix: 'shop/',
        },
    });
    await page.click('[data-action="new-task"]');
    await page.waitFor(`!!document.querySelector('#new-agent-input')`, 'the new-task box');
    await page.waitFor(`document.querySelector('#permission-slot').innerText.includes('Plan')`, 'the project’s mode to show');
    expect(await page.text('#model-slot')).toContain('Opus');
    expect(await page.text('#model-slot')).toContain('Low');
});

test('the branch prefix is saved once git takes it, and one it refuses stays to correct', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="git"]');
    expect(await page.eval<string>(`document.querySelector('#branch-prefix').value`)).toBe('vixen/');
    expect(await page.text('#settings-branches')).toContain('vixen/fix-login');

    const type = async (prefix: string) => {
        await page.eval(`document.querySelector('#branch-prefix').select()`);
        await page.type(prefix);
        await page.press('Enter');
    };
    await type('my team/');
    await page.waitFor(`document.querySelector('.toast.error')?.innerText.includes('branch prefix')`, 'the reason it was refused');
    await page.eval(`document.querySelectorAll('.toast.error').forEach((toast) => toast.remove())`);
    expect(await page.eval<string>(`document.querySelector('#branch-prefix').value`), 'to correct').toBe('my team/');
    expect(await page.text('#settings-branches'), 'nothing changed').toContain('vixen/fix-login');

    await type('ann/');
    await page.waitFor(`document.querySelector('#settings-branches').innerText.includes('ann/fix-login')`, 'the new prefix to be saved');
    expect((await page.calls('save_preferences')).at(-1)?.preferences).toMatchObject({ branch_prefix: 'ann/' });
    await page.eval(`document.querySelector('#branch-prefix').value = ''`);
    await page.click('#branch-prefix-form button');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').at(-1)?.args.preferences.branch_prefix === ''`, 'no prefix to be saved');
    expect(await page.clipped('#settings-branches')).toEqual([]);
});

test('runtime context is off until turned on in Settings', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="agents"]');
    expect(await page.eval(`document.querySelector('[data-toggle-pref="runtime_context"]').getAttribute('aria-checked')`)).toBe('false');
    await page.click('[data-toggle-pref="runtime_context"]');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').some((call) => call.args.preferences.runtime_context === true)`, 'runtime context to be turned on');
});

test('HTTPS addresses are switched on, trusted and removed in Settings, and the task shows where its app is', async () => {
    const page = await open();
    const section = (text: string) =>
        page.waitFor(`document.querySelector('#settings-local-https').textContent.includes(${JSON.stringify(text)})`, `the addresses to say “${text}”`);
    const applyPort = async (port: string) => {
        await page.eval(`document.querySelector('#https-port').select()`);
        await page.type(port);
        await page.press('Enter');
    };
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="apps"]');
    expect(await page.eval(`document.querySelector('[data-https-switch]').getAttribute('aria-checked')`)).toBe('false');
    expect(await page.eval(`document.querySelector('[data-https-trust]')`)).toBeNull();

    await page.click('[data-https-switch]');
    await section('Not in use yet');
    expect((await page.calls('set_local_https')).at(-1)).toEqual({ on: true, port: 8443, testNames: false, replace: false });
    await page.click('[data-https-trust="true"]');
    await section('In use');
    await section('Remove Trust…');

    // A port another program has is said, and what was typed stays to correct.
    await applyPort('80');
    await page.waitFor(`document.body.textContent.includes('Use a port between 1024 and 65535.')`, 'a port below 1024 to be refused');
    await page.eval(`document.querySelector('.toast.error').remove()`);
    expect(await page.calls('set_local_https')).toHaveLength(1);
    await applyPort('9000');
    await section('Another program already uses port 9000');
    await applyPort('9443');
    await section('fix-login.localhost:9443');
    await section('In use');

    await openTask(page, 'ready');
    const appRow = (text: string) =>
        page.waitFor(`document.querySelector('[data-panel-menu="app"]')?.textContent.includes(${JSON.stringify(text)})`, `the app's row to say “${text}”`);
    await appRow('add-a-confirmation-page-after-signing-up.localhost');

    // Names under .test: not while another program needs them, and a file one left is replaced only after asking.
    const changed = async (fields: object) => {
        const now = await page.eval<object>(`window.__TAURI__.core.invoke('local_https_status')`);
        await page.emit('local-https-changed', { ...now, ...fields });
    };
    const testNames = `document.querySelector('[data-https-test-names]')`;
    await page.click('.nav-item[data-view="settings"]');
    await changed({ test_problem: 'Herd is installed and needs .test addresses itself.' });
    await section('Herd is installed');
    expect(await page.eval(`${testNames}.disabled`)).toBe(true);
    await changed({ replaces_names: true });
    await page.waitFor(`!${testNames}.disabled`, 'them to be offered');
    const asked = (await page.calls('set_local_https')).length;
    await page.click('[data-https-test-names]');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'to be asked first');
    await page.press('Escape');
    await page.click('[data-https-test-names]');
    await page.click('#dialog-actions .button-primary');
    await section('https://fix-login.test');
    expect((await page.calls('set_local_https')).slice(asked)).toEqual([{ on: true, port: 9443, testNames: true, replace: true }]);
    expect(await page.eval(`document.querySelector('#https-port')`)).toBeNull();
    await openTask(page, 'ready');
    await appRow('add-a-confirmation-page-after-signing-up.test');
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-https-test-names]');
    await section('fix-login.localhost:9443');
    await changed({ names_left: true });
    await page.click('[data-https-names-remove]');
    await page.waitFor(`!document.querySelector('[data-https-names-remove]')`, 'the rest to be removed');
    await openTask(page, 'ready');
    await appRow('add-a-confirmation-page-after-signing-up.localhost');
    const running = await page.eval<object>(`window.__TAURI__.core.invoke('list_agents').then((agents) => agents.find((agent) => agent.id === 'ready'))`);
    await page.emit('agent-changed', { ...running, dev_server: true, app_needs_restart: true });
    await appRow('Needs a restart');
    await page.click('[data-panel-menu="app"]');
    await page.waitFor(`document.body.textContent.includes('Restart in Your Browser')`, 'the menu to offer it');
    await page.press('Escape');

    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-https-switch]');
    await page.waitFor(`!document.querySelector('[data-https-trust]') && !document.querySelector('#https-port')`, 'only the switch to be left');
    await openTask(page, 'ready');
    await appRow(':8101');
});

test('the subagent model and clearing leftover folders can be changed in Settings', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="agents"]');
    await page.click('[data-dropdown="subagent_model"]');
    await page.click('.dropdown.open [data-pref="subagent_model"][data-value="same"]');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').some((call) => call.args.preferences.subagent_model === 'same')`, 'the subagent model to be saved');

    await page.click('[data-section="storage"]');
    await page.click('[data-toggle-pref="clear_leftover_folders"]');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').some((call) => call.args.preferences.clear_leftover_folders === false)`, 'clearing to be turned off');
});

test('reviewers get a model of their own in Settings, and go back to the task’s', async () => {
    const page = await open({
        kinds: [kind({ id: 'claude_code', name: 'Claude Code', auth: 'none', api: 'claude_code', builtin: true })],
        providers: [
            provider({
                id: 'claude_code',
                kind: 'claude_code',
                name: 'Claude Code',
                models: ['opus'],
                available: [{ id: 'opus', name: 'Opus', custom: false }],
            }),
        ],
    });
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="agents"]');
    expect(await page.text('[data-dropdown-reviewer]')).toContain('Same as the task');
    await page.click('[data-dropdown-reviewer]');
    await page.click('.dropdown.open [data-reviewer-choice="claude_code|opus"]');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').some((call) => call.args.preferences.reviewer?.model === 'opus')`, 'the reviewer model to be saved');
    await page.waitFor(`document.querySelector('[data-dropdown-reviewer]').innerText.includes('Opus')`, 'the pick to show');
    await page.click('[data-dropdown-reviewer]');
    await page.click('.dropdown.open [data-reviewer-choice=""]');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').at(-1).args.preferences.reviewer === null`, 'the task’s model again');
});

test('a schedule is made in Settings, switched off, run at once and removed', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="schedules"]');
    expect(await page.text('.settings-content'), 'schedules have their own section').not.toContain('Your instructions');
    await page.click('[data-schedule-new]');
    await page.waitFor(`!!document.querySelector('#sch-name')`, 'the schedule dialog');
    expect(await page.eval<number>(`document.querySelectorAll('#dialog .select-menu').length`), 'the app’s own dropdowns, not macOS menus').toBe(3);
    expect(await page.visible('#sch-weekday-field'), 'no day to pick for a daily one').toBe(false);
    await page.eval(`(() => {
        document.querySelector('#sch-name').value = 'Weekly tidy';
        document.querySelector('#sch-prompt').value = 'Update the dependencies and fix what breaks.';
        document.querySelector('#sch-time').value = '17:30';
    })()`);

    // Open, the whole menu shows over the dialog, marking the pick; a click elsewhere closes it.
    await page.openMenu('sch-repeat');
    expect(await page.menuOffset(), 'the menu opens right at its button').toEqual({ left: 0, gap: 4 });
    expect(await page.eval<string>(`document.querySelector('#sch-repeat ~ [data-select-toggle]').getAttribute('aria-expanded')`)).toBe('true');
    expect(await page.eval<string>(`document.querySelector('.select-menu.open [aria-selected="true"]').innerText.trim()`)).toBe('Every day');
    for (const repeat of ['hourly', 'weekly']) expect(await page.onTop(`.select-menu.open [data-select-value="${repeat}"]`), `${repeat} isn’t cut off`).toBe(true);
    await page.click('#sch-name');
    await page.waitFor(`!document.querySelector('.select-menu.open')`, 'a click elsewhere to close the menu');
    expect(await page.eval<string>(`document.querySelector('#sch-repeat').value`), 'closing picks nothing').toBe('daily');

    await page.pick('sch-repeat', 'weekly');
    expect(await page.visible('#sch-weekday-field'), 'a weekly one picks its day').toBe(true);

    // The keys: an arrow opens it on the day picked, Enter picks and Escape closes, leaving the dialog open.
    await page.eval(`document.querySelector('#sch-weekday ~ [data-select-toggle]').focus()`);
    await page.press('ArrowDown');
    await page.waitFor(`document.activeElement?.dataset.selectValue === '1'`, 'the menu to open on Monday');
    for (let day = 0; day < 4; day++) await page.press('ArrowDown');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('#sch-weekday').value === '5'`, 'Enter to pick Friday');
    expect(await page.text('#sch-weekday-label')).toBe('Friday');
    expect(await page.eval<boolean>(`document.querySelector('#dialog').hidden`), 'Enter in the menu doesn’t save the dialog').toBe(false);
    await page.press('ArrowUp');
    await page.waitFor(`!!document.querySelector('.select-menu.open')`, 'an arrow to open the menu again');
    await page.press('Escape');
    await page.waitFor(`!document.querySelector('.select-menu.open')`, 'Escape to close the menu');
    expect(await page.eval<boolean>(`document.querySelector('#dialog').hidden`), 'Escape closes only the menu').toBe(false);
    expect(await page.eval<string>(`document.activeElement?.closest('.select-menu')?.querySelector('input')?.id ?? ''`), 'the focus goes back to its button').toBe('sch-weekday');
    expect(await page.clipped('#dialog')).toEqual([]);
    expect(await page.eval<boolean>(`document.querySelector('#sch-overlap').checked`), 'runs don’t overlap unless asked').toBe(false);
    await page.click('#sch-overlap');
    await page.clickText('#dialog button', 'Add Schedule');
    await page.waitFor(`document.querySelector('#settings-schedules')?.innerText.includes('Weekly tidy')`, 'the schedule to show');
    const [saved] = await page.calls('save_schedule');
    expect(saved.schedule).toMatchObject({ id: '', name: 'Weekly tidy', project_id: 'shop', repeat: 'weekly', weekday: 5, time: '17:30', on: true, overlap: true });
    expect(await page.text('#settings-schedules')).toContain('Every Friday at 17:30 · shop · next');

    await page.click('[data-schedule-toggle="schedule-1"]');
    await page.waitFor(`document.querySelector('#settings-schedules')?.innerText.includes('· off')`, 'the schedule to be off');
    await page.eval(`window.vixenFake.hold('run_schedule_now')`);
    await page.click('[data-schedule-run="schedule-1"]');
    await page.waitFor(`window.vixenFake.callsOf('run_schedule_now').length === 1`, 'it to run now');
    expect(await page.eval<boolean>(`document.querySelector('[data-schedule-run="schedule-1"]').disabled`), 'no second press while it starts').toBe(true);
    await page.eval(`document.querySelector('[data-schedule-run="schedule-1"]').click()`);
    await page.eval(`window.vixenFake.release('run_schedule_now')`);
    await page.waitFor(`document.querySelector('.toast')?.innerText.includes('Started “Weekly tidy”')`, 'a toast to name the task');
    expect(await page.calls('run_schedule_now'), 'one task started').toHaveLength(1);
    await page.waitFor(`!document.querySelector('.toast')`, 'the toast to go');

    await page.click('[data-schedule-edit="schedule-1"]');
    await page.waitFor(`document.querySelector('#sch-name')?.value === 'Weekly tidy'`, 'the dialog to open on it');
    await page.clickText('#dialog button', 'Remove');
    await page.waitFor(`!document.querySelector('#settings-schedules')?.innerText.includes('Weekly tidy')`, 'the schedule to go');
});

test('a trigger is made in Settings with the fields its kind needs, switched off and removed', async () => {
    const page = await open({}, { width: 1100, height: 900 });
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="schedules"]');
    expect(await page.text('.settings-nav-item.active')).toBe('Automations');
    await page.click('[data-trigger-new]');
    await page.waitFor(`!!document.querySelector('#trg-name')`, 'the trigger dialog');
    expect([await page.visible('#trg-label-field'), await page.visible('#trg-sentry-field'), await page.visible('#trg-outsiders-field')]).toEqual([true, false, true]);
    expect(await page.clipped('#dialog')).toEqual([]);
    expect(await page.eval<boolean>(CHECKBOXES_IN_ACCENT), 'checkboxes in Vixen’s purple').toBe(true);
    const limit = () => page.eval<string>(`document.querySelector('#trg-limit').value`);
    await page.click('[data-number-step="1"]');
    expect(await limit()).toBe('6');
    for (let press = 0; press < 8; press++) await page.click('[data-number-step="-1"]');
    expect(await limit(), 'never fewer than one a day').toBe('1');
    for (let press = 0; press < 4; press++) await page.click('[data-number-step="1"]');
    await page.clickText('#dialog button', 'Add Trigger');
    await page.waitFor(`document.querySelector('.toast.error')?.innerText.includes('Give the trigger a name')`, 'a toast to ask for a name');
    // Seen as expected: the check after each test is for errors nobody expected.
    await page.eval(`document.querySelectorAll('.toast.error').forEach((shown) => shown.remove())`);
    await page.eval(`document.querySelector('#trg-name').value = 'Production errors'`);

    await page.pick('trg-when', 'github_review');
    expect([await page.visible('#trg-label-field'), await page.eval(`document.querySelector('#trg-plan').checked`)], 'a review has no label, and nothing to plan').toEqual([
        false,
        false,
    ]);
    await page.pick('trg-when', 'sentry_error');
    expect([await page.visible('#trg-label-field'), await page.visible('#trg-sentry-field'), await page.visible('#trg-outsiders-field')]).toEqual([false, true, false]);
    expect(await page.eval(`document.querySelector('#trg-prompt').value`)).toBe('Find the cause of this error and fix it.');
    await page.eval(`document.querySelector('#trg-sentry').value = 'acme/shop'`);
    await page.clickText('#dialog button', 'Add Trigger');
    await page.waitFor(`document.querySelector('#settings-triggers')?.innerText.includes('New Sentry errors in acme/shop · shop · nothing started yet')`, 'the trigger to show');
    const [saved] = await page.calls('save_trigger');
    expect(saved.trigger).toMatchObject({
        id: '',
        name: 'Production errors',
        project_id: 'shop',
        when: 'sentry_error',
        sentry_project: 'acme/shop',
        plan_first: true,
        daily_limit: 5,
        on: true,
    });

    // It looked on its own, and the row says what went wrong.
    await page.eval(`window.__TAURI__.core.invoke('list_triggers').then(([trigger]) => { trigger.last_error = 'Sentry <b>refused</b>.'; })`);
    await page.emit('triggers-changed', null);
    await page.waitFor(`document.querySelector('#settings-triggers .error-text')?.innerText.includes('failed: Sentry <b>refused</b>.')`, 'why it failed, as text');

    await page.click('[data-trigger-toggle="trigger-1"]');
    await page.waitFor(`document.querySelector('#settings-triggers')?.innerText.includes('· off')`, 'the trigger to be off');
    await page.click('[data-trigger-edit="trigger-1"]');
    await page.waitFor(`document.querySelector('#trg-sentry')?.value === 'acme/shop'`, 'the dialog to open on it');
    await page.clickText('#dialog button', 'Remove');
    await page.waitFor(`!document.querySelector('#settings-triggers')?.innerText.includes('Production errors')`, 'the trigger to go');
});

test('a trigger for failed CI asks for nothing but a name', async () => {
    const page = await open({}, { width: 1100, height: 900 });
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="schedules"]');
    await page.click('[data-trigger-new]');
    await page.waitFor(`!!document.querySelector('#trg-name')`, 'the trigger dialog');
    await page.eval(`document.querySelector('#trg-name').value = 'Red builds'`);
    await page.pick('trg-when', 'failed_ci');
    expect([await page.visible('#trg-label-field'), await page.visible('#trg-sentry-field'), await page.visible('#trg-outsiders-field')]).toEqual([false, false, false]);
    expect(await page.eval(`document.querySelector('#trg-prompt').value`)).toBe('Find out why this workflow fails and fix it.');
    await page.clickText('#dialog button', 'Add Trigger');
    await page.waitFor(`document.querySelector('#settings-triggers')?.innerText.includes('CI failures on the base branch · shop · nothing started yet')`, 'the trigger to show');
    expect((await page.calls('save_trigger'))[0].trigger).toMatchObject({ when: 'failed_ci', plan_first: true, on: true });
});

test('a trigger for Dependabot alerts starts at the severity picked, and opens on it again', async () => {
    const page = await open({}, { width: 1100, height: 900 });
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="schedules"]');
    await page.click('[data-trigger-new]');
    await page.waitFor(`!!document.querySelector('#trg-name')`, 'the trigger dialog');
    expect(await page.visible('#trg-severity-field')).toBe(false);
    await page.eval(`document.querySelector('#trg-name').value = 'Unsafe packages'`);
    await page.pick('trg-when', 'dependabot_alert');
    expect([await page.visible('#trg-severity-field'), await page.visible('#trg-label-field'), await page.visible('#trg-outsiders-field')]).toEqual([true, false, false]);
    expect(await page.clipped('#dialog')).toEqual([]);
    expect(await page.eval(`document.querySelector('#trg-severity').value`)).toBe('high');
    await page.pick('trg-severity', 'medium');
    await page.clickText('#dialog button', 'Add Trigger');
    await page.waitFor(`document.querySelector('#settings-triggers')?.innerText.includes('Dependabot alerts rated medium or worse · shop')`, 'the trigger to show');
    expect((await page.calls('save_trigger'))[0].trigger).toMatchObject({ when: 'dependabot_alert', severity: 'medium', plan_first: true });
    await page.click('[data-trigger-edit="trigger-1"]');
    await page.waitFor(`document.querySelector('#trg-severity')?.value === 'medium'`, 'the dialog to open on it');
});

test('a trigger for failed webhooks can narrow them to a path, and keeps it when edited', async () => {
    const page = await open({}, { width: 1100, height: 900 });
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="schedules"]');
    await page.click('[data-trigger-new]');
    await page.waitFor(`!!document.querySelector('#trg-name')`, 'the trigger dialog');
    expect([await page.visible('#trg-path-field'), await page.text('#trg-note')]).toEqual([false, 'What’s there already starts nothing. Vixen looks every two minutes.']);
    await page.eval(`document.querySelector('#trg-name').value = 'Broken webhooks'`);
    await page.pick('trg-when', 'failed_webhook');
    expect([await page.visible('#trg-path-field'), await page.visible('#trg-severity-field'), await page.visible('#trg-label-field')]).toEqual([true, false, false]);
    expect(await page.text('#trg-note')).toBe('Counts answers of 500 and up, and no answer.');
    expect(await page.clipped('#dialog')).toEqual([]);
    await page.eval(`document.querySelector('#trg-path').value = ' /webhooks/<b>stripe</b> '`);
    await page.clickText('#dialog button', 'Add Trigger');
    await page.waitFor(`document.querySelector('#settings-triggers')?.innerText.includes('Failed webhooks to /webhooks/<b>stripe</b> · shop')`, 'the trigger to show, as text');
    expect((await page.calls('save_trigger'))[0].trigger).toMatchObject({ when: 'failed_webhook', webhook_path: '/webhooks/<b>stripe</b>', plan_first: true });
    await page.click('[data-trigger-edit="trigger-1"]');
    await page.waitFor(`document.querySelector('#trg-path')?.value === '/webhooks/<b>stripe</b>'`, 'the dialog to open on it');
});

test('a schedule whose project was removed is only saved once another project is picked', async () => {
    const orphan = {
        id: 'schedule-1',
        name: 'Nightly tidy',
        project_id: 'gone',
        prompt: 'Tidy up.',
        repeat: 'daily' as const,
        time: '09:00',
        weekday: 1,
        on: true,
        overlap: false,
        created_at: '2026-12-18T10:00:00+01:00',
        next_run: '2026-12-19T09:00:00+01:00',
        last_run: null,
        last_error: null,
        last_agent: null,
        last_skipped: null,
    };
    const page = await open({ schedules: [orphan] });
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="schedules"]');
    await page.click('[data-schedule-edit="schedule-1"]');
    await page.waitFor(`document.querySelector('#sch-name')?.value === 'Nightly tidy'`, 'the dialog to open on it');
    expect(await page.text('#sch-project-label')).toBe('Project removed');
    expect(await page.eval<string>(`document.querySelector('#sch-project').value`), 'it keeps the removed project’s id').toBe('gone');

    await page.clickText('#dialog button', 'Save');
    await page.waitFor(`document.querySelector('.toast.error')?.innerText.includes('Pick a project for the schedule.')`, 'a toast to ask for a project');
    await page.waitFor(`document.querySelector('#sch-name')?.value === 'Nightly tidy'`, 'the dialog to open again');
    expect(await page.calls('save_schedule')).toEqual([]);

    await page.openMenu('sch-project');
    expect(await page.eval<boolean>(`document.querySelector('.select-menu.open [data-select-value="gone"]').disabled`), 'the removed project can’t be picked again').toBe(true);
    await page.press('Escape');
    await page.pick('sch-project', 'shop');
    await page.clickText('#dialog button', 'Save');
    await page.waitFor(`window.vixenFake.callsOf('save_schedule').length === 1`, 'it to save');
    const [saved] = await page.calls('save_schedule');
    expect(saved.schedule).toMatchObject({ id: 'schedule-1', project_id: 'shop' });
    // Seen as expected: the check after each test is for errors nobody expected.
    await page.eval(`document.querySelectorAll('.toast.error').forEach((shown) => shown.remove())`);
});

test('a schedule that is off keeps its removed project when it is changed and saved', async () => {
    const orphan = {
        id: 'schedule-1',
        name: 'Nightly tidy',
        project_id: 'gone',
        prompt: 'Tidy up.',
        repeat: 'daily' as const,
        time: '09:00',
        weekday: 1,
        on: false,
        overlap: false,
        created_at: '2026-12-18T10:00:00+01:00',
        next_run: null,
        last_run: null,
        last_error: null,
        last_agent: null,
        last_skipped: null,
    };
    const page = await open({ schedules: [orphan] });
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="schedules"]');
    await page.click('[data-schedule-edit="schedule-1"]');
    await page.waitFor(`document.querySelector('#sch-name')?.value === 'Nightly tidy'`, 'the dialog to open on it');
    await page.eval(`document.querySelector('#sch-name').value = 'Weekly tidy'`);
    await page.clickText('#dialog button', 'Save');
    await page.waitFor(`window.vixenFake.callsOf('save_schedule').length === 1`, 'it to save');
    const [saved] = await page.calls('save_schedule');
    expect(saved.schedule).toMatchObject({ id: 'schedule-1', name: 'Weekly tidy', project_id: 'gone', on: false });
});

test('a schedule’s time is typed as people write it, stepped with the arrows or picked, and every hour asks only for minutes', async () => {
    const page = await open({}, { width: 1000, height: 700 });
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="schedules"]');
    await page.click('[data-schedule-new]');
    await page.waitFor(`!!document.querySelector('#sch-time')`, 'the schedule dialog');
    const time = () => page.eval<string>(`document.querySelector('#sch-time').value`);
    const preview = () => page.text('#sch-preview');
    const isOpen = () => page.visible('.time-menu');

    await page.click('#sch-time');
    await page.waitFor(`getComputedStyle(document.querySelector('.time-menu')).visibility === 'visible'`, 'the menu in its place');
    for (const option of ['hour="00"', 'hour="23"', 'minute="00"', 'minute="55"']) expect(await page.onTop(`[data-time-${option}]`), option).toBe(true);
    expect(await page.eval(`[...document.querySelectorAll('.time-option.selected')].map((option) => option.innerText)`)).toEqual(['09', '00']);
    await page.click('[data-time-hour="17"]');
    expect([await time(), await isOpen()], 'the minute is still to pick').toEqual(['17:00', true]);
    await page.click('[data-time-minute="45"]');
    expect([await time(), await isOpen(), await preview()]).toEqual(['17:45', false, 'Every day at 17:45, while Vixen is open.']);

    await page.eval(`document.querySelector('#sch-time').select()`);
    await page.type('5:07 pm');
    expect(await preview(), 'said while it is typed').toBe('Every day at 17:07, while Vixen is open.');
    await page.click('#sch-name');
    expect(await time(), 'and written as Vixen does').toBe('17:07');

    await page.click('#sch-time');
    await page.eval(`document.querySelector('#sch-time').setSelectionRange(5, 5)`);
    await page.press('ArrowUp');
    expect(await time()).toBe('17:10');
    await page.eval(`document.querySelector('#sch-time').setSelectionRange(0, 0)`);
    await page.press('ArrowDown');
    expect(await time()).toBe('16:10');
    await page.press('Escape');
    expect([await isOpen(), await page.visible('#dialog')], 'Escape closes only the menu').toEqual([false, true]);

    await page.pick('sch-repeat', 'hourly');
    expect([await time(), await preview()]).toEqual([':10', 'Every hour at :10, while Vixen is open.']);
    await page.click('[data-time-toggle]');
    expect([await page.visible('.time-hours'), await page.visible('[data-time-minute="30"]')]).toEqual([false, true]);
    await page.click('[data-time-minute="30"]');
    await page.pick('sch-repeat', 'weekdays');
    expect(await time(), 'the hour comes back').toBe('16:30');
    expect(await page.clipped('#dialog')).toEqual([]);

    await page.eval(
        `(() => { document.querySelector('#sch-name').value = 'Tidy'; document.querySelector('#sch-prompt').value = 'Tidy up.'; document.querySelector('#sch-time').select(); })()`,
    );
    await page.type('later');
    expect(await preview()).toBe('Write a time, such as 09:00 or 5:30 pm.');
    await page.clickText('#dialog button', 'Add Schedule');
    await page.waitFor(`document.querySelector('.toast.error')?.innerText.includes('hours and minutes')`, 'a toast to ask for a time');
    // Seen as expected: the check after each test is for errors nobody expected.
    await page.eval(`document.querySelectorAll('.toast.error').forEach((shown) => shown.remove())`);
    await page.waitFor(`document.querySelector('#sch-time')?.value === 'later'`, 'the dialog again, with what was typed');
    await page.eval(`document.querySelector('#sch-time').select()`);
    await page.type('8');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('save_schedule').length === 1`, 'Enter to save it');
    expect((await page.calls('save_schedule'))[0].schedule).toMatchObject({ repeat: 'weekdays', time: '08:00' });
});

test('a schedule that can’t be saved yet keeps what was typed and asks again', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="schedules"]');
    await page.click('[data-schedule-new]');
    await page.waitFor(`!!document.querySelector('#sch-prompt')`, 'the schedule dialog');
    await page.eval(`document.querySelector('#sch-prompt').value = 'Update the dependencies and fix what breaks.'`);
    await page.clickText('#dialog button', 'Add Schedule');
    await page.waitFor(`document.querySelector('.toast.error')?.innerText.includes('Give the schedule a name')`, 'a toast to ask for a name');
    await page.waitFor(`document.querySelector('#sch-prompt')?.value === 'Update the dependencies and fix what breaks.'`, 'the dialog again, with the prompt');
    expect(await page.calls('save_schedule')).toEqual([]);

    await page.eval(`document.querySelector('#sch-name').value = 'Dependencies'`);
    await page.clickText('#dialog button', 'Add Schedule');
    await page.waitFor(`window.vixenFake.callsOf('save_schedule').length === 1`, 'it to save');
    // Seen as expected: the check after each test is for errors nobody expected.
    await page.eval(`document.querySelectorAll('.toast.error').forEach((shown) => shown.remove())`);
});

test('without projects there is nothing to schedule in', async () => {
    const page = await open({ noProjects: true });
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="schedules"]');
    await page.waitFor(`!!document.querySelector('[data-schedule-new]')`, 'the schedules');
    expect(await page.eval<boolean>(`document.querySelector('[data-schedule-new]').disabled`)).toBe(true);
    expect(await page.text('#settings-schedules')).toContain('Add a project first, to schedule tasks in it.');
});

test('the composer’s + menu makes a schedule from what is typed', async () => {
    const page = await open();
    await page.click('#new-agent-input');
    await page.type('Triage failing tests');
    await page.click('[data-action="composer-more"]');
    await page.clickText('.context-menu button', 'Schedule…');
    await page.waitFor(`document.querySelector('#sch-name')?.value === 'Triage failing tests'`, 'the dialog to take what was typed');
    expect(await page.eval<string>(`document.querySelector('#sch-prompt').value`)).toBe('Triage failing tests');
    await page.clickText('#dialog button', 'Add Schedule');
    await page.waitFor(`document.querySelector('#new-agent-input').value === ''`, 'the composer to empty');
    await page.waitFor(`document.querySelector('.toast')?.innerText.includes('Scheduled every day at 09:00.')`, 'a toast to say when it runs');
    const [saved] = await page.calls('save_schedule');
    expect(saved.schedule).toMatchObject({ name: 'Triage failing tests', project_id: 'shop', repeat: 'daily', time: '09:00' });
});

test('a downloaded update shows a notice in the sidebar that restarts at once while no agent works', async () => {
    const page = await open();
    expect(await page.visible('#update-notice'), 'no notice before an update').toBe(false);
    await page.emit('update-ready', { version: '0.0.3', notes: 'Faster agents.' });
    await page.waitFor(`!document.querySelector('#update-notice').hidden`, 'the update notice');
    expect(await page.text('#update-notice')).toContain('Vixen 0.0.3 is ready');
    expect(await page.eval(`document.querySelector('#update-notice').title`)).toBe('Faster agents.');
    expect(await page.clipped('#task-pane')).toEqual([]);

    await page.clickText('#update-notice button', 'Restart to Update');
    await page.waitFor(`window.vixenFake.callsOf('install_update').length === 1`, 'the update to install');
    expect(await page.visible('#dialog'), 'nothing to warn about').toBe(false);
    expect(await page.text('#update-notice')).toContain('Restarting…');
});

test('restarting to update while agents work asks first, and Cancel keeps them working', async () => {
    const busy = agent({ id: 'busy', project_id: 'shop', title: 'Speed up the cart', status: 'working', running: true, base_commit: 'abc' });
    const asking = agent({ id: 'asking', project_id: 'shop', title: 'Add a sitemap', status: 'needs_you', running: true, base_commit: 'abc' });
    const page = await open({ agents: [busy, asking], update: { ready: { version: '0.0.3', notes: '' } } });
    await page.waitFor(`!document.querySelector('#update-notice').hidden`, 'the update notice');

    await page.clickText('#update-notice button', 'Restart to Update');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'the warning');
    expect(await page.text('#dialog-body')).toBe('2 agents are working. Click Continue after the restart to resume them.');
    await page.clickText('#dialog button', 'Cancel');
    await page.waitFor(`document.querySelector('#dialog').hidden`, 'the warning to close');
    expect(await page.calls('install_update'), 'Cancel restarts nothing').toEqual([]);

    await page.clickText('#update-notice button', 'Restart to Update');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'the warning again');
    await page.clickText('#dialog button', 'Restart to Update');
    await page.waitFor(`window.vixenFake.callsOf('install_update').length === 1`, 'the update to install');
});

test('Settings checks for updates now and can stop checking automatically', async () => {
    const page = await open({ updateFound: '0.0.3' });
    await page.click('.nav-item[data-view="settings"]');
    expect(await page.text('#settings-content')).toContain('Vixen 0.0.0-test');
    await page.clickText('#settings-content button', 'Check Now');
    await page.waitFor(`document.querySelector('#settings-content').textContent.includes('Downloading Vixen 0.0.3…')`, 'the download the check started');
    expect(
        await page.eval(`[...document.querySelectorAll('#settings-content button')].some((button) => button.textContent === 'Downloading…' && button.disabled)`),
        'Check Now waits for the download',
    ).toBe(true);

    await page.emit('update-ready', { version: '0.0.3', notes: '' });
    await page.emit('update-status', { supported: true, current: '0.0.0-test', ready: { version: '0.0.3', notes: '' }, downloading: null });
    await page.waitFor(`document.querySelector('[data-settings-restart]')`, 'Restart to Update in Settings');

    await page.click('[data-toggle-pref="check_for_updates"]');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').length > 0`, 'the setting to be saved');
    const saved = (await page.calls('save_preferences')).at(-1) as { preferences: { check_for_updates: boolean } };
    expect(saved.preferences.check_for_updates).toBe(false);
});

test('Settings shows each coding tool’s version, updates one now, and stops offering it once switched off', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    const content = await page.text('#settings-content');
    expect(content).toContain('Claude Code 2.1.351');
    expect(content).toContain('Installed in a way Vixen can’t update.');
    expect(content, 'only installed tools are listed').not.toContain('Not installed.');
    expect(await page.eval(`document.querySelectorAll('[data-update-tool]').length`), 'Codex can’t be updated by Vixen').toBe(1);

    await page.click('[data-update-tool="claude"]');
    await page.waitFor(`document.querySelector('#settings-content').textContent.includes('Updated to 2.1.400.')`, 'how the update went');
    expect(await page.calls('update_coding_tool')).toEqual([{ program: 'claude' }]);
    expect(await page.text('#settings-content')).toContain('Claude Code 2.1.400');

    await page.emit('coding-tools-changed', [{ name: 'Claude Code', program: 'claude', standing: 'busy', version: '2.1.400', status: '', checked_at: null }]);
    await page.waitFor(`document.querySelector('[data-update-tool="claude"]').disabled`, 'a check that runs in the background to show');

    await page.click('[data-toggle-pref="update_coding_tools"]');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').length > 0`, 'the setting to be saved');
    const saved = (await page.calls('save_preferences')).at(-1) as { preferences: { update_coding_tools: boolean } };
    expect(saved.preferences.update_coding_tools).toBe(false);
    await page.waitFor(`!document.querySelector('[data-update-tool]')`, 'Update Now to go');
});

test('the window still shows mail and services when the mail catcher’s status can’t be read at start', async () => {
    const page = await open({ refuses: { mail_server_status: 'Vixen couldn’t read the mail catcher’s port. Restart Vixen.' } });
    await page.waitFor(`[...document.querySelectorAll('.toast.error')].some((toast) => toast.innerText.includes('Restart Vixen.'))`, 'the problem to be told');
    await page.eval(`document.querySelectorAll('.toast.error').forEach((toast) => toast.remove())`);
    await page.click('.nav-item[data-view="mail"]');
    await page.waitFor(`document.querySelector('.mail-item[data-id="m1"]')`, 'the mail list');
    await openServices(page);
    await page.waitFor(`document.querySelector('[data-service="mysql"]')`, 'the services');
});

test('a caught mail opens with its message and its links', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="mail"]');
    await page.click('.mail-item[data-id="m1"]');
    await page.waitFor(`window.vixenFake.callsOf('get_mail').length > 0`);
    await page.waitFor(`document.querySelector('#view-mail')?.innerText.includes('Confirm your email address')`);
    expect(await page.clipped('#view-mail')).toEqual([]);
});

test('the list says who each mail is for, and the preview’s controls sit on one row, only over the preview', async () => {
    const page = await open({ caught: { mails: 6, webhooks: 0 } }, { width: 1000, height: 700 });
    await page.click('.nav-item[data-view="mail"]');
    await page.click('.mail-item[data-id="m1"]');
    await page.waitFor(`document.querySelector('.preview-frame')`, 'the preview');
    expect(await page.text('.mail-item[data-id="m1"] .mail-item-from')).toBe('Shop to ada@example.com');
    const tops = await page.eval<number[]>(`[...document.querySelectorAll('.preview-controls .segmented')].map((group) => group.getBoundingClientRect().top)`);
    expect(tops, 'colours and width side by side').toHaveLength(2);
    expect(tops[0]).toBe(tops[1]);
    expect(await page.clipped('#view-mail'), 'every tab fits').toEqual([]);
    for (const width of [1000, 1400]) {
        await page.resize(width, 700);
        const lefts = await page.eval<number[]>(
            `['.detail-subject', '.avatar', '.detail-tabs .segmented', '.preview-controls .segmented', '.preview-frame'].map((part) => Math.round(document.querySelector('#mail-detail ' + part).getBoundingClientRect().left))`,
        );
        expect(new Set(lefts).size, `everything starts on one line at ${width} wide: ${lefts.join(', ')}`).toBe(1);
    }
    await page.resize(1000, 700);
    const right = await page.eval<number[]>(`['.detail-tabs .segmented', '.mail-detail'].map((part) => document.querySelector(part).getBoundingClientRect().right)`);
    expect(right[0], 'the tabs stay inside the window').toBeLessThanOrEqual(right[1] ?? 0);
    await page.waitFor(`document.querySelector('#view-mail').getAnimations().length === 0`, 'the view to finish fading in');
    expect(await page.hardToRead('#view-mail .mail-list-pane'), 'the selected mail is easy to read').toEqual([]);

    await page.click('[data-tab="text"]');
    await page.waitFor(`document.querySelector('#detail-body .code-view')`, 'the text');
    expect(await page.visible('.preview-controls')).toBe(false);
    await page.click('[data-tab="html"]');
    await page.waitFor(`document.querySelector('.preview-frame')`, 'the preview again');
});

test('searching mail also finds words only its body says, and says so when nothing does', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="mail"]');
    await page.waitFor(`document.querySelector('.mail-item[data-id="m1"]')`, 'the mail list');
    const search = (text: string) =>
        page.eval(`(() => { const search = document.querySelector('#mail-search'); search.value = ${JSON.stringify(text)}; search.dispatchEvent(new Event('input')); })()`);

    // In the body's link, and nowhere the list shows.
    await search('token=abc');
    await page.waitFor(`document.querySelector('#mail-list')?.innerText.includes('Searching…')`, 'the search to be under way');
    await page.waitFor(`document.querySelector('.mail-item[data-id="m1"]')`, 'the mail to be found by its body');

    await search('nowhere');
    await page.waitFor(`document.querySelector('#mail-list')?.innerText.includes('No mail matches your search')`, 'nothing to be found');
    await search('');
    await page.waitFor(`document.querySelector('.mail-item[data-id="m1"]')`, 'every mail again');
});

test('Enter on a dialog’s focused Cancel cancels, and Enter on its confirming button confirms', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="mail"]');
    await page.waitFor(`document.querySelector('.mail-item[data-id="m1"]')`, 'the mail list');

    await page.click('#clear-mails');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'the dialog');
    await page.eval(`[...document.querySelectorAll('#dialog-actions button')].find((button) => button.textContent === 'Cancel').focus()`);
    await page.press('Enter');
    await page.waitFor(`document.querySelector('#dialog').hidden`, 'the dialog to close');
    expect(await page.calls('clear_mails'), 'Cancel deletes nothing').toEqual([]);

    await page.click('#clear-mails');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'the dialog again');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('clear_mails').length === 1`, 'the mail to be deleted');
});

test('an inbox named after an app’s SMTP username shows as text in the dialog that deletes its mail', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="mail"]');
    await page.waitFor(`document.querySelector('.mail-item[data-id="m1"]')`, 'the mail list');
    const inbox = '<button id="planted">Open</button>';
    await page.emit('mail-received', { ...secondMail, smtp_user: inbox, inbox });
    await page.waitFor(`document.querySelector('.mail-item[data-id="m2"]')`, 'the new mail');
    await page.click('[data-inbox-menu]');
    await page.eval(`[...document.querySelectorAll('[data-inbox]')].find((option) => option.dataset.inbox.includes('planted')).click()`);

    await page.click('#clear-mails');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'the dialog');
    expect(await page.text('#dialog-body')).toContain(inbox);
    expect(await page.eval<boolean>(`!!document.querySelector('#planted')`), 'the name became a button').toBe(false);
});

test('a dialog that opens over another cancels it, so Enter later doesn’t confirm the hidden one', async () => {
    const lead = agent({ id: 'cart', project_id: 'shop', title: 'Speed up the cart', role: 'lead', base_commit: 'abc', status: 'idle' });
    const worker = agent({ id: 'cart-worker', project_id: 'shop', title: 'Cache the prices', role: 'worker', parent_id: 'cart', base_commit: 'abc', status: 'idle' });
    const page = await open({ agents: [lead, worker], transcripts: { cart: [], 'cart-worker': [] } });
    await page.eval(`window.vixenFake.hold('agent_diff')`);
    await openTask(page, 'cart-worker');
    // Merging first asks which files the user sees; Discard is opened while it waits.
    await page.click('[data-panel-menu="finish"]');
    await page.clickText('.context-item', 'Commit and Merge into Lead');
    await page.click('[data-panel-menu="finish"]');
    await page.clickText('.context-item', 'Discard');
    await page.waitFor(`document.querySelector('#dialog-title').textContent.includes('Discard')`, 'the discard dialog');
    await page.eval(`window.vixenFake.release('agent_diff')`);
    await page.waitFor(`document.querySelector('#dialog-title').textContent.includes('merge')`, 'the merge dialog in its place');

    await page.clickText('#dialog-actions button', 'Cancel');
    await page.waitFor(`document.querySelector('#dialog').hidden`, 'the dialog to close');
    // Outside any field, where Enter confirms the dialog that is open.
    await page.click('#agent-body');
    await page.press('Enter');
    // What Enter would confirm is called within a frame or two.
    await sleep(200);
    expect(await page.calls('discard_agent'), 'nothing is discarded').toEqual([]);
    expect(await page.calls('merge_agent'), 'nor merged').toEqual([]);

    await page.click('[data-panel-menu="finish"]');
    await page.clickText('.context-item', 'Discard');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'the discard dialog again');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('discard_agent').length === 1`, 'the next dialog to work as always');
});

/** A mail that arrives while the test runs, above the scenario's own. */
const secondMail = {
    id: 'm2',
    from: 'Shop <hello@shop.test>',
    to: ['ada@example.com'],
    envelope_to: ['ada@example.com'],
    subject: 'Your order has shipped',
    preview: 'It arrives on Tuesday.',
    received_at: new Date().toISOString(),
    size: 1024,
    has_attachments: false,
    read: false,
    smtp_user: null,
    inbox: 'shop',
};

test('j and k step through the mail, and shortcuts held with ⌘ leave the selected mail alone', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="mail"]');
    await page.emit('mail-received', secondMail);
    await page.click('.mail-item[data-id="m1"]');
    await page.waitFor(`window.vixenFake.callsOf('get_mail').length === 1`, 'the mail to open');
    const selected = () => page.eval<string | null>(`document.querySelector('.mail-item.selected')?.dataset.id ?? null`);

    for (const shortcut of ['k', 'j', '/']) {
        await page.press(shortcut, { meta: true });
        await page.press('Escape');
        await page.eval(`document.activeElement?.blur()`);
    }
    await page.press('ArrowUp', { meta: true, alt: true });
    await page.click('.nav-item[data-view="mail"]');
    expect(await selected(), 'the same mail selected').toBe('m1');
    expect(await page.calls('get_mail'), 'no other mail opened').toHaveLength(1);

    await page.press('k');
    await page.waitFor(`document.querySelector('.mail-item.selected')?.dataset.id === 'm2'`, 'k to select the mail above');
    await page.press('j');
    await page.waitFor(`document.querySelector('.mail-item.selected')?.dataset.id === 'm1'`, 'j to select the mail below');
});

test('deleting the last mail shows the .env lines for the stack picked, there and in Settings', async () => {
    const page = await open({}, { width: 1000, height: 700 });
    await page.click('.nav-item[data-view="mail"]');
    await page.click('.mail-item[data-id="m1"]');
    await page.waitFor(`document.querySelector('#delete-mail')`, 'the mail to open');
    await page.click('#delete-mail');
    await page.waitFor(`document.querySelector('#mail-detail .stack-env')`, 'the empty inbox');
    expect(await page.text('#mail-detail .env-lines')).toBe('SMTP_URL=smtp://127.0.0.1:2525');

    const picker = await page.eval<string>(`document.querySelector('#mail-detail .stack-picker > input').id`);
    await page.openMenu(picker);
    await page.click('.select-menu.open [data-select-value="rails"]');
    await page.waitFor(`document.querySelector('#mail-detail .env-lines').innerText.includes('SMTP_ADDRESS=127.0.0.1')`, 'the lines for Rails');
    expect(await page.eval<boolean>(`!!document.activeElement?.closest('#mail-detail .stack-picker')`), 'the picker keeps the keyboard').toBe(true);
    expect(await page.eval<string>(`document.querySelector('#mail-detail [data-copy]').dataset.copy`)).toBe('SMTP_ADDRESS=127.0.0.1\nSMTP_PORT=2525\nSMTP_ENABLE_STARTTLS=false');
    expect(await page.clipped('#mail-detail')).toEqual([]);

    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="mail"]');
    await page.waitFor(`document.querySelector('#settings-mail .env-lines')?.innerText.includes('SMTP_ADDRESS')`, 'the same stack in Settings');
    expect(await page.clipped('#settings-mail')).toEqual([]);
});

test('Backspace pressed twice while a mail is being deleted deletes it once', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="mail"]');
    await page.click('.mail-item[data-id="m1"]');
    await page.waitFor(`window.vixenFake.callsOf('get_mail').length > 0`, 'the mail to open');
    await page.eval(`window.vixenFake.hold('delete_mail')`);
    await page.press('Backspace');
    await page.press('Backspace');
    await page.eval(`window.vixenFake.release('delete_mail')`);
    await page.waitFor(`!document.querySelector('.mail-item[data-id="m1"]')`, 'the mail to go');
    expect(await page.calls('delete_mail')).toEqual([{ id: 'm1' }]);
});

test('Backspace with ⌘K open over the mail leaves the selected mail alone', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="mail"]');
    await page.click('.mail-item[data-id="m1"]');
    await page.waitFor(`window.vixenFake.callsOf('get_mail').length > 0`, 'the mail to open');
    await page.press('k', { meta: true });
    await page.waitFor(`!document.querySelector('#palette').hidden`, '⌘K to open');
    await page.eval(`document.activeElement?.blur()`);
    for (const key of ['Backspace', 'j']) await page.press(key);
    expect(await page.calls('delete_mail'), 'nothing deleted').toEqual([]);
    expect(await page.eval<string | null>(`document.querySelector('.mail-item.selected')?.dataset.id ?? null`), 'the same mail selected').toBe('m1');
});

test('a link to a place inside a mail scrolls its preview there instead of opening a browser', async () => {
    const page = await open({ mailHtml: '<p><a href="#terms">Read the terms</a></p><div style="height:3000px"></div><h2 id="terms">Terms</h2><p><a href="#">Back to top</a></p>' });
    await page.click('.nav-item[data-view="mail"]');
    await page.click('.mail-item[data-id="m1"]');
    const frame = `document.querySelector('#detail-body iframe')`;
    await page.waitFor(`${frame}?.contentDocument?.querySelector('a[href="#terms"]')`, 'the mail’s preview');
    await page.eval(`${frame}.contentDocument.querySelector('a[href="#terms"]').click()`);
    await page.waitFor(`${frame}.contentWindow.scrollY > 1000`, 'the preview to scroll to the terms');
    await page.eval(`${frame}.contentDocument.querySelector('a[href="#"]').click()`);
    await page.waitFor(`${frame}.contentWindow.scrollY === 0`, 'the preview to scroll back to the top');
    expect(await page.calls('open_url')).toEqual([]);
});

test('the window runs under the app’s content security policy, and a mail still shows its pictures and styles', async () => {
    const dot = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';
    const page = await open({ mailHtml: `<style>.title{color:rgb(200,0,0)}</style><h1 class="title">Sale</h1><img src="${dot}" alt="dot" style="width:20px">` });
    // A script put into the page, as injected HTML would, is refused: only Vixen's own files run.
    const refused = await page.eval<string>(`new Promise((done) => {
        document.addEventListener('securitypolicyviolation', (event) => done(event.effectiveDirective), { once: true });
        const script = document.createElement('script');
        script.textContent = 'window.injected = true';
        document.head.append(script);
    })`);
    expect(refused).toBe('script-src-elem');
    expect(await page.eval<boolean>('window.injected === true')).toBe(false);
    // Chrome logs the refusal as an error, which is what this test wants.
    page.errors.splice(0);

    await page.click('.nav-item[data-view="mail"]');
    await page.click('.mail-item[data-id="m1"]');
    const frame = `document.querySelector('#detail-body iframe')?.contentDocument`;
    await page.waitFor(`${frame}?.querySelector('img')?.naturalWidth > 0`, 'the mail’s picture');
    expect(await page.eval<string>(`getComputedStyle(${frame}.querySelector('.title')).color`)).toBe('rgb(200, 0, 0)');
    expect(await page.eval<string>(`getComputedStyle(${frame}.querySelector('img')).width`)).toBe('20px');
});

test('a button in a mail opens its link in the browser, and the mail’s own scripts never run', async () => {
    const button = '<a href="https://shop.test/verify?token=1&amp;sig=2" target="_blank" style="display:inline-block;padding:12px"><span>Verify</span></a>';
    const scripts = `<script>parent.ranScript = true</script><img src="data:," onerror="parent.ranHandler = true">`;
    const map = '<img src="data:," usemap="#m" width="40" height="40"><map name="m"><area shape="rect" coords="0,0,40,40" href="https://shop.test/area"></map>';
    const page = await open({ mailHtml: `<!DOCTYPE html><html><body>${scripts}${button}${map}</body></html>` });
    await page.click('.nav-item[data-view="mail"]');
    await page.click('.mail-item[data-id="m1"]');
    const frame = `document.querySelector('#detail-body iframe')`;
    await page.waitFor(`${frame}?.contentDocument?.querySelector('a[target] span')`, 'the mail’s preview');
    // WebKit runs no listener in a frame sandboxed without scripts, so the sandbox must allow them for the click to be seen.
    expect(await page.eval<string>(`${frame}.getAttribute('sandbox')`)).toBe('allow-same-origin allow-scripts');

    await page.eval(`${frame}.contentDocument.querySelector('a[target] span').click()`);
    await page.waitFor(`window.vixenFake.callsOf('open_url').length > 0`, 'the link to open');
    expect(await page.calls('open_url')).toEqual([{ url: 'https://shop.test/verify?token=1&sig=2' }]);
    await page.eval(`${frame}.contentDocument.querySelector('area').click()`);
    await page.waitFor(`window.vixenFake.callsOf('open_url').length > 1`, 'the image map’s link to open');
    expect((await page.calls('open_url'))[1]).toEqual({ url: 'https://shop.test/area' });
    expect(await page.eval<string>(`${frame}.contentDocument.URL`), 'the preview stayed on the mail').toBe('about:srcdoc');
    expect(await page.eval<boolean>(`window.ranScript === undefined && window.ranHandler === undefined`), 'no script of the mail ran').toBe(true);
    // Chrome logs each refused script as an error, which is what this test wants.
    page.errors.splice(0);
});

test('a mail’s meta refresh and frames neither reload its preview nor load a page into it', async () => {
    const mailHtml = '<meta http-equiv="refresh" content="0"><meta content="0;url=/" http-equiv="refresh"><iframe src="/"></iframe><p id="here">Hi</p>';
    const page = await open({ mailHtml });
    await page.click('.nav-item[data-view="mail"]');
    await page.click('.mail-item[data-id="m1"]');
    const frame = `document.querySelector('#detail-body iframe')`;
    await page.waitFor(`${frame}?.contentDocument?.getElementById('here')`, 'the mail’s preview');
    await page.eval(`${frame}.contentDocument.getElementById('here').dataset.mark = 'first'`);
    await new Promise((resolve) => setTimeout(resolve, 1500));
    expect(await page.eval<string>(`${frame}.contentDocument.URL`)).toBe('about:srcdoc');
    expect(await page.eval<string>(`${frame}.contentDocument.getElementById('here').dataset.mark`), 'not reloaded').toBe('first');
    expect(
        await page.eval<string>(`${frame}.contentDocument.querySelector('iframe').contentDocument?.querySelector('#app, body > *') ? 'loaded' : 'empty'`),
        'the mail’s own frame loads nothing',
    ).toBe('empty');
    page.errors.splice(0);
});

test('keys pressed in the code map graph leave the mail underneath alone', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="mail"]');
    await page.click('.mail-item[data-id="m1"]');
    await page.waitFor(`window.vixenFake.callsOf('get_mail').length > 0`, 'the mail to open');
    await page.press('k', { meta: true });
    await page.type('code map shop');
    await page.waitFor(`document.querySelector('.palette-item.active')?.innerText.includes('Code map of shop')`, 'the code map in ⌘K');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('#graph-stats')?.innerText === '8 files · 7 imports'`, 'the graph to load');

    await page.click('#graph-canvas');
    for (const key of ['Backspace', 'j', 'ArrowDown']) await page.press(key);
    // With nothing focused, too.
    await page.eval(`document.activeElement?.blur()`);
    for (const key of ['Backspace', 'k']) await page.press(key);
    expect(await page.calls('delete_mail'), 'nothing deleted').toEqual([]);
    expect(await page.eval<string | null>(`document.querySelector('.mail-item.selected')?.dataset.id ?? null`), 'the same mail selected').toBe('m1');
});

test('the Webhooks view switches the tunnel on, gives each app its address, and shows a caught Mollie webhook with the app’s answer', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="webhooks"]');
    await page.waitFor(`document.querySelector('#view-webhooks.active')`, 'the Webhooks view');
    expect(await page.text('#webhook-detail')).toContain('Catch webhooks');
    expect(await page.text('#webhooks-tunnel')).toContain('Off · Cloudflare Tunnel');

    await page.click('#webhooks-switch');
    await page.waitFor(`document.querySelector('#webhook-detail')?.innerText.includes('trycloudflare.com/0e1d2c3b')`, 'the agent’s address');
    expect(await page.calls('switch_webhooks')).toEqual([{ on: true }]);
    expect(await page.text('#webhooks-tunnel')).toContain('On through Cloudflare Tunnel');
    expect(await page.text('#webhook-detail')).toContain('Your checkout');
    expect(await page.text('#webhook-detail')).toContain('/webhooks/mollie');
    expect(await page.visible('#nav-webhooks-on'), 'the sidebar shows the tunnel is on').toBe(true);
    expect(await page.clipped('#view-webhooks'), 'addresses').toEqual([]);

    await page.rightClick('[data-webhook-target="agent:ready"]');
    await page.clickText('.context-menu button', 'New Address');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'the question');
    expect(await page.text('#dialog-body')).toContain('The old address stops working.');
    await page.clickText('#dialog button', 'New Address');
    await page.waitFor(`window.vixenFake.callsOf('renew_webhook_address').length === 1`, 'the new address');
    expect(await page.calls('renew_webhook_address')).toEqual([{ target: 'agent:ready' }]);

    expect(await page.text('[data-webhook-id="w0"]')).toContain('No answer');
    await page.click('[data-webhook-id="w1"]');
    await page.waitFor(`document.querySelector('#webhook-detail')?.innerText.includes('tr_WDqYK6vllg')`, 'the request’s fields');
    expect(await page.text('#webhook-detail')).toContain('Mollie HTTP client');
    await page.click('[data-webhook-tab="response"]');
    expect(await page.text('#webhook-detail')).toContain('Payment tr_WDqYK6vllg is paid.');
    expect(await page.clipped('#view-webhooks'), 'a webhook').toEqual([]);

    await page.click('[data-webhook-replay="w1"]');
    await page.waitFor(`window.vixenFake.callsOf('replay_webhook').length > 0`, 'the replay');
    expect(await page.calls('replay_webhook')).toEqual([{ id: 'w1' }]);
});

test('what is typed in Settings stays while the mail catcher or the tunnel reports a change', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="mail"]');
    await page.click('#relay-form input[name="host"]');
    await page.type('smtp.example.com');
    await page.emit('mail-server-changed', { port: 2525, running: true, error: null });
    expect(await page.eval<string>(`document.querySelector('#relay-form input[name="host"]').value`), 'the server typed').toBe('smtp.example.com');
    expect(await page.eval<boolean>(`document.activeElement === document.querySelector('#relay-form input[name="host"]')`), 'still being typed in').toBe(true);

    await page.click('[data-section="webhooks"]');
    await page.click('[data-tunnel-provider="ngrok"]');
    await page.waitFor(`document.querySelector('#tunnel-form input[name="ngrok_key"]')`, 'ngrok’s fields');
    await page.click('#tunnel-form input[name="ngrok_key"]');
    await page.type('2abcSECRET');
    await page.emit('webhooks-changed', await page.eval(`window.__TAURI__.core.invoke('webhook_status')`));
    expect(await page.eval<string>(`document.querySelector('#tunnel-form input[name="ngrok_key"]').value`), 'the key typed').toBe('2abcSECRET');
});

test('a key typed for ngrok stays while ngrok installs, and leaves its field once saved', async () => {
    const page = await open();
    const key = () => page.eval<string>(`document.querySelector('#tunnel-form input[name="ngrok_key"]').value`);
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="webhooks"]');
    await page.click('[data-tunnel-provider="ngrok"]');
    await page.waitFor(`document.querySelector('[data-install-tunnel="ngrok"]')`, 'ngrok’s Install button');
    await page.click('#tunnel-form input[name="ngrok_key"]');
    await page.type('2abcSECRET');
    await page.eval(`window.vixenFake.hold('install_tunnel')`);
    await page.click('[data-install-tunnel="ngrok"]');
    await page.waitFor(`window.vixenFake.callsOf('install_tunnel').length === 1`, 'the install');
    expect(await key(), 'while it installs').toBe('2abcSECRET');
    await page.eval(`window.vixenFake.release('install_tunnel')`);
    await page.waitFor(`document.querySelector('.toast')`, 'the install to end');
    expect(await key(), 'once installed').toBe('2abcSECRET');
    await page.click('#tunnel-form button[type="submit"]');
    await page.waitFor(`document.querySelector('#tunnel-form input[name="ngrok_key"]').value === ''`, 'the saved key to leave its field');
});

test('a project’s own app is switched on, opens at its address, shows its log and is switched off', async () => {
    const page = await open();
    await openApps(page);
    expect(await page.eval<boolean>(`document.querySelector('[data-app-open="shop"]').disabled`), 'nothing to open yet').toBe(true);

    await pickFromMenu(page, '[data-app-menu="shop"]', 'Change Port 6100…');
    await page.waitFor(`document.querySelector('.dialog input')`, 'the port to change');
    await page.eval(`document.querySelector('.dialog input').select()`);
    await page.type('6200');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('set_project_app_port').length === 1`, 'the new port');
    expect(await page.calls('set_project_app_port')).toEqual([{ id: 'shop', port: 6200 }]);

    await page.click('[data-app-toggle="shop"]');
    await page.waitFor(`document.querySelector('[data-row="app:shop"]')?.innerText.includes('Running')`, 'it to run');
    expect(await page.text('[data-app-open="shop"]')).toBe('shop.test');
    await page.click('[data-app-open="shop"]');
    expect(await page.calls('open_url')).toEqual([{ url: 'https://shop.test' }]);
    expect(await page.clipped('#settings-project-apps')).toEqual([]);

    await pickFromMenu(page, '[data-app-menu="shop"]', 'Restart');
    await page.waitFor(`window.vixenFake.callsOf('start_project_app').length === 2`, 'it to start again');
    await pickFromMenu(page, '[data-app-menu="shop"]', 'Show Log');
    await page.waitFor(`document.querySelector('#log-drawer.open')?.innerText.includes('ready on 6100')`, 'its log');
    await page.emit('dev-server-log', { agent_id: 'project:shop', line: 'GET /cart' });
    expect(await page.text('#log-output')).toContain('GET /cart');
    await page.press('Escape');
    await page.waitFor(`document.querySelector('#log-drawer').getAnimations().length === 0`, 'the drawer to slide out');
    await page.click('[data-app-toggle="shop"]');
    await page.waitFor(`document.querySelector('[data-row="app:shop"]')?.innerText.includes('Stopped')`, 'it to stop');
});

test('a project’s app that can’t run says why, and where to set its command', async () => {
    const page = await open({ app: { on: true, error: 'The app stopped by itself. Its log says why.' } });
    await openApps(page);
    await page.waitFor(`document.querySelector('[data-row="app:shop"] .app-error')`, 'why it stopped');
    expect(await page.text('[data-row="app:shop"]')).toContain('Its log says why.');
    expect(await page.eval<string>(`document.querySelector('[data-app-toggle="shop"]').getAttribute('aria-checked')`), 'it’s still on').toBe('true');
    await pickFromMenu(page, '[data-app-menu="shop"]', 'Restart');
    await page.waitFor(`document.querySelector('[data-row="app:shop"]')?.innerText.includes('Running')`, 'it to run again');
    await page.close();

    const without = await open({ app: { command: null, port: null, url: null } });
    await openApps(without);
    await without.click('[data-app-command="shop"]');
    await without.waitFor(`document.querySelector('#ps-section-app') && !document.querySelector('#ps-section-app').hidden`, 'the app’s settings');
});

test('the Requests view switches recording on, then shows what an app did and what stands out', async () => {
    const page = await open({ requests: true });
    await page.press('5', { meta: true });
    await page.waitFor(`document.querySelector('#view-requests.active [data-requests-on]')`, 'the switch');
    await page.click('[data-requests-on]');
    await page.waitFor(`!document.querySelector('[data-requests-on]')`, 'recording to be on');
    expect((await page.calls('save_preferences')).at(-1)?.preferences).toMatchObject({ runtime_context: true });

    await page.waitFor(`document.querySelectorAll('[data-request-id]').length === 3`, 'the requests');
    expect(await page.text('[data-request-id="r2"]')).toContain('Repeats 4×');
    expect(await page.text('[data-request-id="r2"]')).toContain('1 slow');
    expect(await page.text('[data-request-id="r2"]'), 'whose app it was').toContain('Add a confirmation page');
    await page.click('[data-requests-show="problems"]');
    expect(await page.eval<string[]>(`[...document.querySelectorAll('[data-request-id]')].map((item) => item.dataset.requestId)`)).toEqual(['r3', 'r2']);

    await page.click('[data-request-id="r2"]');
    await page.waitFor(`document.querySelector('#request-repeated')`, 'the repeated query');
    expect(await page.text('#request-repeated')).toContain('users.id = ?');
    expect(await page.text('#request-queries')).toContain('Slow');
    expect(await page.eval<number>(`document.querySelectorAll('#request-queries .request-row').length`)).toBe(5);
    expect(await page.clipped('#view-requests'), 'queries').toEqual([]);

    await page.press('ArrowUp');
    await page.waitFor(`document.querySelector('#request-detail h2')?.innerText.includes('/checkout')`, 'the one above');
    for (const [part, text] of [
        ['logs', '"order": 42'],
        ['dumps', 'src/Checkout.php:31'],
        ['jobs', 'Connection refused'],
        ['http', 'Timed out'],
    ]) {
        await page.click(`[data-request-part="${part}"]`);
        expect(await page.text('#request-detail .detail-body'), part).toContain(text);
    }
    expect(await page.text('#request-detail')).toContain('2 more entries were left out');
    await page.resize(1000, 700);
    expect(await page.clipped('#view-requests'), 'a narrow window').toEqual([]);

    await page.click('[data-request-task="ready"]');
    await page.waitFor(`document.querySelector('#view-agents.active')`, 'its task');
});

test('a request being read stays open as newer ones come in, until its task’s are gone', async () => {
    const page = await open({ requests: true, preferences: { runtime_context: true } });
    await page.click('.nav-item[data-view="requests"]');
    await page.waitFor(`document.querySelector('[data-request-id="r1"]')`, 'the requests');
    await page.click('[data-request-id="r1"]');
    await page.waitFor(`document.querySelector('#request-detail h2')?.innerText.includes('/about')`, 'the request');
    const before = (await page.calls('list_requests')).length;
    for (let index = 0; index < 20; index++) await page.emit('requests-changed', null);
    await page.waitFor(`window.vixenFake.callsOf('list_requests').length > ${before}`, 'the list to be read again');
    expect((await page.calls('list_requests')).length - before, 'a burst is read a few times, not twenty').toBeLessThan(6);
    expect(await page.text('#request-detail h2')).toContain('/about');

    await page.click('#requests-clear');
    await page.click('.dialog .button-danger');
    await page.waitFor(`document.querySelector('#request-detail')?.innerText.includes('No requests yet')`, 'nothing to be left');
    expect(await page.calls('clear_requests')).toHaveLength(1);
    expect(await page.text('#request-list')).toBe('No requests yet');
});

test('a webhook its app didn’t answer says why above its tabs, and everything about webhooks fits a narrow window', async () => {
    const page = await open({}, { width: 1000, height: 700 });
    await page.click('.nav-item[data-view="webhooks"]');
    await page.waitFor(`document.querySelector('.webhook-target')`, 'the apps');
    expect(await page.text('.webhook-targets'), 'said once, by the button').not.toContain('Switch');
    await page.click('[data-webhook-switch-on]');
    await page.waitFor(`document.querySelectorAll('.webhook-target-url [data-copy]').length === 2`, 'an address to copy for each app');
    expect(await page.clipped('#view-webhooks .webhooks-bar'), 'the tunnel’s row').toEqual([]);

    await page.click('[data-webhook-id="w0"]');
    await page.waitFor(`document.querySelector('.webhook-unanswered')`, 'why there was no answer');
    expect(await page.text('.webhook-unanswered')).toContain('Start the app, then replay the webhook.');
    await page.click('[data-webhook-tab="response"]');
    expect(await page.text('.webhook-body')).toBe('The app didn’t answer.');

    await page.click('[data-webhook-id="w1"]');
    await page.waitFor(`!document.querySelector('.webhook-unanswered') && document.querySelector('.webhook-facts')`, 'the answered one');
    await page.click('[data-webhook-tab="request"]');
    expect(await page.eval<string>(`document.querySelector('.webhook-part [data-copy]').dataset.copy`), 'the body as it came').toBe('id=tr_WDqYK6vllg');
    expect(await page.clipped('#view-webhooks')).toEqual([]);
    expect(await page.overflowsSideways()).toBe(false);

    const status = await page.eval<object>(`window.__TAURI__.core.invoke('webhook_status')`);
    await page.emit('webhooks-changed', { ...status, state: 'failed', url: null, error: 'Cloudflare gave no address. Try again in a minute.' });
    expect(await page.text('#webhooks-problem')).toContain('Try again in a minute.');
    await page.click('.webhooks-bar [data-webhook-settings]');
    await page.waitFor(`document.querySelector('#view-settings.active #settings-webhooks')`, 'the tunnel’s settings');
});

test('a webhook opened while another is sent again stays open', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="webhooks"]');
    await page.click('[data-webhook-id="w1"]');
    await page.waitFor(`document.querySelector('[data-webhook-replay="w1"]')`, 'the webhook');
    await page.eval(`window.vixenFake.hold('replay_webhook')`);
    await page.click('[data-webhook-replay="w1"]');
    await page.waitFor(`window.vixenFake.callsOf('replay_webhook').length === 1`, 'the replay');
    await page.click('[data-webhook-id="w0"]');
    await page.eval(`window.vixenFake.release('replay_webhook')`);
    await page.waitFor(`document.querySelector('.toast')`, 'the answer');
    expect(await page.visible('[data-webhook-id="w0"].selected')).toBe(true);
    expect((await page.calls('get_webhook')).map((call) => call.id)).not.toContain('w2');
});

test('what is typed in Settings stays when a provider’s models arrive', async () => {
    const page = await open({ providers: [provider({ id: 'router', name: 'OpenRouter' })] });
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="providers"]');
    await page.click('[data-provider-open="router"]');
    await page.eval(`window.vixenFake.hold('refresh_provider_models')`);
    await page.click('[data-refresh-models]');
    await page.waitFor(`window.vixenFake.callsOf('refresh_provider_models').length === 1`, 'the models to be asked for');
    await page.click('[data-section="mail"]');
    await page.click('#relay-form input[name="host"]');
    await page.type('smtp.example.com');
    await page.eval(`window.vixenFake.release('refresh_provider_models')`);
    await page.waitFor(`document.querySelector('.toast')`, 'the models to arrive');
    expect(await page.eval<string>(`document.querySelector('#relay-form input[name="host"]').value`), 'the server typed').toBe('smtp.example.com');
    expect(await page.eval<boolean>(`document.activeElement === document.querySelector('#relay-form input[name="host"]')`), 'still being typed in').toBe(true);
});

test('agent instructions typed just before a setting is switched stay, and are saved with it', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="agents"]');
    await page.click('#settings-instructions');
    await page.type('Run the tests first.');
    await page.click('[data-toggle-pref="keep_awake"]');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').length > 0`, 'the setting to be saved');
    expect(await page.eval<string>(`document.querySelector('#settings-instructions').value`)).toBe('Run the tests first.');
    const saved = (await page.calls('save_preferences')).at(0) as { preferences: { instructions: string; keep_awake: boolean } };
    expect(saved.preferences).toMatchObject({ instructions: 'Run the tests first.', keep_awake: false });
});

test('Settings picks ngrok as the tunnel and saves its key in the Keychain', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="webhooks"]');
    await page.waitFor(`document.querySelector('#settings-webhooks')`, 'the Webhooks section');
    expect(await page.text('#settings-webhooks')).toContain('/opt/homebrew/bin/cloudflared');
    await page.click('[data-tunnel-provider="ngrok"]');
    await page.waitFor(`document.querySelector('[data-install-tunnel="ngrok"]')`, 'ngrok’s Install button');
    expect(await page.text('#settings-webhooks')).toContain('brew install ngrok');
    await page.click('#tunnel-form input[name="ngrok_key"]');
    await page.type('2abcSECRET');
    await page.click('#tunnel-form input[name="ngrok_domain"]');
    await page.type('shop.ngrok-free.app');
    await page.click('#tunnel-form button[type="submit"]');
    await page.waitFor(`window.vixenFake.callsOf('save_webhook_settings').length > 1`, 'the save');
    const saves = await page.calls('save_webhook_settings');
    expect(saves.at(-1)).toEqual({
        settings: { provider: 'ngrok', ngrok_domain: 'shop.ngrok-free.app', expose_subdomain: '', expose_domain: '' },
        ngrokKey: '2abcSECRET',
    });

    await page.click('[data-tunnel-provider="expose"]');
    await page.waitFor(`document.querySelector('#tunnel-form input[name="expose_subdomain"]')`, 'Expose’s fields');
    expect(await page.eval<number>(`document.querySelectorAll('#tunnel-form input[type="password"]').length`), 'Vixen asks for no Expose key').toBe(0);
    expect(await page.text('#settings-webhooks')).toContain('expose token');
});

for (const scheme of ['light', 'dark'] as const) {
    test(`in ${scheme} mode the text of every view can be read`, async () => {
        const page = await open({ requests: true }, { scheme });
        const surface = await page.eval<string>(`getComputedStyle(document.documentElement).getPropertyValue('--surface').trim()`);
        expect(surface, 'the app follows the appearance').toBe(scheme === 'light' ? '#ffffff' : '#141417');
        expect(await page.hardToRead(), 'new task').toEqual([]);
        await openTask(page, 'ready');
        await page.waitFor(`document.querySelector('.side-panel .panel-row')`);
        expect(await page.hardToRead(), 'open task').toEqual([]);
        for (const view of ['mail', 'webhooks', 'requests', 'services', 'settings']) {
            await page.click(`.nav-item[data-view="${view}"]`);
            await page.waitFor(`document.querySelector('#view-${view}.active')`, `the ${view} view`);
            expect(await page.hardToRead(`#view-${view}`), view).toEqual([]);
        }
        await page.click('.nav-item[data-view="webhooks"]');
        await page.click('[data-webhook-id="w1"]');
        await page.waitFor(`document.querySelector('#view-webhooks')?.innerText.includes('tr_WDqYK6vllg')`);
        expect(await page.hardToRead('#view-webhooks'), 'an open webhook').toEqual([]);
        await page.click('.nav-item[data-view="requests"]');
        await page.click('[data-request-id="r3"]');
        await page.waitFor(`document.querySelector('[data-request-part="logs"]')`, 'a request');
        await page.click('[data-request-part="logs"]');
        expect(await page.hardToRead('#view-requests'), 'an open request').toEqual([]);
        await page.click('.nav-item[data-view="mail"]');
        await page.click('.mail-item[data-id="m1"]');
        await page.waitFor(`document.querySelector('#view-mail')?.innerText.includes('Confirm your email address')`);
        expect(await page.hardToRead('#view-mail'), 'an open mail').toEqual([]);
    });
}

const longProject = project({
    id: 'long',
    name: 'customer-loyalty-programme-and-gift-card-backend-service',
    path: '/Users/me/code/customer-loyalty-programme-and-gift-card-backend-service',
});
const longTask = agent({
    id: 'long-task',
    project_id: 'long',
    title: 'Make the checkout page remember the shipping address the customer typed last time, even after they sign out and back in again',
    branch: 'vixen/make-the-checkout-page-remember-the-shipping-address-the-customer-typed-last-time-even-after-they-sign-out',
    base_branch: 'release/2027-spring-loyalty-programme-and-gift-cards',
    worktree: '/Users/me/.vixen/worktrees/customer-loyalty-programme-and-gift-card-backend-service/make-the-checkout-page-remember-the-shipping-address',
    base_commit: 'abc123',
    env: {
        port: 8101,
        database: { connection: 'mysql', port: 3306, name: 'customer_loyalty_programme_make_the_checkout_page_remember' },
        redis_db: null,
        mail_user: 'agent-make-the-checkout-page-remember-the-shipping-address',
        changed: [],
    },
    changed_files: ['app/Http/Controllers/Checkout/RememberShippingAddressController.php'],
});

test('very long project and branch names are shortened without pushing anything out of the window', async () => {
    // Another long-named task changed the same file, so the panel warns with its name.
    const alsoChanging = agent({
        ...longTask,
        id: 'also-changing',
        title: `Live agent activity and thinking display, ${longTask.title}`,
        branch: `${longTask.branch}-2`,
        worktree: `${longTask.worktree}-2`,
    });
    const page = await open(
        { projects: [longProject], agents: [longTask, alsoChanging], transcripts: { 'long-task': [{ kind: 'user', text: longTask.title }] } },
        { width: 1000, height: 700 },
    );
    await page.click('[data-agent-project-menu]');
    await page.click('[data-choose-project="long"]');
    await page.waitFor(`document.querySelector('#project-slot')?.innerText.includes('customer-loyalty')`, 'the long project to be chosen');
    expect(await page.clipped('#agent-main'), 'new task').toEqual([]);
    const [branch, label] = await Promise.all([page.box('#project-slot .project-label-branch'), page.box('#project-slot .dropdown-button-label')]);
    expect(branch.x + branch.width, 'the branch it starts from stays in view, whole').toBeLessThanOrEqual(label.x + label.width + 1);
    expect(await page.eval<string>(`document.querySelector('[data-agent-project-menu]').title`)).toContain(
        'customer-loyalty-programme-and-gift-card-backend-service · origin/main',
    );
    const [send, composer] = await Promise.all([page.box('#new-agent-composer .send-button'), page.box('#new-agent-composer')]);
    expect(send.x + send.width, 'send stays inside the composer').toBeLessThanOrEqual(composer.x + composer.width);
    expect(await page.overflowsSideways()).toBe(false);

    await openTask(page, 'long-task');
    await page.waitFor(`document.querySelector('.side-panel .panel-row')`);
    expect(await page.clipped('#agent-main'), 'open task').toEqual([]);
    expect(await page.clipped('#task-pane'), 'sidebar').toEqual([]);
    expect(await page.overflowsSideways()).toBe(false);
    expect(await page.text('.side-panel .warning-row'), 'the warning names the other task').toContain('Also changed by');
    expect(
        await page.eval<boolean>(`(() => { const panel = document.querySelector('.side-panel'); return panel.scrollWidth <= panel.clientWidth; })()`),
        'the panel fits its rows',
    ).toBe(true);
    for (const selector of ['.side-panel', '#agent-composer', `.task-card[data-agent="long-task"]`]) {
        const box = await page.box(selector);
        expect(box.x + box.width, `${selector} stays in the window`).toBeLessThanOrEqual(1000);
    }
    const cardHeight = (await page.box(`.task-card[data-agent="long-task"]`)).height;
    expect(cardHeight, 'the task card keeps to its usual few lines').toBeLessThan(110);
});

test('Fork starts a new task beside its source, and Fork From Here puts the message back in the composer', async () => {
    const source = agent({
        id: 'cart',
        project_id: 'shop',
        title: 'Build the cart',
        branch: 'vixen/build-the-cart',
        base_commit: 'abc123',
        checkpoints: [
            { entry: 0, commit: 'c0' },
            { entry: 3, commit: 'c3' },
        ],
        updated_at: '2026-12-15T09:00:00+01:00',
    });
    const newer = agent({ id: 'footer', project_id: 'shop', title: 'Fix the footer', branch: 'vixen/fix-the-footer', updated_at: '2026-12-15T10:00:00+01:00' });
    const ended: Entry = { kind: 'turn_ended', is_error: false, cost_usd: 0.1, tokens: { input: 1, cache_read: 0, cache_write: 0, output: 1 }, duration_ms: 1000 };
    const conversation: Entry[] = [
        { kind: 'user', text: 'Build the cart.' },
        { kind: 'assistant', text: 'Built the cart.' },
        ended,
        { kind: 'user', text: 'Now add coupons.' },
        { kind: 'assistant', text: 'Added coupons.' },
        ended,
    ];
    const page = await open({ agents: [source, newer], transcripts: { cart: conversation, footer: [{ kind: 'user', text: 'Fix the footer.' }] } });
    await openTask(page, 'cart');
    const cards = () => page.eval<string[]>(`[...document.querySelectorAll('#task-pane .task-card[data-agent]')].map((card) => card.dataset.agent)`);

    // From the task list's menu: the task as it is now.
    await page.eval(`(() => {
        const card = document.querySelector('.task-card[data-agent="cart"]');
        const box = card.getBoundingClientRect();
        card.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, clientX: box.x + 10, clientY: box.y + 10 }));
    })()`);
    await page.clickText('.context-item', 'Fork');
    await page.waitFor(`document.querySelector('.crumb-title')?.innerText === 'Build the cart (fork)'`, 'the fork to open');
    expect((await page.calls('fork_agent'))[0]).toEqual({ id: 'cart', entry: null });
    expect(await page.text('.crumb-fork')).toContain('Forked from “Build the cart”');
    expect(await page.text('#agent-main')).toContain('Added coupons.');
    const order = await cards();
    expect(order.indexOf('fork-2'), `right after its source: ${order.join(', ')}`).toBe(order.indexOf('cart') + 1);

    // Its header leads back; the side panel forks too.
    await page.click('.crumb-fork');
    await page.waitFor(`document.querySelector('.crumb-title')?.innerText === 'Build the cart'`, 'the source to open');
    await page.click('.side-panel [data-action="fork"]');
    await page.waitFor(`window.vixenFake.callsOf('fork_agent').length === 2`, 'a second fork');
    await page.click('.crumb-fork');
    await page.waitFor(`document.querySelector('.crumb-title')?.innerText === 'Build the cart'`, 'the source to open again');

    // From before a message: the conversation up to it, and the message to change and send.
    await page.hover('.message-user[data-entry="3"]');
    await page.click('[data-fork-from="3"]');
    await page.waitFor(`document.querySelector('#agent-input')?.value === 'Now add coupons.'`, 'the message in the composer');
    expect((await page.calls('fork_agent'))[2]).toEqual({ id: 'cart', entry: 3 });
    const main = await page.text('#agent-main');
    expect(main).toContain('Built the cart.');
    expect(main).not.toContain('Added coupons.');
    expect(await page.eval<boolean>(`document.activeElement?.id === 'agent-input'`), 'ready to send').toBe(true);
    expect(await page.clipped('#agent-main')).toEqual([]);
});

test('a reply that arrives while the conversation loads shows once it has loaded', async () => {
    const page = await open();
    await page.eval(`window.vixenFake.hold('agent_transcript')`);
    if (!(await page.visible('.task-card[data-agent="ready"]'))) await page.click('[data-toggle-group="settled"]');
    await page.click('.task-card[data-agent="ready"]');
    await page.waitFor(`window.vixenFake.callsOf('agent_transcript').length === 1`, 'the conversation to start loading');
    await page.emit('agent-entry', { agent_id: 'ready', index: 4, entry: { kind: 'assistant', text: 'I also linked it from the footer.' } });
    await page.eval(`window.vixenFake.release('agent_transcript')`);
    await page.waitFor(`document.querySelector('#agent-body .transcript')?.innerText.includes('I also linked it from the footer.')`, 'the reply that came meanwhile');
    expect(await page.text('#agent-body .transcript')).toContain('confirmation page');
});

test('a task shows at once while its conversation loads, so what is typed goes to it', async () => {
    const page = await open();
    await openTask(page, 'looking');
    await page.eval(`window.vixenFake.hold('agent_transcript')`);
    await page.click('.task-card[data-agent="ready"]');
    await page.waitFor(`document.querySelector('.crumb-title')?.innerText.includes('Add a confirmation page')`, 'the task to show while it loads');
    await page.click('#agent-input');
    await page.type('Link it from the footer too.');
    await page.press('Enter');
    await page.eval(`window.vixenFake.release('agent_transcript')`);
    await page.waitFor(`window.vixenFake.callsOf('send_to_agent').length === 1`, 'the message to go');
    expect((await page.calls('send_to_agent'))[0]?.id).toBe('ready');
});

test('a permission question clicked twice, or Allow then Deny, is answered once', async () => {
    const asking = agent({ id: 'asking', project_id: 'shop', title: 'Take card payments', base_commit: 'abc123', status: 'needs_you', pending_permissions: 1 });
    const question: Entry = { kind: 'permission', request_id: 'r1', tool_name: 'Bash', summary: 'npm install stripe', input: { command: 'npm install stripe' }, decision: null };
    const page = await open({ agents: [asking], transcripts: { asking: [{ kind: 'user', text: 'Take card payments.' }, question] } });
    await openTask(page, 'asking');
    await page.waitFor(`document.querySelector('[data-permission="r1"][data-allow="true"]')`, 'the question');
    await page.eval(`window.vixenFake.hold('answer_permission')`);
    await page.click('[data-permission="r1"][data-allow="true"]');
    await page.click('[data-permission="r1"][data-allow="true"]');
    await page.click('[data-permission="r1"][data-allow="false"]');
    await page.eval(`window.vixenFake.release('answer_permission')`);
    await page.waitFor(`window.vixenFake.callsOf('answer_permission').length === 1`, 'the answer to be sent');
    expect(await page.calls('answer_permission')).toEqual([{ id: 'asking', requestId: 'r1', allow: true }]);
    // The buttons stay until the agent's next update: a click now sends nothing either.
    await page.click('[data-permission="r1"][data-allow="false"]');
    await page.eval(`new Promise(resolve => setTimeout(resolve, 50))`);
    expect(await page.calls('answer_permission')).toHaveLength(1);
});

test('a permission answer that could not be sent can be sent again', async () => {
    const asking = agent({ id: 'asking', project_id: 'shop', title: 'Take card payments', base_commit: 'abc123', status: 'needs_you', pending_permissions: 1 });
    const question: Entry = { kind: 'permission', request_id: 'r1', tool_name: 'Bash', summary: 'npm install stripe', input: { command: 'npm install stripe' }, decision: null };
    const page = await open({ agents: [asking], transcripts: { asking: [{ kind: 'user', text: 'Take card payments.' }, question] } });
    await openTask(page, 'asking');
    await page.waitFor(`document.querySelector('[data-permission="r1"][data-allow="true"]')`, 'the question');
    await page.eval(`window.vixenFake.refuse('answer_permission', 'The task stopped before the answer arrived.', 1)`);
    await page.click('[data-permission="r1"][data-allow="true"]');
    await page.waitFor(`document.querySelector('.toast')`, 'the refusal');
    await page.eval(`document.querySelectorAll('.toast').forEach(toast => toast.remove())`);
    await page.click('[data-permission="r1"][data-allow="true"]');
    await page.waitFor(`window.vixenFake.callsOf('answer_permission').length === 2`, 'the second try');
});

test('a task waiting on a permission question says so and takes the answer', async () => {
    const asking = agent({
        id: 'asking',
        project_id: 'shop',
        title: 'Take card payments with Stripe',
        branch: 'vixen/take-card-payments-with-stripe',
        base_commit: 'abc123',
        status: 'needs_you',
        pending_permissions: 1,
        permission_mode: 'default',
    });
    const question: Entry = { kind: 'permission', request_id: 'r1', tool_name: 'Bash', summary: 'npm install stripe', input: { command: 'npm install stripe' }, decision: null };
    const page = await open({ agents: [asking], transcripts: { asking: [{ kind: 'user', text: 'Take card payments with Stripe.' }, question] } }, { width: 1000, height: 700 });

    expect(await page.text(`.task-card[data-agent="asking"]`)).toContain('Needs you');
    await openTask(page, 'asking');
    await page.waitFor(`document.querySelector('[data-permission="r1"][data-allow="true"]')`, 'the question');
    expect(await page.text('#agent-main')).toContain('Allow Bash?');
    expect(await page.text('#agent-main')).toContain('npm install stripe');
    expect(await page.clipped('#agent-main')).toEqual([]);
    expect(await page.visible('#agent-composer .mode-chip'), 'the mode that made it ask shows').toBe(true);

    await page.click('[data-permission="r1"][data-allow="true"]');
    await page.waitFor(`window.vixenFake.callsOf('answer_permission').length === 1`, 'the answer to be sent');
    expect((await page.calls('answer_permission'))[0]).toEqual({ id: 'asking', requestId: 'r1', allow: true });

    await page.emit('agent-entry', { agent_id: 'asking', index: 1, entry: { ...question, decision: true } });
    await page.emit('agent-changed', { ...asking, status: 'working', pending_permissions: 0 });
    await page.waitFor(`!document.querySelector('[data-permission="r1"]')`, 'the buttons to go');
    expect(await page.text('.block.permission')).toContain('Allowed');
    await page.waitFor(`document.querySelector('.task-card[data-agent="asking"]')?.innerText.includes('Working')`, 'the card to say it works again');
});

test('opened in a plain browser, as an agent previews its worktree, the UI shows sample data', async () => {
    const page = await open(null);
    await page.click('[data-toggle-group="settled"]');
    expect(await page.text('#task-pane')).toContain('Add a confirmation page after signing up');
});

/** Paste a small picture into the composer `form`, as a screenshot is pasted, and wait for its thumbnail. */
async function pasteImage(page: Page, form: string): Promise<void> {
    const before = await page.eval<number>(`document.querySelectorAll('${form} .composer-image').length`);
    await page.eval(`(async () => {
        const canvas = Object.assign(document.createElement('canvas'), { width: 40, height: 20 });
        canvas.getContext('2d').fillRect(0, 0, 40, 20);
        const blob = await new Promise((done) => canvas.toBlob(done, 'image/png'));
        const data = new DataTransfer();
        data.items.add(new File([blob], 'screenshot.png', { type: 'image/png' }));
        document.querySelector('${form} textarea').dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true }));
    })()`);
    await page.waitFor(`document.querySelectorAll('${form} .composer-image').length === ${before + 1}`, 'the thumbnail');
}

test('Enter pressed twice sends a message and its image once, and an image attached meanwhile waits for the next message', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await pasteImage(page, '#agent-composer');
    // Chrome gets this right with any height; WebKit only with one in pixels, so both are checked.
    expect(
        await page.eval<number>(`(() => {
            const right = (selector) => document.querySelector('#agent-composer ' + selector).getBoundingClientRect().right;
            return Math.round(right('.attachment-remove') - right('.composer-image img'));
        })()`),
        'the cross sits on the corner',
    ).toBe(6);
    expect(
        await page.eval<boolean>(
            `[...document.styleSheets].flatMap((sheet) => [...sheet.cssRules]).some((rule) => rule.selectorText === '.composer-image img' && rule.style.height === '56px')`,
        ),
    ).toBe(true);
    await page.click('#agent-input');
    await page.type('Link it from the footer too.');
    await page.eval(`window.vixenFake.hold('send_to_agent')`);
    await page.press('Enter');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('send_to_agent').length === 1`, 'the message to go');
    expect(await page.eval<string>(`document.querySelector('#agent-input').value`), 'the box empties at once').toBe('');
    await pasteImage(page, '#agent-composer');
    await page.eval(`window.vixenFake.release('send_to_agent')`);
    await page.waitFor(`document.querySelectorAll('#agent-composer .composer-image').length === 1`, 'the image attached meanwhile to stay');
    const sent = (await page.calls('send_to_agent')) as { text: string; images: unknown[] }[];
    expect(sent.map((call) => [call.text, call.images.length])).toEqual([['Link it from the footer too.', 1]]);
});

test('a message that can’t be sent goes back in the composer with its image', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await pasteImage(page, '#agent-composer');
    await page.click('#agent-input');
    await page.type('Link it from the footer too.');
    await page.eval(`window.vixenFake.refuse('send_to_agent', 'The agent is being set up. Try again in a moment.')`);
    await page.press('Enter');
    await page.waitFor(`document.querySelector('#agent-input').value === 'Link it from the footer too.'`, 'the message back in the box');
    expect(await page.eval<number>(`document.querySelectorAll('#agent-composer .composer-image').length`), 'its image back too').toBe(1);
    expect(await page.text('.toast.error')).toContain('The agent is being set up.');
    await page.eval(`document.querySelectorAll('.toast.error').forEach((toast) => toast.remove())`);
});

/** Give files to the composer `form` as a paste or drop does: each a name and how many bytes it has. */
async function giveFiles(page: Page, form: string, how: 'paste' | 'drop', files: [name: string, bytes: number][]): Promise<void> {
    await page.eval(`(() => {
        const data = new DataTransfer();
        for (const [name, bytes] of ${JSON.stringify(files)}) data.items.add(new File([new Uint8Array(bytes)], name));
        const event = '${how}' === 'paste' ? new ClipboardEvent('paste', { clipboardData: data, bubbles: true }) : new DragEvent('drop', { dataTransfer: data, bubbles: true, cancelable: true });
        document.querySelector('${form} textarea').dispatchEvent(event);
    })()`);
}

const chips = (page: Page, within: string) =>
    page.eval<string[]>(`[...document.querySelectorAll('${within} .file-chip')].map((chip) => chip.innerText.replaceAll('\\n', ' ').trim())`);

test('files of any kind are attached by drop, paste and the attach button, show by name and size, and go with the message', async () => {
    const page = await open();
    await openTask(page, 'ready');
    const composer = '#agent-composer';
    const large = 9 * 1024 * 1024;
    await giveFiles(page, composer, 'drop', [
        ['app.log', 2048],
        ['<img src=x onerror=alert(1)>.csv', 3],
    ]);
    await giveFiles(page, composer, 'paste', [['report.pdf', large]]);
    await page.waitFor(
        `document.querySelectorAll('${composer} .file-chip').length === 3 && !document.querySelector('${composer}').innerText.includes('Adding…')`,
        'the files to be taken in',
    );
    expect(await chips(page, composer)).toEqual(['app.log 2.0 KB', '<img src=x onerror=alert(1)>.csv 3 B', 'report.pdf 9.0 MB']);
    expect(await page.eval(`document.querySelector('${composer} .composer-attachments img')`), 'a name is only text').toBeNull();
    const pieces = (await page.calls('add_to_attachment')) as { bytes: number; attachment: string }[];
    const ofLarge = pieces.filter((piece) => piece.attachment === 'file-2').map((piece) => piece.bytes);
    expect(ofLarge.reduce((sum, bytes) => sum + bytes, 0)).toBe(large);
    expect(Math.max(...ofLarge), 'a large file goes in pieces').toBeLessThanOrEqual(4 * 1024 * 1024);

    await page.click(`${composer} [data-remove-attachment="1"]`);
    await page.waitFor(`window.vixenFake.callsOf('discard_attachment').length === 1`, 'Vixen to forget the removed file');
    expect(await page.calls('discard_attachment')).toEqual([{ file: 'file-1' }]);
    await pasteImage(page, composer);

    // The button opens the system's own picker, which a test can't click through.
    await page.eval(`(() => {
        HTMLInputElement.prototype.click = function () {
            const data = new DataTransfer();
            data.items.add(new File(['a,b'], 'picked.csv'));
            this.files = data.files;
            this.dispatchEvent(new Event('change'));
        };
    })()`);
    await page.click(`${composer} [data-action="attach"]`);
    await page.waitFor(`document.querySelectorAll('${composer} .file-chip').length === 3`, 'the picked file');

    // Without a word typed: what's attached is the message.
    await page.click('#agent-input');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('send_to_agent').length === 1`, 'the message to go');
    const [sent] = (await page.calls('send_to_agent')) as { images: unknown[]; files: string[] }[];
    expect([sent.images.length, sent.files]).toEqual([1, ['file-0', 'file-2', 'file-3']]);
    expect(await chips(page, composer)).toEqual([]);
});

test('a message that can’t be sent keeps its files in the composer, and sends them again', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await giveFiles(page, '#agent-composer', 'drop', [['app.log', 10]]);
    await page.waitFor(`document.querySelector('#agent-composer .file-chip')`, 'the file');
    await page.eval(`window.vixenFake.refuse('send_to_agent', 'The agent is being set up. Try again in a moment.', 1)`);
    await page.click('#agent-input');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('.toast.error')`, 'why it wasn’t sent');
    await page.waitFor(`document.querySelector('#agent-composer .file-chip')`, 'its file back');
    expect(await page.calls('discard_attachment')).toEqual([]);
    await page.eval(`document.querySelectorAll('.toast.error').forEach((toast) => toast.remove())`);
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('send_to_agent').length === 2 && !document.querySelector('#agent-composer .file-chip')`, 'the message to go');
    expect(((await page.calls('send_to_agent')) as { files: string[] }[]).map((call) => call.files)).toEqual([['file-0'], ['file-0']]);
});

test('a message waits for a file that is still being taken in, and a file that can’t be read leaves the composer', async () => {
    const page = await open();
    await page.eval(`window.vixenFake.hold('add_to_attachment')`);
    await giveFiles(page, '#new-agent-composer', 'drop', [['slow.log', 10]]);
    await page.waitFor(`document.querySelector('#new-agent-composer .file-chip')?.innerText.includes('Adding…')`, 'the file on its way');
    await page.click('#new-agent-input');
    await page.type('Read the log.');
    await page.press('Enter');
    expect(await page.calls('create_agent')).toEqual([]);
    await page.eval(`window.vixenFake.release('add_to_attachment')`);
    await page.waitFor(`document.querySelector('.crumb-title')`, 'the new task to open');
    expect(await page.calls('create_agent')).toMatchObject([{ prompt: 'Read the log.', images: [], files: ['file-0'] }]);

    await openTask(page, 'ready');
    await page.eval(`window.vixenFake.refuse('add_to_attachment', 'Vixen couldn’t save “bad.log”.')`);
    await giveFiles(page, '#agent-composer', 'drop', [['bad.log', 10]]);
    await page.waitFor(`document.querySelector('.toast.error') && !document.querySelector('#agent-composer .file-chip')`, 'the file to leave, with the reason');
    expect(await page.calls('discard_attachment')).toEqual([{ file: 'file-1' }]);
    await page.eval(`document.querySelectorAll('.toast.error').forEach((toast) => toast.remove())`);
});

test('a dropped folder is refused with a clear sentence', async () => {
    const page = await open();
    await page.eval(`DataTransferItem.prototype.webkitGetAsEntry = () => ({ isDirectory: true, name: 'src' })`);
    await giveFiles(page, '#new-agent-composer', 'drop', [['src', 96]]);
    await page.waitFor(`document.querySelector('.toast.error')`, 'the reason');
    expect(await page.text('.toast.error')).toContain('Folders can’t be attached. Zip them first.');
    expect(await page.calls('start_attachment')).toEqual([]);
    await page.eval(`document.querySelectorAll('.toast.error').forEach((toast) => toast.remove())`);
});

test('a sent message shows its files by name and size, however long the name', async () => {
    const name = `${'quarterly-figures-'.repeat(8)}.xlsx`;
    const shared = agent({ id: 'shared', project_id: 'shop', title: 'Read the figures', status: 'idle' });
    const files = [
        { path: '/attachments/shared/a.xlsx', name, size: 1_572_864 },
        { path: '/attachments/shared/b.html', name: '<b>bold</b>.html', size: 12 },
    ];
    const page = await open({ agents: [shared], transcripts: { shared: [{ kind: 'user', text: 'Sum these up.', files }] } }, { width: 1000, height: 700 });
    await openTask(page, 'shared');
    expect(await chips(page, '.message-user')).toEqual([`${name} 1.5 MB`, '<b>bold</b>.html 12 B']);
    const [chip, message] = [await page.box('.message-user .file-chip'), await page.box('.message-user')];
    expect(chip.width, 'a long name is cut short').toBeLessThanOrEqual(260);
    expect(chip.width).toBeLessThan(message.width);
});

test('Enter pressed twice in the new-task composer starts one task', async () => {
    const page = await open();
    await page.eval(`window.vixenFake.hold('create_agent')`);
    await page.click('#new-agent-input');
    await page.type('Add a sitemap.');
    await page.press('Enter');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('create_agent').length === 1`, 'the task to start');
    await page.eval(`window.vixenFake.release('create_agent')`);
    await page.waitFor(`document.querySelector('.crumb-title')`, 'the new task to open');
    expect(await page.calls('create_agent')).toHaveLength(1);
});

test('what is typed while a new task starts stays, and the user stays where they went', async () => {
    const page = await open();
    await page.eval(`window.vixenFake.hold('create_agent')`);
    await page.click('#new-agent-input');
    await page.type('Add a sitemap.');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('create_agent').length === 1`, 'the task to start');
    await page.type(' Now the footer');
    await page.eval(`window.vixenFake.release('create_agent')`);
    await page.waitFor(`document.querySelector('#new-agent-input')?.value === 'Now the footer'`, 'only the message that went to leave');
    expect(await page.eval<boolean>(`document.activeElement?.id === 'new-agent-input'`), 'still being typed in').toBe(true);

    await page.eval(`window.vixenFake.hold('create_agent')`);
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('create_agent').length === 2`, 'the second task to start');
    await openTask(page, 'ready');
    await page.click('#agent-input');
    await page.type('A reply');
    await page.eval(`window.vixenFake.release('create_agent')`);
    await page.waitFor(`[...document.querySelectorAll('.toast')].some((toast) => toast.innerText.includes('Started'))`, 'word that it started');
    expect(await page.eval<string>(`document.querySelector('#agent-input').value`)).toBe('A reply');
    expect(await page.eval<boolean>(`!!document.querySelector('.task-card.selected[data-agent="ready"]')`), 'the task they opened is still open').toBe(true);
});

test('Send comment clicked twice sends the comments on the diff once', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.click('[data-agent-view="changes"]');
    await page.click('.diff-comment-add');
    await page.waitFor(`document.activeElement?.id === 'comment-input'`, 'the comment box');
    await page.type('Use the port from the environment.');
    await page.click('[data-action="add-comment"]');
    await page.eval(`window.vixenFake.hold('send_to_agent')`);
    await page.click('[data-action="send-comments"]');
    await page.click('[data-action="send-comments"]');
    await page.eval(`window.vixenFake.release('send_to_agent')`);
    await page.waitFor(`!document.querySelector('[data-action="send-comments"]')`, 'the comments to be sent');
    expect(await page.calls('send_to_agent')).toHaveLength(1);
});

test('a comment box opened on one task’s diff doesn’t follow to another task’s', async () => {
    const task = (id: string, title: string) => agent({ id, project_id: 'shop', title, base_commit: 'abc123', changed_files: ['server.js'] });
    const page = await open({ agents: [task('first', 'Serve the confirmation page'), task('other', 'Tidy the server')] });
    await openTask(page, 'first');
    await page.click('[data-agent-view="changes"]');
    await page.click('.diff-comment-add');
    await page.waitFor(`document.querySelector('#comment-input')`, 'the comment box');
    await openTask(page, 'other');
    await page.click('[data-agent-view="changes"]');
    await page.waitFor(`document.querySelector('.diff-comment-add')`, 'the other task’s diff');
    expect(await page.eval<boolean>(`!!document.querySelector('#comment-input')`), 'no box on the other diff').toBe(false);
});

test('a comment typed on the diff stays out of the message being written, which waits in the composer', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.click('#agent-input');
    await page.type('Also add a test.');
    await page.click('[data-agent-view="changes"]');
    await page.click('.diff-comment-add');
    await page.waitFor(`document.activeElement?.id === 'comment-input'`, 'the comment box');
    await page.type('Use the port from the environment.');
    await page.click('[data-agent-view="chat"]');
    await page.waitFor(`document.querySelector('#agent-input')`, 'the composer');
    expect(await page.eval<string>(`document.querySelector('#agent-input').value`)).toBe('Also add a test.');
});

/** Open the task `ready` on its changes, with the box to comment on its first line open. */
async function openCommentBox(page: Page): Promise<void> {
    await openTask(page, 'ready');
    await page.click('[data-agent-view="changes"]');
    await page.click('.diff-comment-add');
    await page.waitFor(`document.activeElement?.id === 'comment-input'`, 'the comment box');
}

/** Have the agent finish an edit, and wait until Changes is drawn again because of it. */
async function redrawAfterEdit(page: Page): Promise<void> {
    await page.eval(`document.querySelector('#agent-body').firstElementChild.setAttribute('data-before', '')`);
    await page.emit('agent-entry', {
        agent_id: 'ready',
        index: 4,
        entry: { kind: 'tool', id: 't9', name: 'Edit', summary: 'cart.js', input: {}, output: 'Edited', is_error: false },
    });
    await page.waitFor(`document.querySelector('#agent-body').firstElementChild && !document.querySelector('[data-before]')`, 'the changes to be drawn again');
}

test('a comment being written keeps its text, focus and selection while the agent’s edits redraw the changes', async () => {
    const page = await open();
    await openCommentBox(page);
    await page.type('Use </textarea><b>the</b> port.');
    await page.eval(`document.querySelector('#comment-input').setSelectionRange(0, 3)`);
    await redrawAfterEdit(page);
    expect(await page.eval<string>('document.activeElement.id'), 'still typing in it').toBe('comment-input');
    await page.type('Take');
    expect(await page.eval<string>(`document.querySelector('#comment-input').value`), 'typing replaces what was selected').toBe('Take </textarea><b>the</b> port.');

    // Another view and back.
    await page.click('[data-agent-view="chat"]');
    await page.click('[data-agent-view="changes"]');
    await page.waitFor(`document.querySelector('#comment-input')?.value === 'Take </textarea><b>the</b> port.'`, 'the text to be there again');
    await page.click('[data-action="add-comment"]');
    expect(await page.text('.diff-comment')).toContain('Take </textarea><b>the</b> port.');
});

test('changes drawn again behind the palette leave the focus there, and the comment’s text in its box', async () => {
    const page = await open();
    await openCommentBox(page);
    await page.type('Use the port.');
    await page.press('k', { meta: true });
    await page.waitFor(`document.activeElement?.closest('#palette')`, 'the palette');
    await redrawAfterEdit(page);
    expect(await page.eval<boolean>(`!!document.activeElement.closest('#palette')`), 'still in the palette').toBe(true);
    expect(await page.eval<string>(`document.querySelector('#comment-input').value`)).toBe('Use the port.');
});

test('removing a comment, or starting on another line, keeps the text of the one being written', async () => {
    const page = await open();
    await openCommentBox(page);
    await page.type('Fine.');
    await page.press('Enter');
    await page.click('[data-comment-side="old"]');
    await page.type('Why remove this?');
    await page.click('[data-remove-comment="0"]');
    await page.waitFor(`!document.querySelector('[data-remove-comment]')`, 'the comment to go');
    expect(await page.eval<string>(`document.querySelector('#comment-input').value`)).toBe('Why remove this?');
    await page.click('[data-comment-line="3"]');
    expect(await page.eval<string>(`document.querySelector('.diff-line:has([data-comment-line="3"]) + .diff-comments #comment-input')?.value`), 'it moved along').toBe(
        'Why remove this?',
    );
});

test('comments whose lines are gone from the changes move to the top, to send or remove', async () => {
    const page = await open();
    await openCommentBox(page);
    await page.type('Fine.');
    await page.press('Enter');
    await page.click('[data-comment-side="old"]');
    await page.type('Why remove this?');
    await page.eval('window.vixenFake.diff([])');
    await redrawAfterEdit(page);
    expect(await page.text('.diff-stray')).toContain('Fine.');
    expect(await page.text('.diff-stray')).toContain('server.js, removed line 2');
    expect(await page.eval<string>('document.activeElement.id'), 'still typing in it').toBe('comment-input');
    expect(await page.eval<string>(`document.querySelector('#comment-input').value`)).toBe('Why remove this?');
    await page.press('Enter');
    await page.waitFor(`document.querySelectorAll('.diff-stray .diff-comment').length === 2`, 'both comments at the top');
    await page.click('[data-action="send-comments"]');
    await page.waitFor(`window.vixenFake.callsOf('send_to_agent').length === 1`, 'the comments to be sent');
    expect(JSON.stringify(await page.calls('send_to_agent'))).toContain('removed line 2 (`app.listen(3000);`): Why remove this?');
});

test('a long file opened to comment on stays open as the changes are drawn again', async () => {
    const page = await open();
    const lines = Array.from({ length: 401 }, (_, index) => ({ kind: 'added', old_number: null, new_number: index + 1, text: `line ${index + 1}` }));
    const long = { path: 'long.js', old_path: null, status: 'added', binary: false, additions: 401, deletions: 0, hunks: [{ header: '@@ -0,0 +1,401 @@', lines }] };
    await page.eval(`window.vixenFake.diff(${JSON.stringify([long])})`);
    await openTask(page, 'ready');
    await page.click('[data-agent-view="changes"]');
    await page.click('.diff-file summary');
    await page.click('.diff-comment-add');
    await page.waitFor(`document.activeElement?.id === 'comment-input'`, 'the comment box, not folded away');
    await page.type('Split this file.');
    await redrawAfterEdit(page);
    expect(await page.eval<string>('document.activeElement.id')).toBe('comment-input');
    expect(await page.visible('#comment-input')).toBe(true);
});

/** A changed file whose `lines` were all added. */
const addedFile = (path: string, ...lines: string[]) => ({
    path,
    old_path: null,
    status: 'added',
    binary: false,
    additions: lines.length,
    deletions: 0,
    hunks: [{ header: `@@ -0,0 +1,${lines.length} @@`, lines: lines.map((text, index) => ({ kind: 'added', old_number: null, new_number: index + 1, text })) }],
});

/** Have the worktrees hold these changes. */
const changeTo = (page: Page, ...files: ReturnType<typeof addedFile>[]) => page.eval(`window.vixenFake.diff(${JSON.stringify(files)})`);

const viewedBox = (path: string) => `[data-viewed-path="${path}"]`;

/** Each changed file, with + for an open one, and its tick if it's viewed. */
const filesShown = (page: Page) =>
    page.eval<string[]>(
        `[...document.querySelectorAll('.diff-file')].map((file) => (file.open ? '+' : '-') + file.querySelector('summary').dataset.path + (file.querySelector('[data-viewed-path]').checked ? ' ✓' : ''))`,
    );

test('a viewed file folds and is counted, and opens again only once its own changes change', async () => {
    const page = await open();
    await changeTo(page, addedFile('cart.js', 'one'), addedFile('mail.js', 'two'), addedFile('pay.js', 'three'));
    await openTask(page, 'ready');
    await page.click('[data-agent-view="changes"]');
    await page.click(viewedBox('cart.js'));
    await page.click(viewedBox('mail.js'));
    expect(await filesShown(page)).toEqual(['-cart.js ✓', '-mail.js ✓', '+pay.js']);
    expect(await page.text('.diff-viewed')).toBe('2 of 3 viewed');

    await changeTo(page, addedFile('cart.js', 'one', 'more'), addedFile('mail.js', 'two'), addedFile('pay.js', 'three'));
    await redrawAfterEdit(page);
    expect(await filesShown(page)).toEqual(['+cart.js', '-mail.js ✓', '+pay.js']);
    expect(await page.text('.diff-viewed')).toBe('1 of 3 viewed');

    await page.click(viewedBox('mail.js'));
    expect(await filesShown(page), 'unticking opens it').toEqual(['+cart.js', '+mail.js', '+pay.js']);
    expect((await page.calls('set_file_viewed')).at(-1)).toEqual({ id: 'ready', path: 'mail.js', fingerprint: null });
});

test('viewed files are each task’s own, and stay over switching tasks and restarting Vixen', async () => {
    const task = (id: string, title: string) => agent({ id, project_id: 'shop', title, base_commit: 'abc123', changed_files: ['server.js'] });
    const agents = [task('first', 'Serve the confirmation page'), task('other', 'Tidy the server')];
    const page = await open({ agents });
    const showChanges = async (on: Page, id: string) => {
        await openTask(on, id);
        await on.click('[data-agent-view="changes"]');
        await on.waitFor(`document.querySelector('.diff-file')`, 'the changes');
    };
    await showChanges(page, 'first');
    await page.click(viewedBox('server.js'));
    await showChanges(page, 'other');
    expect(await filesShown(page)).toEqual(['+server.js']);
    await showChanges(page, 'first');
    expect(await filesShown(page)).toEqual(['-server.js ✓']);

    const [saved] = await page.calls('set_file_viewed');
    await page.close();
    const again = await open({ agents, viewed: { first: { 'server.js': String(saved?.fingerprint) } } });
    await showChanges(again, 'first');
    expect(await filesShown(again)).toEqual(['-server.js ✓']);
});

test('a file ticked while its changes load again is marked as it was on screen, not as it became', async () => {
    const page = await open();
    await changeTo(page, addedFile('cart.js', 'seen'));
    await openTask(page, 'ready');
    await page.click('[data-agent-view="changes"]');
    await page.waitFor(`document.querySelector('.diff-file')`, 'the changes');
    const loads = (await page.calls('agent_diff')).length;
    await page.eval(`window.vixenFake.hold('agent_diff')`);
    await changeTo(page, addedFile('cart.js', 'not seen'));
    await page.emit('agent-entry', {
        agent_id: 'ready',
        index: 4,
        entry: { kind: 'tool', id: 't9', name: 'Edit', summary: 'cart.js', input: {}, output: 'Edited', is_error: false },
    });
    await page.waitFor(`window.vixenFake.callsOf('agent_diff').length > ${loads}`, 'the changes to load again');
    await page.click(viewedBox('cart.js'));
    expect(await filesShown(page)).toEqual(['-cart.js ✓']);
    const [mark] = await page.calls('set_file_viewed');
    expect(mark?.fingerprint).toContain('"seen"');

    await page.eval(`window.vixenFake.release('agent_diff')`);
    await page.waitFor(`document.querySelector('.diff-text')?.innerText === 'not seen'`, 'the new changes');
    expect(await filesShown(page)).toEqual(['+cart.js']);
});

test('a mark made while an older answer is on its way isn’t undone by it', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.click('[data-agent-view="changes"]');
    await page.click(viewedBox('server.js'));
    await page.click(viewedBox('server.js'));
    await page.eval(`window.vixenFake.hold('set_file_viewed')`);
    await page.click(viewedBox('server.js'));
    await redrawAfterEdit(page);
    expect(await filesShown(page), 'Rust still answers without the mark').toEqual(['-server.js ✓']);
    await page.eval(`window.vixenFake.release('set_file_viewed')`);
});

test('a folded file keeps its unsent comments and says how many there are', async () => {
    const page = await open();
    await openCommentBox(page);
    await page.type('Fine.');
    await page.press('Enter');
    expect(await page.visible('.diff-unsent'), 'the comment itself shows').toBe(false);
    await page.click('[data-comment-side="old"]');
    await page.type('Why remove this?');
    await page.click(viewedBox('server.js'));
    expect(await page.eval<boolean>(`document.querySelector('#comment-input').checkVisibility()`)).toBe(false);
    expect(await page.text('.diff-unsent')).toBe('2 unsent comments');
    expect(await page.text('.diff-send')).toBe('Send comment');

    await page.click(viewedBox('server.js'));
    expect(await page.text('.diff-comment')).toContain('Fine.');
    expect(await page.eval<string>(`document.querySelector('#comment-input').value`)).toBe('Why remove this?');
});

test('⇧⌘E marks the files one after another, or the one with the keyboard, which keeps it', async () => {
    const page = await open();
    const long = Array.from({ length: 200 }, (_, index) => `line ${index}`);
    await changeTo(page, addedFile('cart.js', 'one'), addedFile('long.js', ...long), addedFile('pay.js', 'three'));
    await openTask(page, 'ready');
    await page.press('E', { meta: true, shift: true });
    await page.click('[data-agent-view="changes"]');
    await page.waitFor(`document.querySelector('.diff-file')`, 'the changes');
    expect(await filesShown(page), 'nothing is marked from the conversation').toEqual(['+cart.js', '+long.js', '+pay.js']);
    await page.press('E', { meta: true, shift: true });
    expect(await filesShown(page)).toEqual(['-cart.js ✓', '+long.js', '+pay.js']);

    await page.eval(`document.querySelector('#agent-body').scrollTop = 2000`);
    await page.press('E', { meta: true, shift: true });
    expect(await filesShown(page)).toEqual(['-cart.js ✓', '-long.js ✓', '+pay.js']);
    expect(await page.visible(viewedBox('long.js'))).toBe(true);

    await page.eval(`document.querySelector('${viewedBox('long.js')}').focus()`);
    await page.press('E', { meta: true, shift: true });
    expect(await filesShown(page)).toEqual(['-cart.js ✓', '+long.js', '+pay.js']);
    expect(await page.eval<string>('document.activeElement.dataset.viewedPath')).toBe('long.js');
});

test('a file’s menu marks it as viewed', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.click('[data-agent-view="changes"]');
    await page.rightClick('.diff-file summary');
    await page.clickText('.context-item', 'Mark as Viewed');
    expect(await filesShown(page)).toEqual(['-server.js ✓']);
    await page.rightClick('.diff-file summary');
    await page.clickText('.context-item', 'Mark as Not Viewed');
    expect(await filesShown(page)).toEqual(['+server.js']);
});

test('a pasted wide screenshot shows in the composer at its own shape, without a frame around it', async () => {
    const page = await open();
    await page.eval(`(async () => {
        const canvas = Object.assign(document.createElement('canvas'), { width: 1600, height: 800 });
        canvas.getContext('2d').fillRect(0, 0, 1600, 800);
        const blob = await new Promise((done) => canvas.toBlob(done, 'image/png'));
        const data = new DataTransfer();
        data.items.add(new File([blob], 'screenshot.png', { type: 'image/png' }));
        document.querySelector('#new-agent-composer textarea').dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true }));
    })()`);
    await page.waitFor(`document.querySelector('.composer-image img')?.complete && document.querySelector('.composer-image img').naturalWidth > 0`, 'the thumbnail');
    const image = await page.box('.composer-image img');
    expect(image.width / image.height, 'wide, as the screenshot is').toBeGreaterThan(1.8);
    expect(await page.eval(`getComputedStyle(document.querySelector('.composer-image')).padding`), 'no mail attachment frame').toBe('0px');
});

test('a caught mail previews dark the way Apple Mail and Gmail show it, at every width', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="mail"]');
    await page.click('.mail-item[data-id="m1"]');
    const inFrame = (expression: string) =>
        `(() => { const doc = document.querySelector('.preview-frame')?.contentDocument; return doc && doc.querySelector('.welcome') ? ${expression} : null; })()`;
    const color = (selector: string, property: string) => inFrame(`getComputedStyle(doc.querySelector('${selector}'))['${property}']`);
    await page.waitFor(`${color('.welcome', 'color')} === 'rgb(20, 20, 20)'`, 'the mail as written, light even in a dark Vixen');

    await page.click('[data-scheme="apple"]');
    await page.waitFor(`${color('.welcome', 'color')} === 'rgb(200, 200, 200)'`, 'Apple Mail to use the mail’s dark styles');
    expect(await page.eval(color('body', 'backgroundColor')), 'on a dark page').toBe('rgb(30, 30, 30)');
    expect(await page.eval(color('a', 'color')), 'links light enough to read').toBe('rgb(74, 163, 255)');

    await page.click('[data-scheme="gmail"]');
    await page.waitFor(`${color('html', 'filter')}?.includes('invert(1)')`, 'Gmail to invert the mail');
    expect(await page.eval(color('.welcome', 'color')), 'its dark styles ignored').toBe('rgb(20, 20, 20)');

    // The colours stay while the width changes, and the width while the colours change.
    await page.click('[data-device="mobile"]');
    expect(await page.eval<string>(`document.querySelector('.preview-frame').className`)).toContain('mobile');
    expect(await page.eval(color('html', 'filter'))).toContain('invert(1)');
    await page.click('[data-scheme="light"]');
    await page.waitFor(`${color('html', 'filter')} === 'none'`, 'light again');
    expect(await page.eval<string>(`document.querySelector('.preview-frame').className`)).toContain('mobile');
    expect(await page.eval<string>(`document.querySelector('[data-scheme="light"]').getAttribute('aria-pressed')`)).toBe('true');
    expect(await page.clipped('#view-mail')).toEqual([]);
    const tall = await page.eval<string[]>(
        `[...document.querySelectorAll(':is(.detail-tabs, .preview-controls) button')].filter((button) => button.scrollHeight > button.clientHeight + 1).map((button) => button.innerText)`,
    );
    expect(tall, 'every label on one line').toEqual([]);
});

test('storage shows what each task takes, and cleans up only tasks archived over thirty days ago', async () => {
    const daysAgo = (days: number) => new Date(Date.now() - days * 86_400_000).toISOString();
    const archived = [
        archivedTask({ id: 'old', project_id: 'shop', title: 'Last month’s spike', archived: { at: daysAgo(40), work: null } }),
        archivedTask({ id: 'recent', project_id: 'shop', title: 'Yesterday’s fix', archived: { at: daysAgo(1), work: null } }),
    ];
    const page = await open({ archived });
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="storage"]');
    await page.waitFor(`document.querySelector('#storage-sizes')?.innerText.includes('1.5 GB')`, 'the sizes to be measured');
    const rows = await page.eval<string[]>(`[...document.querySelectorAll('#storage-sizes .storage-row .settings-label')].map((label) => label.innerText)`);
    expect(rows, 'largest first').toEqual(['Add a confirmation page after signing up', 'old-checkout', 'Try the new header']);
    expect(await page.text('#storage-sizes')).toContain('All tasks: 1.5 GB');
    expect(await page.text('#storage-sizes')).toContain('50.0 MB');
    expect(await page.text('#storage-sizes')).toContain('Left by a deleted task, with uncommitted changes');
    expect(await page.text('#storage-sizes')).toContain("A task in Vixen's debug build");
    await page.click('[data-reveal-path]');
    expect((await page.calls('reveal_folder')).at(-1)).toEqual({ which: 'worktree', path: '/Users/me/.vixen/worktrees/shop/old-checkout' });

    // Only the leftover can be deleted, after asking; the debug build's task keeps its folder.
    expect(await page.eval<number>(`document.querySelectorAll('[data-delete-leftover]').length`)).toBe(1);
    await page.click('[data-delete-leftover]');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'to be asked first');
    expect(await page.text('#dialog')).toContain('Delete “old-checkout”?');
    await page.clickText('#dialog button', 'Delete');
    await page.waitFor(`window.vixenFake.callsOf('delete_leftover_folder').length === 1`, 'the folder to be deleted');
    expect((await page.calls('delete_leftover_folder'))[0]).toEqual({ path: '/Users/me/.vixen/worktrees/shop/old-checkout' });
    await page.waitFor(`!document.querySelector('#storage-sizes')?.innerText.includes('old-checkout')`, 'the folder to leave the list');

    expect(await page.text('#settings')).toContain('1 archived task is older than 30 days');
    await page.click('[data-clean-up]');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'to be asked first');
    expect(await page.text('#dialog')).toContain('Delete 1 archived task?');
    await page.clickText('#dialog button', 'Delete');
    await page.waitFor(`window.vixenFake.callsOf('clean_up_archived').length === 1`, 'the clean-up');
    expect((await page.calls('clean_up_archived'))[0]).toEqual({ days: 30 });
    await page.waitFor(`document.querySelector('#settings')?.innerText.includes('No archived task is older than 30 days.')`, 'nothing left to clean up');
    expect(await page.eval<boolean>(`document.querySelector('[data-clean-up]').disabled`)).toBe(true);
    expect(await page.clipped('#settings')).toEqual([]);
});

/** Storage open, with tasks archived 40, 20 and 10 days ago, the oldest with work Vixen keeps. */
async function openArchiveCleanUp(scenario: Parameters<typeof open>[0] = {}) {
    const daysAgo = (days: number) => new Date(Date.now() - days * 86_400_000).toISOString();
    const archived = [40, 20, 10].map((days) =>
        archivedTask({ id: `old-${days}`, project_id: 'shop', title: `Archived ${days} days ago`, archived: { at: daysAgo(days), work: null } }),
    );
    const page = await open({ archived, keeps: { 'old-40': 'Its commits aren’t in main or on the remote.' }, ...scenario });
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="storage"]');
    await page.waitFor(`document.querySelector('#storage-sizes')?.innerText.includes('1.5 GB')`, 'the sizes to be measured');
    return page;
}

const ageShown = `document.querySelector('[data-dropdown="delete_archived_after"]').innerText.trim()`;

test('turning on deleting archived tasks says how many go now, and saves only once confirmed', async () => {
    const page = await openArchiveCleanUp();
    const pick = async (days: string) => {
        await page.click('[data-dropdown="delete_archived_after"]');
        await page.click(`[data-pref="delete_archived_after"][data-value="${days}"]`);
    };
    expect(await page.eval(ageShown), 'off by default').toBe('Never');
    expect(await page.calls('clean_up_preview'), 'nothing to look through while it’s off').toHaveLength(0);
    await page.click('[data-dropdown="delete_archived_after"]');
    expect(await page.onTop('[data-pref="delete_archived_after"][data-value="90"]'), 'the last age isn’t cut off').toBe(true);
    await page.click('[data-pref="delete_archived_after"][data-value="7"]');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'to be asked first');
    expect((await page.calls('clean_up_preview'))[0]).toEqual({ days: 7 });
    expect(await page.text('#dialog')).toContain('This deletes 2 archived tasks now');
    expect(await page.text('#dialog')).toContain('1 older task is kept');
    await page.clickText('#dialog button', 'Cancel');
    await page.waitFor(`document.querySelector('#dialog').hidden`, 'the question to close');
    expect(await page.eval(ageShown), 'cancelled, it stays as it was').toBe('Never');
    expect(await page.calls('save_preferences')).toHaveLength(0);

    await pick('14');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'to be asked again');
    expect(await page.text('#dialog')).toContain('This deletes 1 archived task now');
    await page.clickText('#dialog button', 'Delete Automatically');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').at(-1)?.args.preferences.delete_archived_after === '14'`, 'the age to be saved');
    await page.waitFor(`document.querySelector('.clean-up-kept')`, 'the task it keeps');
    expect(await page.text('.clean-up-kept')).toContain('Kept. Its commits aren’t in main or on the remote.');
    expect(await page.text('#settings'), 'the button follows the age').toContain('Archived tasks older than 14 days');
    expect(await page.calls('clean_up_archived'), 'the window deletes nothing itself').toHaveLength(0);
    expect(await page.clipped('#settings')).toEqual([]);

    // Longer, or off again, deletes nothing sooner.
    for (const days of ['60', '']) {
        await pick(days);
        await page.waitFor(`window.vixenFake.callsOf('save_preferences').at(-1)?.args.preferences.delete_archived_after === '${days}'`, 'the age to be saved');
        expect(await page.eval<boolean>(`document.querySelector('#dialog').hidden`), 'without asking').toBe(true);
    }
    await page.waitFor(`!document.querySelector('.clean-up-kept')`, 'nothing to be kept from');

    await page.emit('archive-cleaned-up', { removed: 2, warning: null });
    await page.waitFor(`document.querySelector('#toasts').innerText.includes('Deleted 2 archived tasks.')`, 'to hear how many went');
});

test('a shorter age asks again, and an archive that can’t be counted changes nothing', async () => {
    const page = await openArchiveCleanUp({ preferences: { delete_archived_after: '30' } });
    await page.waitFor(`document.querySelector('.clean-up-kept')`, 'the look through the archive');
    await page.eval(`window.vixenFake.refuse('clean_up_preview', 'Vixen couldn’t look through the archive. Try again.', 1)`);
    expect(await page.eval(ageShown)).toBe('After 30 days');
    await page.click('[data-dropdown="delete_archived_after"]');
    await page.click('[data-pref="delete_archived_after"][data-value="7"]');
    await page.waitFor(`document.querySelector('.toast.error')?.innerText.includes('couldn’t look through the archive')`, 'the count to fail');
    await page.eval(`document.querySelector('.toast.error').remove()`);
    await page.waitFor(`!document.querySelector('#settings').innerText.includes('Looking through the archive')`, 'the row to be itself again');
    expect(await page.eval(ageShown)).toBe('After 30 days');
    expect(await page.eval<boolean>(`document.querySelector('#dialog').hidden`)).toBe(true);
    expect(await page.calls('save_preferences')).toHaveLength(0);

    await page.click('[data-dropdown="delete_archived_after"]');
    await page.click('[data-pref="delete_archived_after"][data-value="7"]');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'to be asked, as seven days is shorter');
    await page.clickText('#dialog button', 'Cancel');
    await page.waitFor(`document.querySelector('#dialog').hidden`, 'the question to close');
    expect(await page.eval(ageShown)).toBe('After 30 days');
    expect(await page.calls('save_preferences')).toHaveLength(0);
});

test('two snapshots taken at once each show on their own database until done', async () => {
    const page = await open({ databases: true });
    await openServices(page);
    await page.click('[data-databases="mysql"]');
    await page.waitFor(`document.querySelector('[data-snapshot="blog"]')`, 'MySQL’s databases');
    await drawerStill(page);
    await page.eval(`window.vixenFake.hold('take_snapshot')`);
    await page.click('[data-snapshot="shop"]');
    await page.click('[data-snapshot="blog"]');
    await page.waitFor(`window.vixenFake.callsOf('take_snapshot').length === 2`, 'both snapshots to start');
    expect(await page.eval<string[]>(`[...document.querySelectorAll('#db-list .db-detail')].map((detail) => detail.innerText)`)).toEqual([
        'Taking a snapshot…',
        'Taking a snapshot…',
    ]);
    await page.click('[data-snapshot="shop"]');
    expect(await page.calls('take_snapshot'), 'a busy database takes no second snapshot').toHaveLength(2);
    await page.eval(`window.vixenFake.release('take_snapshot')`);
    await page.waitFor(`!document.querySelector('#db-list [data-snapshot]:disabled')`, 'both to finish');
});

test('a database list that arrives after another server’s drawer opened stays out of it', async () => {
    const page = await open({ databases: true });
    await openServices(page);
    await page.eval(`window.vixenFake.hold('list_databases')`);
    await page.click('[data-databases="mysql"]');
    await drawerStill(page);
    await page.click('#db-close');
    await drawerStill(page);
    await page.click('[data-databases="postgres"]');
    await page.waitFor(`window.vixenFake.callsOf('list_databases').length === 2`, 'both lists to be asked for');
    await page.eval(`window.vixenFake.release('list_databases', true)`);
    await page.waitFor(`document.querySelector('[data-snapshot="analytics"]')`, 'PostgreSQL’s databases');
    await drawerStill(page);
    await page.eval(`window.vixenFake.hold('take_snapshot')`);
    await page.click('[data-snapshot="analytics"]');
    await page.waitFor(`window.vixenFake.callsOf('take_snapshot').length === 1`, 'the snapshot to start');
    expect(await page.eval<string[]>(`[...document.querySelectorAll('#db-list .db-name')].map((name) => name.innerText)`)).toEqual(['analytics']);
    await page.eval(`window.vixenFake.release('take_snapshot')`);
    await page.waitFor(`!document.querySelector('#db-list [data-snapshot]:disabled')`, 'the snapshot to finish');
});

test('installed services come before the ones to install, and each has a menu with the rest of what it does', async () => {
    const page = await open({}, { width: 1000, height: 700 });
    await openServices(page);
    await page.waitFor(`document.querySelector('.service-card')`, 'the services');
    expect(await page.eval<string[]>(`[...document.querySelectorAll('#service-groups h2')].map((title) => title.innerText)`)).toEqual(['Installed', 'Available']);
    expect(await page.text('#services-subtitle')).toBe('1 of 1 running');
    expect(await page.text('[data-service="redis"]'), 'what it is for').toContain('Cache, sessions and queues');
    expect(await page.eval<boolean>(`document.querySelector('#start-all').disabled`), 'nothing left to start').toBe(true);

    const mysql = (await page.eval<{ id: string }[]>(`window.__TAURI__.core.invoke('list_services')`)).find((service) => service.id === 'mysql');
    await page.emit('service-changed', { ...mysql, status: { state: 'error', message: 'Port 3306 is already in use.' }, autostart: true, addable: ['8.0'] });
    await page.waitFor(`document.querySelector('.service-error')?.innerText === 'Port 3306 is already in use.'`, 'what went wrong');
    expect(await page.clipped('#view-services')).toEqual([]);

    await page.click('[data-service-menu="mysql"]');
    await page.waitFor(`document.querySelector('.context-menu')?.innerText.includes('Add MySQL 8.0')`, 'the menu');
    await page.clickText('.context-menu button', 'Start with Vixen');
    await page.waitFor(`window.vixenFake.callsOf('set_service_autostart').length === 1`, 'the change');
    expect(await page.calls('set_service_autostart')).toEqual([{ id: 'mysql', autostart: false }]);
});

test('a service stops, starts and installs from its row, and the page keeps count', async () => {
    const page = await open();
    await openServices(page);
    await page.click('[data-toggle="mysql"]');
    await page.waitFor(`document.querySelector('[data-service="mysql"]').innerText.includes('Stopped')`, 'MySQL to stop');
    expect(await page.text('#services-subtitle')).toBe('0 of 1 running');
    expect(await page.eval<boolean>(`document.querySelector('#stop-all').disabled`), 'nothing left to stop').toBe(true);

    await page.click('[data-toggle="mysql"]');
    await page.waitFor(`document.querySelector('[data-service="mysql"]').innerText.includes('Running')`, 'MySQL to start');
    await page.click('[data-install="redis"]');
    await page.waitFor(`document.querySelector('[data-toggle="redis"]')`, 'Redis to be installed');
    expect(await page.text('#services-subtitle')).toBe('1 of 2 running');
});

test('a server without databases says to create one', async () => {
    const page = await open();
    await openServices(page);
    await page.click('[data-databases="mysql"]');
    await page.waitFor(`document.querySelector('#db-list .empty')`, 'the empty list');
    expect(await page.text('#db-list')).toBe('No databases yet. Create one for your app.');
});

test('S3 storage gives an app its .env lines and gets a new bucket', async () => {
    const page = await open({ storage: true });
    await openServices(page);
    await page.waitFor(`document.querySelector('[data-new-bucket="s3"]')`, 'the S3 card');
    expect(await page.clipped('.service-card[data-service="s3"]')).toEqual([]);

    await page.click('[data-new-bucket="s3"]');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'the dialog');
    await page.type(' photos ');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('create_database').length === 1`, 'the bucket to be made');
    expect(await page.calls('create_database')).toEqual([{ id: 's3', name: 'photos' }]);

    await page.click('[data-env="s3"]');
    await page.waitFor(`document.querySelector('#dialog-body')?.innerText.includes('AWS_SECRET_ACCESS_KEY=s3cret')`, 'its .env lines');
});

test('a service’s port and the outgoing server’s port are only saved when they are ports', async () => {
    const page = await open();
    await openServices(page);
    // Its port can only change while it's stopped.
    const mysql = (await page.eval<{ id: string }[]>(`window.__TAURI__.core.invoke('list_services')`)).find((service) => service.id === 'mysql');
    await page.emit('service-changed', { ...mysql, status: { state: 'stopped' } });
    await page.waitFor(`document.querySelector('[data-service="mysql"]').innerText.includes('Stopped')`, 'MySQL to stop');
    await page.click('[data-port="mysql"]');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'the port dialog');
    await page.eval(`document.querySelector('#dialog-body input').value = ''`);
    await page.clickText('#dialog-actions button', 'Save');
    await page.waitFor(`document.querySelector('.toast.error')?.innerText.includes('Use a port between 1024 and 65535.')`, 'the port to be refused');
    await page.click('[data-port="mysql"]');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'the port dialog again');
    await page.eval(`document.querySelector('#dialog-body input').value = '3307'`);
    await page.clickText('#dialog-actions button', 'Save');
    await page.waitFor(`window.vixenFake.callsOf('set_service_port').length === 1`, 'the port to be saved');
    expect(await page.calls('set_service_port')).toEqual([{ id: 'mysql', port: 3307 }]);

    await page.eval(`document.querySelectorAll('.toast.error').forEach((toast) => toast.remove())`);
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="mail"]');
    await page.click('#relay-form input[name="host"]');
    await page.type('smtp.example.com');
    await page.eval(`document.querySelector('#relay-form input[name="port"]').value = '99999'`);
    await page.click('#relay-form button[type="submit"]');
    await page.waitFor(`document.querySelector('.toast.error')?.innerText.includes('Use a port between 1 and 65535')`, 'the relay port to be refused');
    expect(await page.calls('save_relay')).toEqual([]);
    await page.eval(`document.querySelectorAll('.toast.error').forEach((toast) => toast.remove())`);
    await page.eval(`document.querySelector('#relay-form input[name="port"]').value = '25'`);
    await page.click('#relay-form button[type="submit"]');
    await page.waitFor(`window.vixenFake.callsOf('save_relay').length === 1`, 'the outgoing server to be saved');
    expect(((await page.calls('save_relay'))[0] as { relay: { port: number } }).relay.port).toBe(25);
    await page.eval(`document.querySelectorAll('.toast.error').forEach((toast) => toast.remove())`);
});

test('Refresh in the MongoDB browser stays on the page of documents shown', async () => {
    const page = await open({ browsable: true });
    await openServices(page);
    await page.click('[data-browse="mongodb"]');
    await page.waitFor(`getComputedStyle(document.querySelector('#browse-drawer')).transform === 'none'`, 'the drawer to slide in');
    await page.waitFor(`document.querySelector('#browse-items')?.innerText.includes('orders')`, 'the collections');
    await page.click('[data-item="orders"]');
    await page.waitFor(`document.querySelector('#browse-page')?.innerText === '1–50 of 120'`, 'the first page');
    await page.clickText('#browse-view button', 'Next');
    await page.waitFor(`document.querySelector('#browse-page')?.innerText === '51–100 of 120'`, 'the next page');
    const before = (await page.calls('mongo_documents')).length;
    await page.click('#browse-refresh');
    await page.waitFor(`window.vixenFake.callsOf('mongo_documents').length > ${before}`, 'the documents to load again');
    await page.waitFor(`document.querySelector('#browse-page')?.innerText === '51–100 of 120'`, 'the same page after Refresh');
});

test('Redis shows its databases 0 to 15 with the task each belongs to, their keys and values, and MongoDB its documents a page at a time', async () => {
    const owner = agent({
        id: 'owner',
        project_id: 'shop',
        title: 'Speed up checkout',
        branch: 'vixen/speed-up-checkout',
        env: { port: 8102, database: null, redis_db: 3, mail_user: null, changed: [] },
    });
    const page = await open({ browsable: true, agents: [owner] });
    await openServices(page);
    await page.click('[data-browse="redis"]');
    await page.waitFor(`getComputedStyle(document.querySelector('#browse-drawer')).transform === 'none'`, 'the drawer to slide in');
    await page.waitFor(`document.querySelector('#browse-items')?.innerText.includes('greeting')`, 'the keys of the first database with any');
    const databases = await page.eval<string[]>(`[...document.querySelectorAll('#browse-places [data-place]')].map((row) => row.innerText.replace(/\\n/g, ' · '))`);
    expect(databases).toHaveLength(16);
    const heights = await page.eval<number[]>(`[...document.querySelectorAll('#browse-places [data-place]')].map((row) => Math.round(row.getBoundingClientRect().height))`);
    expect(new Set(heights).size, `empty databases are dimmed, not laid out differently: ${heights.join(', ')}`).toBe(1);
    expect(databases[3]).toBe('Database 3 · 3 keys · Speed up checkout');
    expect(await page.eval<string>(`document.querySelector('#browse-places .selected').dataset.place`), 'the first database with keys').toBe('0');
    await page.click('[data-place="3"]');
    await page.waitFor(`document.querySelector('#browse-items')?.innerText.includes('session:abc')`, 'database 3’s keys');
    expect(await page.text('#browse-items')).toContain('String · Expires in 10 min');

    await page.click(`[data-item="${btoa('session:abc')}"]`);
    await page.waitFor(`document.querySelector('#browse-view .browse-text')`, 'the value');
    expect(await page.text('#browse-view .browse-text'), 'JSON is laid out').toBe('{\n  "user": 1,\n  "cart": [\n    42\n  ]\n}');
    await page.click(`[data-item="${btoa('user:1')}"]`);
    await page.waitFor(`document.querySelector('#browse-view .browse-table')`, 'the hash');
    expect(await page.text('#browse-view .browse-table')).toBe('Field\tValue\nname\tAda\nplan\tpro');
    expect(await page.calls('redis_value')).toEqual([
        { id: 'redis', db: 3, key: btoa('session:abc') },
        { id: 'redis', db: 3, key: btoa('user:1') },
    ]);

    await page.click('#browse-filter');
    await page.type('user:*');
    await page.waitFor(`document.querySelectorAll('#browse-items [data-item]').length === 1`, 'the pattern to narrow the keys');
    expect((await page.calls('redis_keys')).at(-1)).toEqual({ id: 'redis', db: 3, pattern: 'user:*' });
    expect(await page.clipped('#browse-drawer')).toEqual([]);
    await page.click('#browse-close');
    await page.waitFor(`document.querySelector('#browse-drawer').getBoundingClientRect().left >= innerWidth`, 'the drawer to slide away');

    await page.click('[data-browse="mongodb"]');
    await page.waitFor(`getComputedStyle(document.querySelector('#browse-drawer')).transform === 'none'`, 'the drawer to slide in');
    await page.waitFor(`document.querySelector('#browse-items')?.innerText.includes('orders')`, 'the collections');
    expect(await page.eval<boolean>(`document.querySelector('#browse-filter-row').hidden`), 'MongoDB has no key pattern').toBe(true);
    await page.click('[data-item="orders"]');
    await page.waitFor(`document.querySelector('#browse-page')?.innerText === '1–50 of 120'`, 'the first page');
    expect(await page.eval<number>(`document.querySelectorAll('#browse-view .browse-document').length`)).toBe(50);
    await page.clickText('#browse-view button', 'Next');
    await page.waitFor(`document.querySelector('#browse-page')?.innerText === '51–100 of 120'`, 'the next page');
    expect(await page.text('#browse-view .browse-document')).toContain('"number": 51');
    expect((await page.calls('mongo_documents')).at(-1)).toEqual({ id: 'mongodb', db: 'shop', collection: 'orders', skip: 50 });
});

test('a quick tool call never flashes in the status line, and a long one shows once it has lasted', async () => {
    const busy = agent({ id: 'busy', project_id: 'shop', title: 'Fix the cart', branch: 'vixen/fix-the-cart', base_commit: 'abc123', status: 'working', running: true });
    const transcript: Entry[] = [
        { kind: 'user', text: 'Fix the cart.' },
        { kind: 'thinking', text: '', duration_ms: 0, live: true },
    ];
    const page = await open({ agents: [busy], transcripts: { busy: transcript } }, { width: 1000, height: 700 });
    await openTask(page, 'busy');
    await page.waitFor(`document.querySelector('.status-activity')?.innerText === 'Thinking…'`, 'the status line to say it thinks');
    // Everything the line and the card say from now on, and whether the spinner is ever drawn again.
    await page.eval(`(() => {
        window.said = [];
        const note = () => window.said.push(document.querySelector('.status-activity')?.innerText + ' | ' + document.querySelector('.task-card[data-agent="busy"] .task-activity')?.innerText);
        new MutationObserver(note).observe(document.querySelector('#status-line'), { childList: true, subtree: true, characterData: true });
        new MutationObserver(note).observe(document.querySelector('.task-list'), { childList: true, subtree: true, characterData: true });
        document.querySelector('#status-line .spinner').dataset.marker = 'kept';
    })()`);

    const read: Entry = { kind: 'tool', id: 't1', name: 'Read', summary: 'cart.ts', input: { file_path: 'cart.ts' }, output: null, is_error: false };
    await page.emit('agent-entry', { agent_id: 'busy', index: 1, entry: { kind: 'thinking', text: '', duration_ms: 2_000, live: false } });
    await page.emit('agent-entry', { agent_id: 'busy', index: 2, entry: { kind: 'assistant', text: 'Now the cart:' } });
    await page.emit('agent-entry', { agent_id: 'busy', index: 3, entry: read });
    await page.emit('agent-entry', { agent_id: 'busy', index: 3, entry: { ...read, output: 'export const cart = [];' } });
    await page.emit('agent-entry', { agent_id: 'busy', index: 4, entry: { kind: 'thinking', text: '', duration_ms: 0, live: true } });
    await sleep(800);
    const said = await page.eval<string[]>('window.said');
    expect(
        said.filter((line) => /Reading|Writing/.test(line)),
        'a call that answered at once, and a few words between calls, never show',
    ).toEqual([]);

    const tests: Entry = { kind: 'tool', id: 't2', name: 'Bash', summary: 'npm test', input: { command: 'npm test' }, output: null, is_error: false };
    await page.emit('agent-entry', { agent_id: 'busy', index: 4, entry: { kind: 'thinking', text: '', duration_ms: 1_000, live: false } });
    await page.emit('agent-entry', { agent_id: 'busy', index: 5, entry: tests });
    await page.waitFor(`document.querySelector('.status-activity')?.innerText === 'Running npm test…'`, 'a call that goes on to show');
    await page.waitFor(`document.querySelector('.task-card[data-agent="busy"] .task-activity')?.innerText === 'Running npm test…'`, 'the card to say it too');
    expect(await page.eval<string>(`document.querySelector('#status-line .spinner').dataset.marker`), 'the spinner keeps turning').toBe('kept');
});

test('a working agent says what it is doing in the status line alone, and its thoughts open to their text', async () => {
    const busy = agent({
        id: 'busy',
        project_id: 'shop',
        title: 'Make the tests pass',
        branch: 'vixen/make-the-tests-pass',
        base_commit: 'abc123',
        status: 'working',
        running: true,
    });
    const command: Entry = { kind: 'tool', id: 't1', name: 'Bash', summary: 'npm test', input: { command: 'npm test' }, output: null, is_error: false };
    const transcript: Entry[] = [
        { kind: 'user', text: 'Make the tests pass.' },
        { kind: 'thinking', text: 'The failing test is in **cart.test.js**.', duration_ms: 12_000, live: false },
        { kind: 'assistant', text: 'Running the tests first.' },
        command,
    ];
    const page = await open({ agents: [busy], transcripts: { busy: transcript } }, { width: 1000, height: 700 });
    await openTask(page, 'busy');

    // The status line and the task list say what it does; the conversation doesn't say it twice.
    await page.waitFor(`document.querySelector('.status-activity')?.innerText === 'Running npm test…'`, 'the status line to name the command');
    expect(await page.text('#status-line')).toContain('1 tool call');
    expect(await page.visible('#status-line [data-action="stop"]')).toBe(true);
    await page.waitFor(`document.querySelector('.task-card[data-agent="busy"] .task-activity')?.innerText === 'Running npm test…'`, 'the card to say it too');
    expect(await page.text('.tool-group'), 'only the group, not the running call').toBe('Used a tool\nBash');
    expect(await page.eval<number>(`document.querySelectorAll('#agent-body .spinner').length`), 'no spinner besides the status line’s').toBe(0);
    await page.waitFor(`/^[1-9]\\d*s$/.test(document.querySelector('#status-elapsed')?.textContent ?? '')`, 'the step’s time to count up');

    // A thought is one quiet row that opens to its text.
    expect(await page.text('.block.thought')).toBe('Thought for 12s');
    await page.click('.block.thought .thought-row');
    await page.waitFor(`document.querySelector('.thought-text')?.innerText.includes('cart.test.js')`, 'the thought to open');

    // Updates change only what changed: the user's message stays the same element.
    // A call that ends leaves its group as it was, so nothing flashes in and out.
    await page.eval(`document.querySelector('.message-user').dataset.marker = 'kept'`);
    await page.eval(`document.querySelector('.tool-group').dataset.marker = 'kept'`);
    await page.emit('agent-entry', { agent_id: 'busy', index: 3, entry: { ...command, output: '1 failing' } });
    await page.waitFor(`document.querySelector('.status-activity')?.innerText === 'Thinking…'`, 'it to think again');
    expect(await page.eval<string>(`document.querySelector('.tool-group').dataset.marker`)).toBe('kept');
    // A thought being written is the status line's alone; it joins the conversation once it ends.
    await page.emit('agent-entry', { agent_id: 'busy', index: 4, entry: { kind: 'thinking', text: '', duration_ms: 0, live: true } });
    await page.waitFor(`document.querySelector('#status-line')?.innerText.includes('Thinking…')`, 'the status line to say it thinks');
    expect(await page.eval<boolean>(`document.querySelector('#agent-body').innerText.includes('Thinking')`), 'no second “Thinking…”').toBe(false);
    expect(await page.eval<string>(`document.querySelector('.tool-group').dataset.marker`), 'the group stays put').toBe('kept');
    await page.emit('agent-entry', { agent_id: 'busy', index: 4, entry: { kind: 'thinking', text: '', duration_ms: 3_000, live: false } });
    await page.waitFor(`document.querySelector('.tool-group')?.innerText.includes('Used a tool')`, 'the group to stay');
    await page.emit('agent-entry', { agent_id: 'busy', index: 5, entry: { kind: 'assistant', text: 'Fixed the' } });
    await page.waitFor(`document.querySelector('.status-activity')?.innerText === 'Writing…'`, 'it to be writing');
    expect(await page.eval<string>(`document.querySelector('.message-user').dataset.marker`)).toBe('kept');
    await page.waitFor(`document.querySelector('.task-card[data-agent="busy"] .task-activity')?.innerText === 'Writing…'`, 'the card to follow');

    // Done: no activity, and the timer stops.
    await page.emit('agent-changed', { ...busy, status: 'idle', running: false });
    await page.waitFor(`!document.querySelector('.status-activity')`, 'the activity to go');
    expect(await page.visible('.task-card[data-agent="busy"] .task-activity')).toBe(false);
});

test('while the agent writes, the reader can scroll up and stay there, and its reply gets Copy once done', async () => {
    const busy = agent({ id: 'busy', project_id: 'shop', title: 'Explain the cart', status: 'working', running: true });
    const long = Array.from({ length: 60 }, (_, line) => `Line ${line} of what came before.`).join('\n\n');
    const transcript: Entry[] = [
        { kind: 'user', text: 'Explain the cart.' },
        { kind: 'assistant', text: long },
        { kind: 'user', text: 'And the checkout?' },
        { kind: 'assistant', text: 'The checkout' },
    ];
    const page = await open({ agents: [busy], transcripts: { busy: transcript } }, { width: 1000, height: 600 });
    await openTask(page, 'busy');
    const fromBottom = `(() => { const body = document.querySelector('#agent-body'); return body.scrollHeight - body.scrollTop - body.clientHeight; })()`;
    await page.waitFor(`${fromBottom} < 2`, 'the conversation to open at its newest words');
    expect(await page.eval<number>(`document.querySelectorAll('.message-assistant:last-child .message-copy').length`), 'no Copy on the reply being written').toBe(0);

    // Scroll the conversation the way the reader does: a wheel turn, then the scroll it makes.
    const scrollTo = (top: string, deltaY: number) =>
        page.eval(`new Promise((done) => {
            const body = document.querySelector('#agent-body');
            body.addEventListener('scroll', () => done(true), { once: true });
            body.dispatchEvent(new WheelEvent('wheel', { deltaY: ${deltaY}, bubbles: true }));
            body.scrollTop = ${top};
        })`);
    // A small scroll up, well inside where Vixen used to pull the reader back.
    await scrollTo('body.scrollTop - 40', -40);
    for (const [index, text] of ['The checkout takes', 'The checkout takes the cart', 'The checkout takes the cart and pays.'].entries()) {
        await page.emit('agent-entry', { agent_id: 'busy', index: 3, entry: { kind: 'assistant', text } });
        await page.waitFor(`document.querySelector('.message-assistant:last-child')?.innerText.includes(${JSON.stringify(text)})`, `words ${index} to show`);
    }
    expect(await page.eval<number>(fromBottom), 'the reader stays where they scrolled').toBeGreaterThan(30);

    // Back at the bottom, it follows again.
    await scrollTo('body.scrollHeight', 40);
    await page.emit('agent-entry', { agent_id: 'busy', index: 3, entry: { kind: 'assistant', text: `The checkout takes the cart and pays.\n\n${long}` } });
    await page.waitFor(`${fromBottom} < 2`, 'the conversation to follow the new words');

    await page.emit('agent-changed', { ...busy, status: 'idle', running: false });
    await page.waitFor(`document.querySelectorAll('.message-assistant:last-child .message-copy').length === 1`, 'the finished reply to get its Copy button');
});

test('a conversation opens at its newest words, also once its pictures load, and an arrow leads back there from far up', async () => {
    const shared = agent({ id: 'shared', project_id: 'shop', title: 'Fix the header', status: 'idle' });
    const long = Array.from({ length: 80 }, (_, line) => `Line ${line} of the reply.`).join('\n\n');
    const transcript: Entry[] = [
        { kind: 'user', text: 'The header overlaps.', images: ['/attachments/shared/header.png'] },
        { kind: 'assistant', text: long },
        { kind: 'user', text: 'And here.', images: ['/attachments/shared/footer.png'] },
    ];
    const page = await open({ agents: [shared], transcripts: { shared: transcript } }, { width: 1000, height: 600 });
    await openTask(page, 'shared');
    const fromBottom = `(() => { const body = document.querySelector('#agent-body'); return body.scrollHeight - body.scrollTop - body.clientHeight; })()`;
    const picturesLoaded = `[...document.querySelectorAll('.message-image')].length === 2 && [...document.querySelectorAll('.message-image')].every((image) => image.naturalWidth > 0)`;
    await page.waitFor(picturesLoaded, 'the pictures');
    await page.waitFor(`${fromBottom} < 2`, 'the newest words, under the pictures');
    expect(await page.visible('#to-latest'), 'no arrow at the bottom').toBe(false);

    // Less room, as when the finish bar appears.
    await page.eval(`document.querySelector('#finish-bar').style.height = '90px'`);
    await page.waitFor(`document.querySelector('#finish-bar').offsetHeight === 90 && ${fromBottom} < 2`, 'it to stay at the newest words');

    await page.eval(`document.querySelector('#agent-body').scrollTop -= 100`);
    await page.waitFor(`${fromBottom} > 90`, 'a short scroll up');
    expect(await page.visible('#to-latest'), 'no arrow close to the bottom').toBe(false);
    await page.eval(`document.querySelector('#agent-body').scrollTop = 0`);
    await page.waitFor(`!document.querySelector('#to-latest').hidden`, 'the arrow');
    // The room changing again leaves a reader who scrolled up where they are.
    await page.eval(`new Promise((done) => {
        document.querySelector('#finish-bar').style.height = '';
        requestAnimationFrame(() => requestAnimationFrame(() => done(true)));
    })`);
    expect(await page.eval<number>(`document.querySelector('#agent-body').scrollTop`), 'the reader stays put').toBe(0);

    await page.click('#to-latest');
    await page.waitFor(`${fromBottom} < 2 && document.querySelector('#to-latest').hidden`, 'the newest words again');
});

test('a project’s check is set in its settings, says when it runs, and a failure reads as the check’s', async () => {
    const busy = agent({ id: 'busy', project_id: 'shop', title: 'Fix the cart', branch: 'vixen/fix-the-cart', base_commit: 'abc123', status: 'working', running: true });
    const check: Entry = { kind: 'tool', id: 'c1', name: 'Check', summary: 'npm test', input: { command: 'npm test' }, output: null, is_error: false };
    const transcript: Entry[] = [{ kind: 'user', text: 'Fix the cart.' }, { kind: 'assistant', text: 'Fixed it.' }, check];
    const page = await open({ agents: [busy], transcripts: { busy: transcript } }, { width: 1100, height: 800 });
    await openTask(page, 'busy');
    await page.waitFor(`document.querySelector('.status-activity')?.innerText === 'Checking with npm test…'`, 'the status line to say the check runs');

    await page.emit('agent-entry', { agent_id: 'busy', index: 2, entry: { ...check, output: '1 failing\nExit code 1.', is_error: true } });
    await page.emit('agent-entry', {
        agent_id: 'busy',
        index: 3,
        entry: {
            kind: 'user',
            text: "[Check] The project's check `npm test` failed after your turn (try 1 of 3). Its output:\n\n```\n1 failing\n```\n\nFix what it reports, then finish your turn.",
        },
    });
    await page.waitFor(`document.querySelector('.message-report')?.innerText.includes('From the check')`, 'the failure to show as the check’s');
    expect(await page.text('.message-report')).not.toContain('[Check]');

    await page.click('[data-action="project-settings"]');
    await page.waitFor(`!!document.querySelector('#ps-check')`, 'the project settings to open');
    await page.click('[data-ps-section="git"]');
    expect(await page.eval<string>(`document.querySelector('#ps-check-tries').value`), 'three tries unless changed').toBe('3');
    // The check guessed from the project's runner is offered, and taken with one click.
    expect(await page.text('#ps-check-offer')).toContain('npm test -- --run --maxWorkers=$VIXEN_TEST_PROCESSES');
    await page.click('#ps-check-use');
    expect(await page.eval<string>(`document.querySelector('#ps-check').value`)).toBe('npm test -- --run --maxWorkers=$VIXEN_TEST_PROCESSES');
    expect(await page.eval<boolean>(`!document.querySelector('#ps-check-offer')`), 'no longer offered once taken').toBe(true);
    expect(await page.eval<boolean>(`document.getElementById('dialog').hidden`), 'the dialog stays open').toBe(false);
    await page.eval(`document.querySelector('#ps-check').value = 'npm run lint\\nnpm test'`);
    // Halfway down a form that scrolls, the menu still shows whole.
    await page.openMenu('ps-check-tries');
    expect(await page.menuOffset(), 'the menu opens right at its button').toEqual({ left: 0, gap: 4 });
    for (const tries of ['1', '10']) expect(await page.onTop(`.select-menu.open [data-select-value="${tries}"]`), `${tries} isn’t cut off`).toBe(true);
    await page.press('Escape');
    await page.pick('ps-check-tries', '5');
    expect(await page.text('#ps-check-tries-label')).toBe('5 times');
    expect(await page.clipped('#dialog')).toEqual([]);
    await page.clickText('#dialog button', 'Save');
    await page.waitFor(`window.vixenFake.callsOf('save_project_settings').length === 1`, 'the settings to be saved');
    const [saved] = await page.calls('save_project_settings');
    expect(saved.settings).toMatchObject({ check_command: 'npm run lint\nnpm test', check_tries: 5 });
});

test('a project picks the snapshot its new tasks start with, and a task shows how far the copy is', async () => {
    const pick = { service: 'postgres', database: 'shop', snapshot: '1765880000000.dump' };
    const older = { ...pick, snapshot: '1765000000000.dump' };
    const step = (summary: string, output: string | null): Entry => ({ kind: 'tool', id: 'setup-database', name: 'Setup', summary, input: {}, output, is_error: false });
    const page = await open({
        agents: [agent({ id: 'filling', project_id: 'shop', title: 'Add a checkout page', status: 'preparing', base_commit: '' })],
        transcripts: { filling: [step('Database from the snapshot of shop', null)] },
        startSnapshots: {
            service: 'PostgreSQL',
            snapshots: [
                { pick, taken_at: '2025-12-16T10:13:20+00:00', size: 1_288_490_189 },
                { pick: older, taken_at: '2025-12-06T05:46:40+00:00', size: 734_003_200 },
            ],
        },
    });
    await page.click('[data-project-settings="shop"]');
    await page.click('[data-ps-section="app"]');
    expect(await page.visible('#ps-snapshot-row'), 'only for tasks with a database of their own').toBe(false);
    await page.clickText('.field-label', 'Own database for each agent');
    await page.waitFor(`document.querySelector('#ps-snapshot-row').offsetParent`, 'the snapshots to pick from');
    expect(await page.text('#ps-snapshot-label'), 'off unless picked').toBe('None');
    await page.pick('ps-snapshot', 'postgres/shop/1765880000000.dump');
    expect(await page.text('#ps-snapshot-label')).toContain('1.2 GB');
    expect(await page.clipped('#dialog')).toEqual([]);
    await page.clickText('#dialog button', 'Save');
    await page.waitFor(`window.vixenFake.callsOf('save_project_settings').length === 1`, 'the settings to be saved');
    expect((await page.calls('save_project_settings'))[0]?.settings).toMatchObject({ own_database: true, start_snapshot: pick });

    await openTask(page, 'filling');
    await page.waitFor(`document.querySelector('#status-line').innerText.includes('Database from the snapshot of shop…')`, 'the copy to show as under way');
    const far = step('Database from the snapshot of shop · loading it once for all tasks, 45%', null);
    await page.emit('agent-entry', { agent_id: 'filling', index: 0, entry: far });
    await page.waitFor(`document.querySelector('#status-line').innerText.includes('45%')`, 'how far it is');
    expect(await page.clipped('#status-line')).toEqual([]);
    await page.emit('agent-entry', { agent_id: 'filling', index: 0, entry: step('Database from the snapshot of shop', 'Done.') });
    await page.waitFor(`document.querySelector('#status-line').innerText.includes('Setting up the worktree…')`, 'the rest of the setup');
});

test('a plan reads as Markdown and is approved in the mode picked, edited, or sent back with what should change', async () => {
    const planning = agent({
        id: 'planning',
        project_id: 'shop',
        title: 'Add a newsletter signup',
        branch: 'vixen/add-a-newsletter-signup',
        base_commit: '',
        looking: true,
        status: 'needs_you',
        pending_permissions: 1,
        permission_mode: 'plan',
    });
    const plan: Entry = {
        kind: 'permission',
        request_id: 'p1',
        tool_name: 'ExitPlanMode',
        summary: 'Handed you its plan',
        input: { plan: '## Newsletter\n\n1. Add a **signup form** to the footer.\n2. Store addresses in `subscribers`.' },
        decision: null,
    };
    const page = await open({ agents: [planning], transcripts: { planning: [{ kind: 'user', text: 'Add a newsletter signup.' }, plan] } }, { width: 1000, height: 700 });
    await openTask(page, 'planning');
    await page.waitFor(`document.querySelector('[data-plan-approve="p1"]')`, 'the plan');
    expect(await page.text('.plan-card .plan-text h4'), 'the plan is Markdown').toBe('Newsletter');
    expect(await page.text('.plan-card .plan-text strong')).toBe('signup form');
    expect(await page.text('.plan-modes'), 'it never stays in Plan').not.toContain('Plan');
    expect(await page.text('.plan-modes button.active'), 'the Settings page’s mode comes first').toBe('Auto');
    expect(await page.clipped('#agent-main')).toEqual([]);
    expect(await page.hardToRead('.plan-card')).toEqual([]);
    expect(await page.overflowsSideways()).toBe(false);
    const [card, approve] = [await page.box('.plan-card'), await page.box('[data-plan-approve="p1"]')];
    expect(approve.x + approve.width, 'Approve sits inside the card').toBeLessThanOrEqual(card.x + card.width);

    // Keep Planning needs a word on what should change; Enter in the box sends it.
    await page.click('[data-plan-revise="p1"]');
    expect(await page.calls('revise_plan')).toEqual([]);
    await page.click('[data-plan-feedback="p1"]');
    await page.type('Also send a welcome mail.');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('revise_plan').length === 1`, 'the plan to be sent back');
    expect((await page.calls('revise_plan'))[0]).toEqual({ id: 'planning', requestId: 'p1', feedback: 'Also send a welcome mail.' });
    expect(await page.calls('send_message'), 'it is no message to the agent').toEqual([]);

    await page.emit('agent-entry', { agent_id: 'planning', index: 1, entry: { ...plan, decision: false, review: { answer: 'revised', feedback: 'Also send a welcome mail.' } } });
    await page.waitFor(`!document.querySelector('[data-plan-approve="p1"]')`, 'the first plan to be answered');
    expect(await page.text('.plan-card')).toContain('Sent back');
    expect(await page.text('.plan-card')).toContain('Also send a welcome mail.');

    // The new plan: pick a mode, edit it, approve.
    const second: Entry = { ...plan, request_id: 'p2', input: { plan: '1. Add the form.\n2. Send a welcome mail.' } };
    await page.emit('agent-entry', { agent_id: 'planning', index: 2, entry: second });
    await page.waitFor(`document.querySelector('[data-plan-approve="p2"]')`, 'the new plan');
    await page.click('[data-plan-mode="acceptEdits"][data-plan-request="p2"]');
    await page.waitFor(`document.querySelector('[data-plan-mode="acceptEdits"]')?.classList.contains('active')`, 'the mode to be picked');
    await page.click('[data-plan-toggle-edit="p2"]');
    await page.waitFor(`document.activeElement?.matches('[data-plan-edit="p2"]')`, 'the plan to open for editing');
    await page.press('Enter');
    await page.type('3. Thank them on the page.');
    expect(await page.calls('revise_plan'), 'Enter in the plan is a new line').toHaveLength(1);
    await page.click('[data-plan-approve="p2"]');
    await page.waitFor(`window.vixenFake.callsOf('approve_plan').length === 1`, 'the approval to be sent');
    const [approval] = await page.calls('approve_plan');
    expect(approval).toMatchObject({ id: 'planning', requestId: 'p2', mode: 'acceptEdits' });
    expect(String(approval.plan)).toContain('3. Thank them on the page.');

    await page.emit('agent-entry', { agent_id: 'planning', index: 2, entry: { ...second, decision: true, review: { answer: 'approved', mode: 'acceptEdits', edited: true } } });
    await page.emit('agent-changed', { ...planning, status: 'working', pending_permissions: 0, permission_mode: 'acceptEdits' });
    await page.waitFor(`!document.querySelector('[data-plan-approve="p2"]')`, 'the buttons to go');
    expect(await page.text('#agent-main')).toContain('Approved as you edited it · Accept edits');
});

test('an agent’s question is answered by picking an option, with a note, and sent once', async () => {
    const asking = agent({ id: 'asking', project_id: 'shop', title: 'Take card payments', base_commit: 'abc123', status: 'needs_you', pending_permissions: 1 });
    const options = [
        { label: 'Stripe', description: 'The most documentation, and the highest fees for Belgian cards.' },
        { label: 'Mollie', description: 'Bancontact without extra work.' },
    ];
    const question: Entry = {
        kind: 'permission',
        request_id: 'q1',
        tool_name: 'ask_user',
        summary: 'Which payment provider?',
        input: { question: 'Which **payment provider** should the shop use?', options, multiple: false },
        decision: null,
    };
    const page = await open({ agents: [asking], transcripts: { asking: [{ kind: 'user', text: 'Take card payments.' }, question] } }, { width: 1000, height: 700 });
    await openTask(page, 'asking');
    await page.waitFor(`document.querySelector('[data-question-send="q1"]')`, 'the question');
    expect(await page.text('.question-text strong'), 'the question is Markdown').toBe('payment provider');
    expect(await page.text('#agent-main')).toContain('Waiting for your answer above');
    expect(await page.clipped('#agent-main')).toEqual([]);
    expect(await page.hardToRead('.question-card')).toEqual([]);
    expect(await page.overflowsSideways()).toBe(false);
    expect(await page.eval(`document.querySelector('[data-question-send="q1"]').disabled`), 'nothing to send yet').toBe(true);

    await page.click('[data-question-option="Stripe"]');
    await page.click('[data-question-option="Mollie"]');
    expect(await page.eval(`[...document.querySelectorAll('.question-option.picked')].map((option) => option.dataset.questionOption)`)).toEqual(['Mollie']);
    expect(await page.eval(`document.activeElement?.dataset.questionOption`), 'the keyboard stays on the option').toBe('Mollie');
    await page.click('[data-question-text="q1"]');
    await page.type('In test mode first.');
    // News from the agent draws the conversation again: what was given stays.
    await page.emit('agent-entry', { agent_id: 'asking', index: 2, entry: { kind: 'notice', text: 'Still here.', is_error: false } });
    await page.waitFor(`document.querySelector('#agent-main').innerText.includes('Still here.')`, 'the news');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('answer_question').length === 1`, 'the answer to be sent');
    expect(await page.calls('answer_question')).toEqual([{ id: 'asking', requestId: 'q1', picked: ['Mollie'], text: 'In test mode first.' }]);
    expect(await page.calls('send_message'), 'it is no message to the agent').toEqual([]);

    await page.emit('agent-entry', { agent_id: 'asking', index: 1, entry: { ...question, decision: true, answer: { picked: ['Mollie'], text: 'In test mode first.' } } });
    await page.waitFor(`!document.querySelector('[data-question-send="q1"]')`, 'the button to go');
    expect(await page.text('.question-card')).toContain('Answered');
    expect(await page.text('.question-card .picked')).toContain('Mollie');
    expect(await page.text('.question-written')).toBe('In test mode first.');
    expect(await page.hardToRead('.question-card')).toEqual([]);
    await page.click('[data-question-option="Stripe"]');
    expect(await page.calls('answer_question'), 'an answer is final').toHaveLength(1);
});

test('shift tab in the message box starts the next task in Plan, and again turns it off', async () => {
    const page = await open();
    await page.click('#new-agent-input');
    await page.press('Tab', { shift: true });
    await page.waitFor(`document.querySelector('.access-button')?.innerText === 'Plan'`, 'Plan under the box');
    expect(await page.text('.access-button')).toBe('Plan');
    await page.press('Tab', { shift: true });
    await page.waitFor(`document.querySelector('.access-button')?.innerText === 'Auto'`, 'the mode back to Auto');
    await page.press('Tab', { shift: true });
    await page.type('Add a newsletter signup');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('create_agent').length === 1`, 'the task to be asked for');
    expect((await page.calls('create_agent'))[0].permissionMode).toBe('plan');
});

test("a worker's reviewer shows under the lead and is reached with ⌘⇧]", async () => {
    const lead = agent({ id: 'lead', role: 'lead', project_id: 'shop', title: 'Build the loyalty programme', status: 'working', base_commit: 'abc123' });
    const worker = agent({ id: 'points', role: 'worker', parent_id: 'lead', project_id: 'shop', title: 'Award points for each order', status: 'working', base_commit: 'abc123' });
    const reviewer = agent({
        id: 'points-review',
        role: 'reviewer',
        parent_id: 'points',
        project_id: 'shop',
        title: 'Review the points',
        status: 'working',
        base_commit: 'abc123',
    });
    const page = await open({ agents: [lead, worker, reviewer] });
    await page.waitFor(`document.querySelector('.task-child[data-agent="points-review"]')`, 'the reviewer under the lead');
    await openTask(page, 'points');
    await page.press('}', { meta: true, shift: true });
    await page.waitFor(`document.querySelector('.task-card.selected')?.dataset.agent === 'points-review'`, '⌘⇧] to reach the reviewer');
});

test('a worker archived with its lead while open leaves nothing selected, and isn’t picked again when it comes back', async () => {
    const lead = agent({ id: 'lead', role: 'lead', project_id: 'shop', title: 'Build the loyalty programme', base_commit: 'abc123' });
    const worker = agent({ id: 'points', role: 'worker', parent_id: 'lead', project_id: 'shop', title: 'Award points for each order', base_commit: 'abc123' });
    const page = await open({ agents: [lead, worker] });
    await openTask(page, 'points');
    await page.emit('agent-archived', archivedTask({ ...worker, id: 'points', parent_id: 'lead', with_its_task: true }));
    await page.waitFor(`document.querySelector('#new-agent-input')`, 'the pane to go back to a new task');
    await page.emit('agent-changed', worker);
    await page.waitFor(`document.querySelector('.task-card[data-agent="points"]')`, 'the worker back in the list');
    expect(await page.eval<boolean>(`!!document.querySelector('.task-card.selected')`), 'nothing picked by itself').toBe(false);
    expect(await page.visible('#new-agent-input')).toBe(true);
});

test('a worker whose restore failed waits in the archive by itself while its lead is open', async () => {
    const lead = agent({ id: 'lead', role: 'lead', project_id: 'shop', title: 'Build the loyalty programme', base_commit: 'abc123' });
    const worker = agent({ id: 'points', role: 'worker', parent_id: 'lead', project_id: 'shop', title: 'Award points for each order', base_commit: 'abc123' });
    const page = await open({ agents: [lead, worker] });
    await openTask(page, 'points');
    await page.emit('agent-archived', archivedTask({ ...worker, id: 'points', parent_id: 'lead' }));
    await page.waitFor(`document.querySelector('.archived-card[data-archived="points"]')`, 'the worker in the archive');
    await page.waitFor(`document.querySelector('#archived-bar [data-action="restore"]')`, 'it to stay open, with Restore');
    expect(await page.visible('.task-child[data-agent="points"]'), 'no longer under its lead').toBe(false);
});

test('a lead and each of its workers show their own mode on the bar', async () => {
    const lead = agent({ id: 'lead', role: 'lead', project_id: 'shop', title: 'Build the loyalty programme', branch: 'vixen/build-the-loyalty-programme', base_commit: 'abc123' });
    const worker = (id: string, title: string, permission_mode: string | null) =>
        agent({
            id,
            role: 'worker',
            parent_id: 'lead',
            project_id: 'shop',
            title,
            branch: `vixen/${id}`,
            base_branch: lead.branch,
            base_commit: 'abc123',
            status: 'working',
            permission_mode,
        });
    const page = await open(
        { agents: [lead, worker('points', 'Award points for each order', null), worker('cards', 'Sell gift cards', 'acceptEdits')] },
        { width: 1000, height: 700 },
    );
    await openTask(page, 'lead');
    expect(await page.eval<number>(`document.querySelectorAll('.task-children .task-child').length`), 'its workers sit under it').toBe(2);
    expect(await page.visible('#agent-composer .mode-chip'), 'the default mode needs no chip').toBe(false);

    await page.click('#model-slot [data-agent-model-menu]');
    await page.click('[data-agent-permission="default"]');
    await page.waitFor(`document.querySelector('#agent-composer .mode-chip')?.innerText.includes('Ask first')`, 'the lead’s chip');
    expect((await page.calls('set_agent_permission_mode'))[0]).toMatchObject({ id: 'lead', permissionMode: 'default' });
    expect(await page.clipped('#agent-composer')).toEqual([]);
    const tops = await page.eval<number[]>(
        `[...document.querySelectorAll('#agent-composer .composer-bar :is(.mode-chip, .dropdown-button, .send-button)')].map((control) => control.getBoundingClientRect().top)`,
    );
    expect(Math.max(...tops) - Math.min(...tops), 'the chip sits on the bar’s one row').toBeLessThan(12);

    await page.click('.task-child[data-agent="cards"]');
    await page.waitFor(`document.querySelector('.crumb-title')?.innerText.includes('Sell gift cards')`, 'the worker to open');
    await page.waitFor(`document.querySelector('#agent-composer .mode-chip')?.innerText.includes('Accept edits')`, 'the worker’s own mode');
    await page.click('.task-child[data-agent="points"]');
    await page.waitFor(`document.querySelector('.crumb-title')?.innerText.includes('Award points')`, 'the other worker to open');
    expect(await page.visible('#agent-composer .mode-chip'), 'a worker on the default mode has no chip').toBe(false);
    await page.click('.task-card[data-agent="lead"]');
    await page.waitFor(`document.querySelector('#agent-composer .mode-chip')?.innerText.includes('Ask first')`, 'the lead keeps its mode');
});

test('a new Vixen opens on setup, finds the projects Claude Code worked in and adds the ticked ones', async () => {
    const found = (name: string, daysAgo: number, remote = '') => ({
        path: `/Users/me/code/${name}`,
        name,
        remote,
        last_used: new Date(Date.now() - daysAgo * 86400000).toISOString(),
    });
    const page = await open({
        needsSetup: true,
        found: [found('blog', 1, 'github.com/me/blog'), found('api', 2), found('docs', 3), found('cli', 4), found('site', 5), found('old', 40), found('older', 60)],
    });
    await page.waitFor(`document.querySelector('.setup-head')`, 'the setup page');
    expect(await page.text('.setup-head h1')).toBe('You’re set. 1 agent ready.');
    expect(await page.text('[data-setup-row="claude_code"]')).toContain('Claude Team plan · 2.1.351');
    const covered = `(() => { const pane = document.querySelector('#task-pane').getBoundingClientRect(); return document.elementFromPoint(pane.x + pane.width / 2, pane.y + pane.height / 2).closest('#setup') !== null; })()`;
    expect(await page.eval<boolean>(covered), 'the setup page covers the sidebar').toBe(true);

    await page.click('[data-setup-action="find-projects"]');
    await page.waitFor(`document.querySelectorAll('.setup-found').length === 7`, 'the found projects');
    expect(await page.eval<boolean>(CHECKBOXES_IN_ACCENT), 'checkboxes in Vixen’s purple').toBe(true);
    expect(await page.text('.setup-found:first-child')).toContain('github.com/me/blog');
    expect(await page.text('.setup-found:nth-child(2)')).toContain('~/code/api');
    expect(await page.text('[data-setup-action="add-found"]'), 'the five most recent are ticked').toBe('Add 5 projects');
    await page.click('[data-found="/Users/me/code/site"]');
    await page.click('[data-found="/Users/me/code/old"]');
    await page.click('[data-setup-action="add-found"]');
    await page.waitFor(`document.querySelectorAll('.setup-found').length === 2`, 'the added projects to leave the list');
    expect((await page.calls('add_project')).map((args) => args.path)).toEqual([
        '/Users/me/code/blog',
        '/Users/me/code/api',
        '/Users/me/code/docs',
        '/Users/me/code/cli',
        '/Users/me/code/old',
    ]);
    expect(await page.text('.setup-rows')).not.toContain('Add 5');

    expect(await page.text('.setup-summary')).toBe('1 agent · 6 projects · 4 of 5 tools ready');
    await page.eval(`document.activeElement?.blur()`);
    await page.press('Enter');
    await page.waitFor(`document.querySelector('#setup').hidden`, 'Enter to start');
    expect(await page.calls('finish_setup')).toHaveLength(1);
    expect(await page.eval<boolean>(covered)).toBe(false);
});

test('Add projects clicked twice on setup adds each project once', async () => {
    const found = (name: string) => ({ path: `/Users/me/code/${name}`, name, remote: '', last_used: new Date().toISOString() });
    const page = await open({ needsSetup: true, found: [found('blog'), found('api')] });
    await page.click('[data-setup-action="find-projects"]');
    await page.waitFor(`document.querySelectorAll('.setup-found').length === 2`, 'the found projects');
    await page.eval(`window.vixenFake.hold('add_project')`);
    await page.click('[data-setup-action="add-found"]');
    await page.click('[data-setup-action="add-found"]');
    await page.eval(`window.vixenFake.release('add_project')`);
    await page.waitFor(`document.querySelectorAll('.setup-found').length === 0`, 'the projects to be added');
    expect((await page.calls('add_project')).map((args) => args.path)).toEqual(['/Users/me/code/blog', '/Users/me/code/api']);
});

test('a key in the login shell sets up its provider in one click, and Claude Code signed out says how to sign in', async () => {
    const page = await open({
        needsSetup: true,
        kinds: [
            kind({ id: 'claude_code', name: 'Claude Code', auth: 'none', api: 'claude_code', builtin: true }),
            kind({ id: 'openai', name: 'OpenAI', auth: 'bearer', api: 'open_ai' }),
        ],
        providers: [provider({ id: 'claude_code', kind: 'claude_code', name: 'Claude Code', key_hint: '' })],
        setup: {
            claude: { installed: true, path: '/Users/me/.local/bin/claude', version: '2.1.351', signed_in: false, plan: '' },
            keys: [{ kind: 'openai', variable: 'OPENAI_API_KEY' }],
        },
    });
    await page.waitFor(`document.querySelector('.setup-head')`, 'the setup page');
    expect(await page.text('.setup-head h1')).toBe('Almost there. Sign in to Claude Code, or set up a provider.');
    expect(await page.text('[data-setup-row="claude_code"]')).toContain('Not signed in');
    await page.click('[data-setup-row="claude_code"] [data-setup-action="sign-in"]');
    await page.waitFor(`window.vixenFake.callsOf('sign_in_to_claude').length === 1`, 'Terminal to open for signing in');

    expect(await page.text('[data-setup-row="openai"]')).toContain('Key found in OPENAI_API_KEY');
    await page.click('[data-setup-row="openai"] [data-setup-action="use-key"]');
    await page.waitFor(`document.querySelector('.setup-head h1').innerText === 'You’re set. 1 agent ready.'`, 'the provider to count');
    expect(await page.calls('add_provider_from_shell')).toEqual([{ kind: 'openai' }]);
    expect(await page.text('[data-setup-row="from-shell-openai"]')).toContain('API key …w0rd');
    expect(await page.visible('[data-setup-action="use-key"]'), 'the key is used').toBe(false);
});

test('a provider change that can’t be saved, nor the settings read again, leaves later changes saving', async () => {
    const page = await open({ providers: [provider({ id: 'router', name: 'OpenRouter' })] });
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="providers"]');
    await page.click('[data-provider-open="router"]');
    const rename = (name: string) =>
        page.eval(`(() => {
            const field = document.querySelector('[data-provider-field="name"][data-id="router"]');
            field.value = ${JSON.stringify(name)};
            field.dispatchEvent(new Event('change', { bubbles: true }));
        })()`);
    await page.waitFor(`document.querySelector('[data-provider-field="name"][data-id="router"]')`, 'the provider’s fields');
    await page.eval(`window.vixenFake.refuse('save_provider', 'The Keychain is locked. Unlock it and try again.')`);
    await page.eval(`window.vixenFake.refuse('get_settings', 'Vixen couldn’t read its settings.')`);
    await rename('Router A');
    await page.waitFor(`window.vixenFake.callsOf('get_settings').length > 1`, 'the settings to be read again, in vain');
    await page.eval(`window.vixenFake.refuse('save_provider', null)`);
    await page.eval(`window.vixenFake.refuse('get_settings', null)`);
    await rename('Router B');
    await page.waitFor(`window.vixenFake.callsOf('save_provider').length === 2`, 'the next change to be saved');
    expect(((await page.calls('save_provider'))[1] as { provider: { name: string } }).provider.name).toBe('Router B');
    await page.eval(`document.querySelectorAll('.toast.error').forEach((toast) => toast.remove())`);
});

test('Settings opens setup again, and Escape closes it without finishing', async () => {
    const page = await open();
    expect(await page.visible('#setup'), 'not on a Vixen that has projects').toBe(false);
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-open-setup]');
    await page.waitFor(`document.querySelector('.setup-head')`, 'the setup page');
    expect(await page.text('[data-setup-row="browser"]')).toContain('Download');
    await page.press('Escape');
    await page.waitFor(`document.querySelector('#setup').hidden`, 'the setup page to close');
    expect(await page.calls('finish_setup')).toHaveLength(0);
});

test('Mail’s counter stays whole while the button beside it is hovered', async () => {
    const page = await open();
    await page.waitFor(`!document.querySelector('#nav-mail-count').hidden`, 'the counter');
    await page.hover('.nav-item[data-view="webhooks"]');
    const overlapped = await page.eval<{ sticksOut: boolean; top: string }>(`(() => {
        const count = document.querySelector('#nav-mail-count').getBoundingClientRect();
        const next = document.querySelector('.nav-item[data-view="webhooks"]').getBoundingClientRect();
        const x = (Math.max(next.left, count.left) + count.right) / 2;
        return { sticksOut: count.right > next.left, top: document.elementFromPoint(x, count.bottom - 4).id };
    })()`);
    expect(overlapped).toEqual({ sticksOut: true, top: 'nav-mail-count' });
});

test('⌘K finds a task as you type and opens it with Enter', async () => {
    const page = await open();
    await page.press('k', { meta: true });
    await page.waitFor(`document.activeElement?.id === 'palette-input'`, 'the palette to take the keyboard');
    expect(await page.eval<string>(`getComputedStyle(document.querySelector('#palette')).backdropFilter`), 'the window behind is blurred').toContain('blur');
    expect(await page.text('#palette-list')).toContain('New task in shop');
    await page.type('checkout');
    await page.waitFor(`document.querySelectorAll('.palette-item').length === 1`, 'one task to match');
    expect(await page.text('.palette-item.active')).toContain('Explain how checkout works');
    expect(await page.text('.palette-item.active mark'), 'what was typed is marked').toBe('checkout');
    expect(await page.eval<number>(`document.querySelectorAll('.palette-item:not(:has(.palette-icon > *))').length`), 'every item has an icon').toBe(0);
    expect((await page.text('#palette-foot')).replace(/\s+/g, ' '), 'the keys are named').toBe('↑↓ Move ↵ Open esc Close');
    expect(await page.clipped('.palette-foot')).toEqual([]);
    await page.press('Enter');
    await page.waitFor(`document.querySelector('#palette').hidden`, 'the palette to close');
    await page.waitFor(`document.querySelector('.crumb-title')?.innerText.includes('Explain how checkout works')`, 'the task to open');
});

test('⌘K finds what was said or done inside conversations and opens the task right there', async () => {
    const page = await open();
    await page.press('k', { meta: true });
    await page.waitFor(`document.activeElement?.id === 'palette-input'`, 'the palette to take the keyboard');
    await page.type('server.js');
    await page.waitFor(`[...document.querySelectorAll('.palette-group')].some((group) => group.innerText === 'In conversations')`, 'places in conversations');
    const found = await page.eval<string[]>(`[...document.querySelectorAll('.palette-item')].map((item) => item.innerText.replace(/\\s+/g, ' '))`);
    expect(found).toEqual([
        'Add a confirmation page after signing up Edit: server.js',
        'Add a confirmation page after signing up Agent: I added a confirmation page at /confirm and linked it from the signup mail. The route is in server.js.',
        'Explain how checkout works Agent: Checkout totals the cart in cart.js and charges in server.js.',
    ]);
    await page.press('Enter');
    await page.waitFor(`document.querySelector('.crumb-title')?.innerText.includes('Add a confirmation page')`, 'the task to open');
    await page.waitFor(`document.querySelector('.transcript > .found.tool-group.open')`, 'its tool calls to open, lit up');
});

test('a project’s code map opens as a graph from ⌘K, finds a file, and lists what it imports and what imports it', async () => {
    const page = await open();
    await page.press('k', { meta: true });
    await page.type('code map shop');
    await page.waitFor(`document.querySelector('.palette-item.active')?.innerText.includes('Code map of shop')`, 'the code map in ⌘K');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('#graph-stats')?.innerText === '8 files · 7 imports'`, 'the graph to load');
    expect((await page.calls('code_graph'))[0]).toEqual({ projectId: 'shop' });
    expect(await page.text('.code-graph-title')).toContain('Shop');
    expect(await page.text('#graph-legend'), 'coloured by folder').toContain('src/cart');
    // Something is drawn: the canvas isn't empty.
    await page.waitFor(
        `(() => { const canvas = document.querySelector('#graph-canvas'); const data = canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height).data; for (let at = 3; at < data.length; at += 4) if (data[at] > 0) return true; return false; })()`,
        'dots and lines on the canvas',
    );

    await page.type('cart/cart');
    await page.waitFor(`!document.querySelector('#graph-panel').hidden`, 'the file found');
    const panel = await page.text('#graph-panel');
    expect(panel).toContain('src/cart/cart.ts');
    expect(panel).toContain('What a customer is about to buy.');
    expect(panel).toContain('Imports 2');
    expect(panel).toContain('Imported by 2');
    expect(panel).toContain('Defines 2');
    await page.clickText('.code-graph-link', 'src/money.ts');
    await page.waitFor(`document.querySelector('.code-graph-path')?.innerText === 'src/money.ts'`, 'the imported file to be shown');
    expect(await page.text('#graph-panel')).toContain('Imported by 2');
    expect(await page.clipped('#code-graph')).toEqual([]);

    // A folder hidden in the legend lets go of its selected file, and Show All brings it back.
    await page.click('.code-graph-group[title="src"]');
    await page.waitFor(`document.querySelector('#graph-panel').hidden`, 'the hidden file let go');
    expect(await page.eval<string | null>(`document.querySelector('.code-graph-group[title="src"]').getAttribute('aria-pressed')`)).toBe('false');
    await page.clickText('#graph-legend button', 'Show All');
    await page.waitFor(
        `document.querySelector('.code-graph-group[title="src"]')?.getAttribute('aria-pressed') === 'true' && !document.querySelector('[data-graph-all]')`,
        'every folder shown again',
    );
    await page.eval(`(() => { const search = document.querySelector('#graph-search'); search.value = 'money'; search.dispatchEvent(new Event('input', { bubbles: true })); })()`);
    await page.waitFor(`document.querySelector('.code-graph-path')?.innerText === 'src/money.ts'`, 'the file found again');

    await page.click('#graph-definitions');
    await page.waitFor(`document.querySelector('#graph-panel').hidden`, 'the graph drawn again, with definitions');
    // A click on the graph keeps the keyboard there: Escape still closes it.
    await page.click('.code-graph-title');
    await page.press('Escape');
    await page.waitFor(`document.querySelector('#code-graph').hidden`, 'the graph to close');
});

test('a drag on the code map released outside the window, or a pointer that leaves it, lets go', async () => {
    const page = await open();
    await page.press('k', { meta: true });
    await page.type('code map shop');
    await page.waitFor(`document.querySelector('.palette-item.active')?.innerText.includes('Code map of shop')`, 'the code map in ⌘K');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('#graph-stats')?.innerText === '8 files · 7 imports'`, 'the graph to load');

    // Pressed on the graph, released outside the window: the next move has no button held.
    const moved = await page.eval<string>(`(() => {
        const canvas = document.querySelector('#graph-canvas');
        const box = canvas.getBoundingClientRect();
        const at = { clientX: box.left + 5, clientY: box.top + 5, bubbles: true };
        canvas.dispatchEvent(new MouseEvent('mousedown', { ...at, buttons: 1 }));
        canvas.style.cursor = '';
        canvas.dispatchEvent(new MouseEvent('mousemove', { ...at, buttons: 0 }));
        return canvas.style.cursor;
    })()`);
    expect(moved, 'the pointer points again instead of turning the graph').not.toBe('');

    await page.eval(`document.querySelector('#graph-tip').hidden = false`);
    await page.eval(`document.documentElement.dispatchEvent(new MouseEvent('mouseleave'))`);
    expect(await page.eval<boolean>(`document.querySelector('#graph-tip').hidden`), 'the tip goes with the pointer').toBe(true);

    // Closed, there's nothing to let go of: leaving the window then is no error.
    await page.press('Escape');
    await page.waitFor(`document.querySelector('#code-graph').hidden`, 'the graph to close');
    await page.eval(`window.dispatchEvent(new Event('blur')); document.documentElement.dispatchEvent(new MouseEvent('mouseleave'))`);
    expect(await page.problems()).toEqual([]);
});

test('a task chosen from ⌘K over the code map closes the map, so the task shows', async () => {
    const page = await open();
    await page.press('k', { meta: true });
    await page.type('code map shop');
    await page.waitFor(`document.querySelector('.palette-item.active')?.innerText.includes('Code map of shop')`, 'the code map in ⌘K');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('#graph-stats')?.innerText === '8 files · 7 imports'`, 'the graph to load');

    await page.press('k', { meta: true });
    await page.type('Add a confirmation page');
    await page.waitFor(`document.querySelector('.palette-item.active')?.innerText.includes('Add a confirmation page')`, 'the task in ⌘K');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('#code-graph').hidden`, 'the graph to close');
    await page.waitFor(`document.querySelector('.crumb-title')?.innerText.includes('Add a confirmation page')`, 'the task to show');
});

test('a code map closed before it fails to load stays closed without an error', async () => {
    const page = await open({ codeGraphError: 'The code map of shop is still being made. Try again in a moment.' });
    await page.eval(`window.vixenFake.hold('code_graph')`);
    // From the project's own menu, which nothing waits on, so an error would go unhandled.
    await page.click('[data-agent-project-menu]');
    await page.rightClick('#project-menu-list [data-choose-project="shop"]');
    await page.clickText('.context-item', 'Code Map');
    await page.waitFor(`window.vixenFake.callsOf('code_graph').length === 1`, 'the graph to be asked for');
    await page.press('Escape');
    await page.waitFor(`document.querySelector('#code-graph').hidden`, 'the graph to close');
    await page.eval(`window.vixenFake.release('code_graph')`);
    // The failure arrives after the close: nothing to show, and nothing thrown.
    await page.waitFor(`document.querySelector('#code-graph').innerHTML === ''`, 'the graph to stay empty');
    expect(page.errors).toEqual([]);
});

test('the project’s .env is edited in Vixen and never saved over a change made elsewhere', async () => {
    const page = await open({}, { width: 1100, height: 800 });
    const env = (text?: string) => page.eval<string | null>(`window.vixenFake.env('shop'${text === undefined ? '' : `, ${JSON.stringify(text)}`})`);
    const editor = `document.querySelector('#env-text')`;
    const setDraft = (text: string) => page.eval(`${editor}.value = ${JSON.stringify(text)}`);
    const dialogOpen = `!document.querySelector('#dialog').hidden && !!${editor}`;

    // From the task's panel: the project's own file, as it is.
    await openTask(page, 'ready');
    await page.click('[data-action="project-env"]');
    await page.waitFor(dialogOpen, 'the editor to open');
    expect(await page.eval<string>(`${editor}.value`)).toBe('APP_ENV=local\nAPP_KEY=base64:abc\n');
    expect(await page.text('#dialog-body'), 'it says which file').toContain('/Users/me/shop/.env');
    expect(await page.eval<boolean>(`document.activeElement === ${editor}`), 'ready to type in').toBe(true);
    expect(await page.clipped('#dialog')).toEqual([]);
    await page.press('Enter');
    expect(await page.eval<boolean>(dialogOpen), 'Enter is a new line, not Save').toBe(true);

    // What is seen is the coloured text under the box: it has to follow every letter and scroll.
    await page.eval(
        `(() => { const box = ${editor}; box.value = Array.from({ length: 80 }, (_, n) => 'KEY_' + n + '=' + 'x'.repeat(n * 2)).join('\\n'); box.setSelectionRange(box.value.length, box.value.length); })()`,
    );
    await page.type('END');
    const seen = `(() => {
        const [box, text] = [${editor}, document.querySelector('.env-editor-body pre')];
        const at = new DOMMatrix(getComputedStyle(text).transform);
        return {
            same: text.textContent === box.value + ' ',
            together: at.e === -box.scrollLeft && at.f === -box.scrollTop,
            scrolled: box.scrollTop > 500 && box.scrollTop + box.clientHeight > box.scrollHeight - 40,
        };
    })()`;
    await page.waitFor(`Object.values(${seen}).every(Boolean)`, 'the colours to follow what is typed at the end of a long file');

    await setDraft('APP_ENV=local\nAPP_KEY=base64:abc\nSTRIPE_KEY=sk_test_1\n');
    await page.clickText('#dialog-actions .button', 'Save');
    await page.waitFor(`document.querySelector('#dialog').hidden`, 'the editor to close');
    expect(await env()).toBe('APP_ENV=local\nAPP_KEY=base64:abc\nSTRIPE_KEY=sk_test_1\n');
    expect((await page.calls('save_project_env')).at(-1)?.expected, 'saved only over what it opened').toBe('APP_ENV=local\nAPP_KEY=base64:abc\n');

    // From the project's menu; the file changes in another editor meanwhile.
    await page.rightClick('[data-sidebar-project="shop"]');
    await page.clickText('.context-item', 'Edit .env…');
    await page.waitFor(dialogOpen, 'the editor to open again');
    await env('STRIPE_KEY=sk_test_1\nFROM_VS_CODE=1\n');
    await setDraft('STRIPE_KEY=sk_test_2\n');
    await page.clickText('#dialog-actions .button', 'Save');
    await page.waitFor(`document.querySelector('.env-editor-note.warning')`, 'the editor to come back with a warning');
    expect(await env(), 'the other editor’s change is still there').toBe('STRIPE_KEY=sk_test_1\nFROM_VS_CODE=1\n');
    expect(await page.eval<string>(`${editor}.value`), 'what was typed isn’t lost').toBe('STRIPE_KEY=sk_test_2\n');
    expect(await page.text('.toast.error')).toContain('changed since you opened it');
    await page.eval(`document.querySelectorAll('.toast.error').forEach((toast) => toast.remove())`);

    // Saving now, having been told, replaces it.
    await page.clickText('#dialog-actions .button', 'Save');
    await page.waitFor(`document.querySelector('#dialog').hidden`, 'the editor to close');
    expect(await env()).toBe('STRIPE_KEY=sk_test_2\n');
});

test('a project without a .env gets one from the editor, and No project has none to edit', async () => {
    const page = await open({ scratch: true, projects: [project({ id: 'blog', name: 'blog', path: '/Users/me/blog' })] });
    await page.rightClick('[data-sidebar-project="blog"]');
    await page.clickText('.context-item', 'Edit .env…');
    await page.waitFor(`!document.querySelector('#dialog').hidden && !!document.querySelector('#env-text')`, 'the editor to open');
    expect(await page.text('.env-editor-note')).toBe('There’s no .env yet. Saving creates one.');
    // Saving nothing typed creates nothing.
    await page.clickText('#dialog-actions .button', 'Save');
    await page.waitFor(`document.querySelector('#dialog').hidden`, 'the editor to close');
    expect(await page.calls('save_project_env'), 'nothing to save').toEqual([]);

    await page.rightClick('[data-sidebar-project="blog"]');
    await page.clickText('.context-item', 'Edit .env…');
    await page.waitFor(`!document.querySelector('#dialog').hidden && !!document.querySelector('#env-text')`, 'the editor to open again');
    await page.eval(`document.querySelector('#env-text').value = 'APP_ENV=local\\n'`);
    await page.clickText('#dialog-actions .button', 'Save');
    await page.waitFor(`window.vixenFake.env('blog') === 'APP_ENV=local\\n'`, 'the new .env to be saved');
    expect((await page.calls('save_project_env'))[0]?.expected, 'only if there still is none').toBeNull();

    await page.click('[data-agent-project-menu]');
    await page.rightClick('#project-menu-list [data-choose-project="scratch"]');
    expect(await page.eval<string[]>(`[...document.querySelectorAll('.context-item')].map((item) => item.innerText)`)).not.toContain('Edit .env…');
});

test('the sidebar’s groups stay at the bottom, with a gap under each heading', async () => {
    const page = await open();
    await page.click('[data-toggle-group="settled"]');
    await page.waitFor(`document.querySelector('.task-group-settled .task-card')`, 'the Settled group to open');
    expect(await page.visible('#task-list'), 'no list while no task needs you').toBe(false);
    const groups = await page.box('#task-groups');
    const projects = await page.box('#task-projects');
    expect(Math.abs(groups.y + groups.height - projects.y), 'right above the projects').toBeLessThan(2);
    for (const [group, row] of [
        ['settled', '.task-card'],
        ['projects', '.project-row'],
    ]) {
        const heading = await page.box(`.task-group-${group} .task-group-head`);
        const first = await page.box(`.task-group-${group} ${row}`);
        expect(first.y - (heading.y + heading.height), `a gap under ${group}`).toBeGreaterThanOrEqual(3);
    }
    expect(await page.eval<string>(`document.querySelector('.task-card[data-agent="ready"]').title`), 'the tooltip names the branch').toContain('vixen/');
});

test('a long task list and long groups share the sidebar, and each scrolls', async () => {
    const many = (status: 'needs_you' | 'working') =>
        Array.from({ length: 30 }, (_, index) => agent({ id: `${status}-${index}`, project_id: 'shop', title: `Task ${index} that is ${status}`, status, base_commit: 'abc' }));
    const page = await open({ agents: [...many('needs_you'), ...many('working')] }, { width: 1000, height: 700 });
    const list = await page.box('#task-list');
    const groups = await page.box('#task-groups');
    const projects = await page.box('#task-projects');
    expect(Math.abs(list.height - groups.height), 'half each').toBeLessThan(2);
    expect(groups.y, 'the groups follow the list').toBeGreaterThanOrEqual(list.y + list.height - 1);
    expect(groups.y + groups.height, 'above the projects').toBeLessThanOrEqual(projects.y + 1);
    for (const part of ['#task-list', '#task-groups'])
        expect(await page.eval<boolean>(`document.querySelector('${part}').scrollHeight > document.querySelector('${part}').clientHeight`), part).toBe(true);
});

test('the sidebar lists every project, to start an agent in or open its settings', async () => {
    const page = await open({ projects: [project({ id: 'blog', name: 'blog', path: '/Users/me/blog' })] });
    const rows = `[...document.querySelectorAll('[data-sidebar-project]')].map((row) => row.dataset.sidebarProject)`;
    expect(await page.eval<string[]>(rows), 'by name').toEqual(['blog', 'shop']);
    expect(await page.text('[data-sidebar-project="shop"] .project-row-count'), 'its tasks').toBe('2');
    expect(await page.eval<boolean>(`!!document.querySelector('[data-sidebar-project="shop"].selected')`), 'the composer is open for shop').toBe(true);
    const projects = await page.box('#task-projects');
    const footer = await page.box('.sidebar-footer');
    expect(Math.abs(projects.y + projects.height - footer.y), 'at the bottom, right above the footer').toBeLessThan(2);
    const heading = await page.box('.task-group-projects .task-group-head > span');
    const badge = await page.box('[data-sidebar-project="shop"] .project-badge');
    expect(Math.abs(badge.x - heading.x), 'indented to the heading’s text').toBeLessThan(2);

    await openTask(page, 'ready');
    await page.click('[data-new-agent-in="blog"]');
    await page.waitFor(`document.querySelector('#new-task-heading')?.innerText === 'What should we build in Blog?'`, 'a new agent in blog');
    expect(await page.eval<boolean>(`!!document.querySelector('[data-sidebar-project="blog"].selected')`)).toBe(true);

    await page.hover('[data-sidebar-project="shop"]');
    await page.click('[data-project-settings="shop"]');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'the settings to open');
    expect(await page.text('#dialog-title')).toBe('shop settings');
    await page.press('Escape');

    await page.click('[data-toggle-group="projects"]');
    expect(await page.eval<number>(`document.querySelectorAll('[data-sidebar-project]').length`), 'the group closes').toBe(0);
    await page.eval(`document.querySelector('#task-search').value = 'blo'; document.querySelector('#task-search').dispatchEvent(new Event('input'))`);
    expect(await page.eval<string[]>(rows), 'a search opens it on what it finds').toEqual(['blog']);
});

/** The labels of the open menu's items. */
const menuLabels = (page: Page) => page.eval<string[]>(`[...document.querySelectorAll('.context-item .context-label')].map((label) => label.textContent)`);

test('the title of a task opens a menu to rename it, name it again, pin it and copy from it', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.click('.crumb-menu');
    expect(await menuLabels(page)).toEqual([
        'Find in Conversation…',
        'New Agent on main',
        'Pin',
        'Put on Hold',
        'Snooze…',
        'Mark Unread',
        'Rename…',
        'Regenerate Title',
        'Copy Branch Name',
        'Copy Worktree Path',
        'Copy Conversation as Markdown',
        'Project Settings…',
        'Archive…',
        'Discard…',
    ]);
    expect(await page.clipped('.context-menu')).toEqual([]);
    await page.click('.crumb-menu');
    expect(await page.visible('.context-menu'), 'a second click closes it').toBe(false);

    await page.click('.crumb-menu');
    await page.clickText('.context-item', 'Rename…');
    await page.waitFor(`document.activeElement === document.querySelector('#dialog-body input')`, 'the name to be ready to type over');
    await page.type('Confirm sign-ups');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('.crumb-title').innerText === 'Confirm sign-ups'`, 'the new name on top');
    expect(await page.text('.task-card[data-agent="ready"]')).toContain('Confirm sign-ups');

    await page.click('.crumb-menu');
    await page.clickText('.context-item', 'Regenerate Title');
    await page.waitFor(`document.querySelector('.crumb-title').innerText === 'A title the model wrote'`, 'the title the model wrote');

    await page.press('p', { meta: true, shift: true });
    await page.waitFor(`document.querySelector('#task-list .task-card')?.dataset.agent === 'ready' && document.querySelector('#task-list .pin-hint')`, 'the task on top, pinned');
    await page.click('.crumb-menu');
    await page.clickText('.context-item', 'Unpin');
    await page.waitFor(`!document.querySelector('.pin-hint')`, 'the pin to go');

    await page.click('.crumb-menu');
    await page.clickText('.context-item', 'New Agent on main');
    await page.waitFor(`document.querySelector('#new-task-heading')`, 'a new task');
});

test('a task is put on hold and snoozed from its menus, ⌘K and the keyboard, and comes back', async () => {
    const page = await open();
    await openTask(page, 'ready');
    const held = '.task-group-held .task-card[data-agent="ready"]';

    // The open task goes to a group of its own, which shows it while it's open.
    await page.click('.crumb-menu');
    await page.clickText('.context-item', 'Put on Hold');
    await page.waitFor(`document.querySelector('${held}')?.innerText.includes('On hold')`, 'the task on hold');
    expect(await page.text('.status-line')).toContain('On hold until you bring it back.');
    expect(await page.clipped('#agent-main')).toEqual([]);
    await page.click('.status-line [data-action="bring-back"]');
    await page.waitFor(`!document.querySelector('.task-group-held') && !document.querySelector('.status-line')`, 'the task to be back');

    // Snooze offers its times where the menu was.
    await page.click('.crumb-menu');
    await page.clickText('.context-item', 'Snooze…');
    await page.waitFor(`document.querySelector('.context-item')?.innerText.includes('In 1 Hour')`, 'the times');
    expect(await page.clipped('.context-menu')).toEqual([]);
    await page.clickText('.context-item', 'Tomorrow Morning');
    await page.waitFor(`document.querySelector('${held} .card-status')?.innerText.includes('Tomorrow')`, 'when it comes back');
    expect(await page.text('.status-line')).toContain('Snoozed until tomorrow');
    await page.click('.crumb-menu');
    expect(await menuLabels(page)).toContain('Bring Back');
    expect(await menuLabels(page)).not.toContain('Snooze…');
    await page.press('Escape');

    // The same keys bring it back and put it on hold.
    await page.press('h', { meta: true, shift: true });
    await page.waitFor(`!document.querySelector('.task-group-held')`, 'the keys to bring it back');
    await page.press('h', { meta: true, shift: true });
    await page.waitFor(`document.querySelector('${held}')`, 'the keys to put it on hold');

    // With no task open, the group is closed until it's opened.
    await page.press('n', { meta: true });
    await page.waitFor(`document.querySelector('.task-group-held') && !document.querySelector('${held}')`, 'the closed group');
    await page.click('[data-toggle-group="held"]');
    await page.click(held);
    await page.press('k', { meta: true });
    await page.type('bring back');
    await page.waitFor(`document.querySelector('.palette-item.active')?.innerText.includes('Bring back')`, '⌘K to offer it');
    await page.press('Enter');
    await page.waitFor(`!document.querySelector('.task-group-held')`, '⌘K to bring it back');
    await page.press('k', { meta: true });
    // Offered every day, as Next Monday isn't on a Sunday.
    await page.type('snooze tomorrow');
    await page.press('Enter');

    const calls = await page.calls('hold_agent');
    expect(calls.map((call) => [call.id, !!call.until])).toEqual([
        ['ready', false],
        ['ready', true],
        ['ready', false],
        ['ready', true],
    ]);
    expect((await page.calls('bring_back_agent')).length).toBe(3);
});

test('a working task can’t be put on hold, and a worker says it is on hold with its lead', async () => {
    const busy = agent({ id: 'busy', project_id: 'shop', title: 'Busy', status: 'working', running: true });
    const lead = agent({ id: 'lead', project_id: 'shop', title: 'Lead', role: 'lead', on_hold: { at: '2026-12-15T09:00:00+01:00', until: null } });
    const worker = agent({ id: 'worker', project_id: 'shop', title: 'Worker', role: 'worker', parent_id: 'lead' });
    const page = await open({ agents: [busy, lead, worker], transcripts: { busy: [], lead: [], worker: [] } });
    await openTask(page, 'busy');
    await page.click('.crumb-menu');
    const disabled = `[...document.querySelectorAll('.context-item:disabled')].map((item) => item.innerText.trim())`;
    expect(await page.eval<string[]>(disabled)).toEqual(expect.arrayContaining(['Snooze…']));
    await page.press('Escape');

    await page.click('[data-toggle-group="held"]');
    await page.click('.task-card[data-agent="worker"]');
    await page.waitFor(`document.querySelector('.status-line')?.innerText.includes('On hold')`, 'the worker to say so');
    await page.emit('agent-changed', { ...lead, on_hold: null });
    await page.waitFor(`!document.querySelector('.status-line')`, 'it to be back with its lead');
});

test('On hold and Archived close over the open task, and show it again once it is opened again', async () => {
    const held = agent({ id: 'held', project_id: 'shop', title: 'Translate the invoices', on_hold: { at: '2026-12-15T09:00:00+01:00', until: null } });
    const old = archivedTask({ id: 'old', project_id: 'shop', title: 'Speed up the cart', status: 'idle' });
    const page = await open({ agents: [held], archived: [old], transcripts: { held: [], old: [] } });
    for (const [group, card, title] of [
        ['held', '[data-agent="held"]', 'Translate the invoices'],
        ['archived', '[data-archived="old"]', 'Speed up the cart'],
    ]) {
        const head = `[data-toggle-group="${group}"]`;
        const inGroup = `document.querySelector('#task-groups ${card}')`;
        await page.click(head);
        await page.click(`#task-groups ${card}`);
        await page.waitFor(`document.querySelector('#task-groups ${card}.selected')`, 'the task to open');
        await page.click(head);
        await page.waitFor(`!${inGroup} && document.querySelector('${head}')`, `${group} to close over its open task`);
        await page.click(head);
        await page.waitFor(inGroup, `${group} to open again`);
        await page.click(head);
        await page.waitFor(`!${inGroup}`, `${group} to close again`);

        // Opened from elsewhere, the task shows in its closed group, which one click closes.
        await page.press('n', { meta: true });
        await page.waitFor(`document.querySelector('#new-task-heading')`, 'a new task');
        await page.press('k', { meta: true });
        await page.type(title);
        await page.waitFor(`document.querySelector('.palette-item.active')?.innerText.includes('${title}')`, '⌘K to find the task');
        await page.press('Enter');
        await page.waitFor(inGroup, `${group} to show the task opened again`);
        await page.click(head);
        await page.waitFor(`!${inGroup}`, `${group} to close with one click`);
    }
});

test('a task marked unread stays so while it is open, until it is opened again', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.click('.crumb-menu');
    await page.clickText('.context-item', 'Mark Unread');
    await page.waitFor(`document.querySelector('.task-card[data-agent="ready"] .card-status.ready')`, 'the task to ask to be looked at');
    await page.eval(`window.dispatchEvent(new Event('focus'))`);
    expect(await page.visible('.task-card[data-agent="ready"] .card-status.ready'), 'coming back to the window isn’t opening it').toBe(true);
    expect(await page.calls('mark_agent_seen')).toEqual([]);

    await page.click('.task-card[data-agent="ready"]');
    await page.waitFor(`window.vixenFake.callsOf('mark_agent_seen').length === 1`, 'opening it to mark it read');
});

test('finding in a conversation marks the matches, steps through them and keeps up with new messages', async () => {
    const chat = agent({ id: 'chat', project_id: 'shop', title: 'Long chat', base_commit: 'abc' });
    const filler = Array.from({ length: 30 }, (_, index): Entry => ({ kind: 'assistant', text: `Paragraph ${index}` }));
    const entries: Entry[] = [{ kind: 'user', text: 'Add a health route', images: [] }, ...filler, { kind: 'assistant', text: 'The **health** route works.' }];
    const page = await open({ agents: [chat], transcripts: { chat: entries } });
    await openTask(page, 'chat');
    await page.press('f', { meta: true, shift: true });
    await page.waitFor(`document.activeElement === document.querySelector('.find-bar input')`, 'the find bar');
    await page.type('HEALTH route');
    await page.waitFor(`document.querySelector('.find-count').innerText === '1 of 2'`, 'both matches, one through a bold word');
    expect(await page.eval<number>(`CSS.highlights.get('find').size`)).toBe(2);
    expect(await page.eval<number>(`document.querySelector('#agent-body').scrollTop`), 'scrolled up to the first').toBeLessThan(50);
    await page.press('Enter');
    await page.waitFor(`document.querySelector('.find-count').innerText === '2 of 2' && document.querySelector('#agent-body').scrollTop > 300`, 'the second');

    await page.emit('agent-entry', { agent_id: 'chat', index: entries.length, entry: { kind: 'assistant', text: 'One more health route.' } });
    await page.waitFor(`document.querySelector('.find-count').innerText === '2 of 3'`, 'the new message to count');
    await page.click('[data-action="toggle-panel"]');
    expect(await page.text('.find-count'), 'it stays when the page is drawn again').toBe('2 of 3');

    await page.click('.find-bar input');
    await page.press('Escape');
    expect(await page.visible('.find-bar')).toBe(false);
    expect(await page.eval<number>(`CSS.highlights.get('find').size`), 'nothing stays marked').toBe(0);
});

test('a project is renamed from its right-click menu in the sidebar', async () => {
    const page = await open();
    await page.rightClick('[data-sidebar-project="shop"]');
    expect(await page.text('.context-menu')).toContain('Project Settings…');
    await page.clickText('.context-item', 'Rename…');
    await page.waitFor(`document.activeElement === document.querySelector('#dialog-body input')`, 'the name to be ready to type over');
    await page.type('Web shop');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('[data-sidebar-project="shop"] .project-row-name')?.innerText === 'Web shop'`, 'the new name in the sidebar');
    expect(await page.calls('rename_project')).toEqual([{ id: 'shop', name: 'Web shop' }]);
    expect(await page.text('#new-task-heading'), 'and everywhere else').toBe('What should we build in Web shop?');
});

test('a new task is built on top of another from its Commit menu, says so on a chip, and its panel names the task below', async () => {
    const page = await open({}, { width: 1240, height: 800 });
    await openTask(page, 'ready');
    await page.click('[data-panel-menu="finish"]');
    expect(await page.text('.context-menu'), 'a task of its own isn’t merged from the menu').not.toContain('Merge into');
    await page.clickText('.context-item', 'New Task on Top…');
    await page.waitFor(`document.querySelector('.composer-chip[data-action="unstack"]')?.innerText.includes('On Add a confirmation page')`, 'a chip to name the task below');
    expect(await page.clipped('.composer')).toEqual([]);
    await page.click('#new-agent-input');
    await page.type('Send the confirmation mail too');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('create_agent').length === 1`, 'the task to start');
    expect((await page.calls('create_agent'))[0]).toMatchObject({ projectId: 'shop', stackedOn: 'ready' });

    await page.waitFor(`document.querySelector('[data-open-agent="ready"]')?.innerText.includes('Builds on')`, 'its panel to name the task below');
    await page.click('[data-panel-menu="finish"]');
    expect(await page.text('.context-menu'), 'a stacked task merges into the task below').toContain('Commit & Merge into the Task Below');
    await page.press('Escape');
    await page.click('[data-open-agent="ready"]');
    await page.waitFor(`document.querySelector('.crumb-title')?.innerText.includes('Add a confirmation page')`, 'the task below to open');
});

test('merging sends back the files the user saw as the dialog opened, so later changes are not merged', async () => {
    const lead = agent({ id: 'cart', project_id: 'shop', title: 'Speed up the cart', role: 'lead', base_commit: 'abc', status: 'idle' });
    const worker = agent({ id: 'cart-worker', project_id: 'shop', title: 'Cache the prices', role: 'worker', parent_id: 'cart', base_commit: 'abc', status: 'idle' });
    const page = await open({ agents: [lead, worker], transcripts: { cart: [{ kind: 'user', text: 'Speed up the cart.' }], 'cart-worker': [] } });
    await openTask(page, 'cart-worker');
    await page.click('[data-panel-menu="finish"]');
    await page.clickText('.context-item', 'Commit and Merge into Lead');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'the merge dialog');
    expect(await page.calls('agent_diff'), 'the files as they are when the dialog opens').not.toEqual([]);
    await page.clickText('#dialog button', 'Commit & merge');
    await page.waitFor(`window.vixenFake.callsOf('merge_agent').length === 1`, 'the merge');
    const [merged] = await page.calls('merge_agent');
    expect(merged).toMatchObject({ id: 'cart-worker', reviewed: 'reviewed-files' });
});

test('review changes is greyed out while a reviewer of the task is at work, and offered again once it is done', async () => {
    const author = agent({ id: 'cart', project_id: 'shop', title: 'Speed up the cart', base_commit: 'abc', status: 'idle' });
    const reviewer = agent({
        id: 'cart-review',
        project_id: 'shop',
        title: 'Review: Speed up the cart',
        role: 'reviewer',
        parent_id: 'cart',
        base_commit: 'abc',
        status: 'working',
        running: true,
    });
    const page = await open({ agents: [author, reviewer], transcripts: { cart: [{ kind: 'user', text: 'Speed up the cart.' }], 'cart-review': [] } });
    await openTask(page, 'cart');
    const reviewItem = `[...document.querySelectorAll('.context-menu .context-item')].find((item) => item.innerText.includes('Review Changes'))`;

    await page.click('[data-panel-menu="finish"]');
    await page.waitFor(`${reviewItem}`, 'the Commit menu');
    expect(await page.eval<boolean>(`${reviewItem}.disabled`), 'in the Commit menu').toBe(true);
    await page.press('Escape');
    await page.waitFor(`!document.querySelector('.context-menu')`, 'the menu to close');
    await page.rightClick('.task-card[data-agent="cart"]');
    await page.waitFor(`${reviewItem}`, 'the right-click menu');
    expect(await page.eval<boolean>(`${reviewItem}.disabled`), 'in the right-click menu').toBe(true);
    await page.press('Escape');
    await page.waitFor(`!document.querySelector('.context-menu')`, 'the menu to close');

    await page.emit('agent-changed', { ...reviewer, status: 'idle', running: false });
    await page.rightClick('.task-card[data-agent="cart"]');
    await page.waitFor(`${reviewItem}`, 'the right-click menu again');
    expect(await page.eval<boolean>(`${reviewItem}.disabled`), 'a next round once the review is done').toBe(false);
    await page.clickText('.context-menu .context-item', 'Review Changes');
    await page.waitFor(`window.vixenFake.callsOf('review_agent').length === 1`, 'the review to start');
});

test('the Commit menu switches merging when ready on, after a review, and the bar says what it waits for', async () => {
    const page = await open({}, { width: 1240, height: 800 });
    await openTask(page, 'ready');
    await page.click('[data-panel-menu="finish"]');
    await page.clickText('.context-item', 'Merge When Ready, After a Review');
    await page.waitFor(`window.vixenFake.callsOf('set_merge_when_ready').length === 1`, 'merging when ready to be switched on');
    const [asked] = await page.calls('set_merge_when_ready');
    expect(asked).toMatchObject({ id: 'ready', on: true, review: true });

    const ready = await page.eval<Record<string, unknown>>(`window.__TAURI__.core.invoke('list_agents').then((agents) => agents.find((agent) => agent.id === 'ready'))`);
    await page.emit('agent-changed', { ...ready, merge_when_ready: { on: true, review: true, rounds: 0, reviewer: null } });
    await page.waitFor(`document.querySelector('#finish-bar')?.innerText.includes('Merges after review')`, 'the bar to say it waits for a review');
    await page.click('[data-panel-menu="finish"]');
    await page.waitFor(
        `[...document.querySelectorAll('.context-item')].some((item) => item.innerText.includes('After a Review') && item.getAttribute('aria-checked') === 'true')`,
        'the menu to tick it',
    );
    await page.clickText('.context-item', 'Merge When Ready, After a Review');
    await page.waitFor(`window.vixenFake.callsOf('set_merge_when_ready').length === 2`, 'a second pick to switch it off');
    expect((await page.calls('set_merge_when_ready'))[1]).toMatchObject({ on: false, review: true });
});

test('a task whose pull request was merged on GitHub offers to be archived', async () => {
    const page = await open({}, { width: 1240, height: 800 });
    await openTask(page, 'ready');
    const agents = await page.eval<{ id: string }[]>(`window.__TAURI__.core.invoke('list_agents')`);
    const ready = agents.find((agent) => agent.id === 'ready');
    await page.emit('agent-changed', {
        ...ready,
        status: 'idle',
        pull_request: 'https://github.com/acme/shop/pull/7',
        pull_request_watch: { state: 'MERGED', seen: [], status: null, error: null, fix_sent: false, merge_sent: false, missed: [] },
        merged: true,
    });
    await page.waitFor(`document.querySelector('.status-line')?.innerText.includes('Its pull request was merged.')`, 'the status line to offer archiving');
    expect(await page.text('#side-panel'), 'the side panel says so too').toContain('#7 · Merged');
    expect(await page.clipped('#agent-main')).toEqual([]);
    await page.click('.status-line [data-action="archive"]');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'the archive to be confirmed');
    await page.clickText('#dialog-actions button', 'Archive');
    await page.waitFor(`window.vixenFake.callsOf('archive_agent').length === 1`, 'the task to be archived');
});

test('a pull request shows how it stands, and a double click asks the agent once to fix it', async () => {
    const checks = [
        { name: 'tests <b>', outcome: 'failed' as const, url: 'https://github.com/acme/shop/runs/1' },
        { name: 'build', outcome: 'running' as const, url: null },
        { name: 'lint', outcome: 'passed' as const, url: 'https://github.com/acme/shop/runs/3' },
    ];
    const task = { id: 'pr', project_id: 'shop', title: 'Add a page' };
    const status = { checks, conflicts: true, review: 'changes_requested' as const, read_at: '2026-12-25T10:00:00Z' };
    const page = await open({ agents: [withPullRequest(task, status)], transcripts: { pr: [] } }, { width: 1240, height: 900 });
    await openTask(page, 'pr');
    const panel = '#pull-request-panel';
    const shown = await page.text(panel);
    for (const said of ['#7 · Open', 'Conflicts with main', 'tests <b>', 'Changes requested', 'Fix conflicts', 'Fix checks', 'Checked at']) expect(shown).toContain(said);
    expect(shown, 'only what failed is listed at first').not.toContain('lint');
    expect(await page.eval(`!!document.querySelector('.task-card[data-agent="pr"] .pr-sign.pr-bad')`)).toBe(true);
    expect(await page.clipped('#side-panel')).toEqual([]);

    await page.click(`${panel} [data-pull-request="checks"]`);
    await page.waitFor(`document.querySelector('${panel}').innerText.includes('lint')`, 'every check');
    await page.click(`${panel} a.pr-check`);
    await page.waitFor(`window.vixenFake.callsOf('open_url').length === 1`, 'the check to open');
    expect(await page.calls('open_url')).toEqual([{ url: 'https://github.com/acme/shop/runs/1' }]);

    // Two clicks in one go, before anything is drawn again, and one after.
    await page.eval(`window.vixenFake.hold('fix_pull_request')`);
    const fix = `${panel} [data-problem="conflicts"]`;
    await page.eval(`(() => { const button = document.querySelector('${fix}'); button.click(); button.click(); document.querySelector('${fix}').click(); })()`);
    expect(await page.calls('fix_pull_request')).toEqual([{ id: 'pr', problem: 'conflicts' }]);
    expect(await page.eval(`[...document.querySelectorAll('${panel} .pr-fixes button')].every((button) => button.disabled)`)).toBe(true);
    await page.emit('agent-changed', withPullRequest({ ...task, status: 'working', running: true }, status, { fix_sent: true }));
    await page.eval(`window.vixenFake.release('fix_pull_request')`);
    // Its turn is over, and GitHub wasn't read since.
    await page.emit('agent-changed', withPullRequest(task, status, { fix_sent: true }));
    await page.waitFor(`document.querySelector('${fix}')?.title.includes('was asked')`, 'the button to say it was asked');
    expect(await page.eval(`document.querySelector('${fix}').disabled`)).toBe(true);

    // GitHub works the conflict out again: nothing is said of it.
    await page.emit('agent-changed', withPullRequest(task, { ...status, conflicts: null, checks: [] }));
    await page.waitFor(`!document.querySelector('${fix}')`, 'the button to go');
    expect(await page.text(panel)).not.toMatch(/conflicts/i);
});

test('a pull request is checked again with its button, and says when what it shows is old', async () => {
    const task = { id: 'pr', project_id: 'shop', title: 'Add a page' };
    const page = await open({ agents: [withPullRequest(task, { conflicts: false })], transcripts: { pr: [] } }, { width: 1240, height: 900 });
    await openTask(page, 'pr');
    expect(await page.calls('agent_opened'), 'opening it has Rust look').toEqual([{ id: 'pr' }]);
    const refresh = '[data-pull-request="refresh"]';
    await page.eval(`window.vixenFake.hold('refresh_pull_request')`);
    await page.click(refresh);
    await page.waitFor(`document.querySelector('${refresh}').disabled && document.querySelector('${refresh}').innerText.includes('Checking')`, 'it to say it looks');
    await page.emit('agent-changed', withPullRequest(task, { conflicts: false }, { error: 'error connecting to api.github.com' }));
    await page.eval(`window.vixenFake.release('refresh_pull_request')`);
    await page.waitFor(`document.querySelector('${refresh}').innerText.includes('Old: from')`, 'it to say it is old');
    expect(await page.text('#pull-request-panel'), 'what was known stays').toContain('No conflicts with main');
    expect(await page.calls('refresh_pull_request')).toHaveLength(1);
    expect(await page.clipped('#side-panel')).toEqual([]);
});

test('Settings keeps merged tasks in the archive until switched off', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="agents"]');
    expect(await page.eval(`document.querySelector('[data-toggle-pref="archive_merged"]').getAttribute('aria-checked')`)).toBe('true');
    await page.click('[data-toggle-pref="archive_merged"]');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').length > 0`, 'the preferences to be saved');
    const saved = (await page.calls('save_preferences')).at(-1) as { preferences: { archive_merged: boolean } };
    expect(saved.preferences.archive_merged).toBe(false);
});

test('Settings archives tasks merged on GitHub once switched on', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="agents"]');
    expect(await page.eval(`document.querySelector('[data-toggle-pref="archive_merged_on_github"]').getAttribute('aria-checked')`)).toBe('false');
    await page.click('[data-toggle-pref="archive_merged_on_github"]');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').length > 0`, 'the preferences to be saved');
    const saved = (await page.calls('save_preferences')).at(-1) as { preferences: { archive_merged_on_github: boolean } };
    expect(saved.preferences.archive_merged_on_github).toBe(true);
});

test('an archived task waits under Archived, a search finds it by what was said, and Restore brings it back', async () => {
    const page = await open({}, { width: 1240, height: 800 });
    await openTask(page, 'ready');
    await page.click('[data-panel-menu="finish"]');
    await page.clickText('.context-item', 'Archive…');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'the archive to be confirmed');
    expect(await page.text('#dialog-body')).toContain('vixen/add-a-confirmation-page-after-signing-up');
    await page.clickText('#dialog-actions button', 'Archive');
    await page.waitFor(`window.vixenFake.callsOf('archive_agent').length === 1`, 'the task to be archived');

    await page.waitFor(`!document.querySelector('.task-card[data-agent="ready"]')`, 'the task to leave the list');
    await page.waitFor(`document.querySelector('#archived-bar')`, 'the open task to show as archived');
    expect(await page.text('#archived-bar')).toContain('Its branch vixen/add-a-confirmation-page-after-signing-up and conversation are kept.');
    expect(await page.text('#agent-body'), 'its conversation stays readable').toContain('confirmation page');
    expect(await page.visible('#agent-input'), 'no composer while archived').toBe(false);
    expect(await page.clipped('#agent-main')).toEqual([]);
    expect(await page.text('[data-toggle-group="archived"]')).toContain('Archived');

    // Closed until opened, or until a search has hits in it.
    await page.click('[data-action="new-task"]');
    await page.waitFor(`!document.querySelector('.archived-card')`, 'the Archived group to be closed');
    await page.click('#task-search');
    await page.type('signup mail');
    await page.waitFor(`document.querySelector('.archived-card[data-archived="ready"]')`, 'the search to find it by its conversation');
    expect(await page.text('.archived-card[data-archived="ready"] .task-snippet')).toContain('linked it from the signup mail');
    await page.click('.archived-card[data-archived="ready"]');
    await page.waitFor(`document.querySelector('.crumb-title')?.innerText.includes('Add a confirmation page')`, 'the archived task to open');

    await page.click('#archived-bar [data-action="restore"]');
    await page.waitFor(`window.vixenFake.callsOf('restore_agent').length === 1`, 'the task to be restored');
    await page.waitFor(`document.querySelector('#agent-input')`, 'the composer to come back');
    expect(await page.visible('#archived-bar')).toBe(false);
    expect(await page.text('#status-line')).toContain('Setting up the worktree');
    expect(await page.visible('.task-group-archive'), 'the archive is empty again').toBe(false);
});

test('an archived task’s conversation offers no Fork From Here, Restore Files, Allow or Deny', async () => {
    const old = archivedTask({ id: 'old', project_id: 'shop', title: 'Speed up the cart', status: 'idle', checkpoints: [{ entry: 0, commit: 'a' }] });
    const transcript: Entry[] = [
        { kind: 'user', text: 'Speed up the cart.' },
        { kind: 'permission', request_id: 'r1', tool_name: 'Bash', summary: 'npm install', input: { command: 'npm install' }, decision: null },
    ];
    const page = await open({ archived: [old], transcripts: { old: transcript } });
    await page.click('[data-toggle-group="archived"]');
    await page.click('.archived-card[data-archived="old"]');
    await page.waitFor(`document.querySelector('#agent-body')?.innerText.includes('Speed up the cart.')`, 'the archived conversation');
    expect(await page.eval<number>(`document.querySelectorAll('#agent-body :is([data-fork-from], [data-restore], [data-permission])').length`)).toBe(0);
});

test('Add project lists the projects Claude Code worked in and adds the one picked', async () => {
    const page = await open({ found: [{ path: '/Users/me/code/blog', name: 'blog', remote: 'github.com/me/blog', last_used: new Date().toISOString() }] });
    await page.click('[data-action="add-project"]');
    await page.waitFor(`document.querySelector('.palette-crumb')?.innerText === 'Add project'`, 'Add project');
    await page.waitFor(`document.querySelector('.palette-item.active')?.innerText.includes('github.com/me/blog')`, 'the found project');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('add_project').length === 1`, 'the project to be added');
    expect((await page.calls('add_project'))[0]).toEqual({ path: '/Users/me/code/blog' });
    await page.waitFor(`document.querySelector('#agent-main')?.innerText.includes('blog')`, 'a new task in the added project');
});

test('a typed path lists its folders, goes into one that is no project, and adds the repository in it', async () => {
    const page = await open();
    await page.press('k', { meta: true });
    await page.type('add project');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('.palette-crumb')`, 'Add project');
    await page.type('~/code/s');
    await page.waitFor(`document.querySelectorAll('[data-palette-index]').length === 3`, 'the two folders and Finder');
    expect(await page.text('#palette-list')).toContain('shopfront');
    await page.press('ArrowDown');
    expect(await page.text('.palette-item.active')).toContain('side-projects');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('#palette-input').value === '~/code/side-projects/'`, 'the path to go into the folder');
    await page.waitFor(`document.querySelector('.palette-item.active')?.innerText.includes('game')`, 'the folder in it');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('add_project').length === 1`, 'the repository to be added');
    expect((await page.calls('add_project'))[0]).toEqual({ path: '/Users/me/code/side-projects/game' });

    await page.press('k', { meta: true });
    await page.type('add project');
    await page.press('Enter');
    await page.type('~/nowhere/');
    await page.waitFor(`document.querySelector('.palette-problem')?.innerText.includes('No such file')`, 'why the path can’t be listed');
    await page.press('Escape');
    await page.waitFor(`document.querySelector('#palette').hidden`, 'the palette to close');
});

test('without a project of their own, a new chat just asks, in No project', async () => {
    const page = await open({ noProjects: true, scratch: true, agents: [] });
    expect(await page.text('#new-task-heading')).toBe('What should we work on?');
    expect(await page.text('#project-slot')).toContain('No project');
    expect(await page.text('#task-list')).toContain('Ask anything, or add a project');
    await page.click('#new-agent-input');
    await page.type('What is a good name for a cat?');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('create_agent').length === 1`, 'the chat to start');
    expect((await page.calls('create_agent'))[0]).toMatchObject({ projectId: 'scratch', prompt: 'What is a good name for a cat?' });
    expect(await page.calls('project_branches'), 'No project has no branches to pick').toEqual([]);
    await page.waitFor(`document.querySelector('.crumbs')?.innerText.includes('No project')`, 'the chat to open under No project');
});

test('the project menu offers No project first, and New project names a folder and starts a task in it', async () => {
    const page = await open({ scratch: true, newProjectPath: '/Users/me/code/zoo' });
    await page.click('[data-agent-project-menu]');
    expect(await page.text('#project-menu-list .project-option')).toContain('No project');
    await page.click('[data-choose-project="scratch"]');
    await page.waitFor(`document.querySelector('#new-task-heading')?.innerText === 'What should we work on?'`, 'No project to be picked');
    expect(await page.visible('#project-slot .project-label-branch'), 'and no branch').toBe(false);

    await page.click('[data-agent-project-menu]');
    await page.click('[data-action="new-project"]');
    await page.waitFor(`window.vixenFake.callsOf('create_project').length === 1`, 'the project to be created');
    expect((await page.calls('create_project'))[0]).toEqual({ path: '/Users/me/code/zoo' });
    await page.waitFor(`document.querySelector('#new-task-heading')?.innerText.includes('Zoo')`, 'a new task in the new project');
});

test('a folder without git is made a repository once the user agrees, and a typed new name is created', async () => {
    const page = await open({ found: [{ path: '/Users/me/plain', name: 'plain', remote: '', last_used: new Date().toISOString() }] });
    await page.click('[data-action="add-project"]');
    await page.waitFor(`document.querySelector('.palette-item.active')?.innerText.includes('plain')`, 'the found folder');
    await page.press('Enter');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'the question');
    expect(await page.text('#dialog-title')).toBe('Make “plain” a git repository?');
    await page.clickText('#dialog button', 'Make It a Repository');
    await page.waitFor(`window.vixenFake.callsOf('create_project').length === 1`, 'the repository to be made');
    expect((await page.calls('create_project'))[0]).toEqual({ path: '/Users/me/plain' });
    expect(await page.calls('add_project')).toEqual([]);

    await page.press('k', { meta: true });
    await page.type('add project');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('.palette-crumb')`, 'Add project');
    await page.type('~/code/zoo');
    await page.waitFor(`document.querySelector('.palette-item.active')?.innerText.includes('Create “zoo”')`, 'the offer to create it');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('create_project').length === 2`, 'the new project');
    expect((await page.calls('create_project'))[1]).toEqual({ path: '~/code/zoo' });
    await page.waitFor(`document.querySelector('#new-task-heading')?.innerText.includes('Zoo')`, 'a new task in it');
});

test('an effort that can’t be set doesn’t undo the one picked after it', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.eval(`window.vixenFake.refuse('set_agent_effort', 'The agent is being set up. Try again in a moment.', 1)`);
    await page.eval(`window.vixenFake.hold('set_agent_effort')`);
    await page.click('#model-slot [data-agent-model-menu]');
    await page.click('[data-agent-effort="low"]');
    await page.click('[data-agent-effort="max"]');
    await page.waitFor(`window.vixenFake.callsOf('set_agent_effort').length === 2`, 'both efforts to be sent');
    await page.eval(`window.vixenFake.release('set_agent_effort')`);
    await page.waitFor(`document.querySelector('.toast.error')`, 'the first to be refused');
    expect(await page.text('#model-slot .dropdown-button-detail')).toBe('Max');
    await page.eval(`document.querySelectorAll('.toast.error').forEach((toast) => toast.remove())`);
});

test('the model menu finds a model as you type, picks one with ⌘ and a digit, and sets effort beside it', async () => {
    const claude = provider({
        id: 'claude_code',
        kind: 'claude_code',
        name: 'Claude Code',
        key_hint: '',
        models: ['opus', 'sonnet', 'haiku'],
        available: [model('opus', 'Opus'), model('sonnet', 'Sonnet'), model('haiku', 'Haiku')],
    });
    const page = await open({
        kinds: [
            kind({ id: 'claude_code', name: 'Claude Code', auth: 'none', api: 'claude_code', builtin: true }),
            kind({ id: 'openrouter', name: 'OpenRouter', auth: 'bearer', api: 'open_ai' }),
        ],
        providers: [
            claude,
            provider({
                id: 'or',
                models: ['anthropic/claude-haiku', 'openai/gpt-5'],
                available: [model('anthropic/claude-haiku', 'Claude Haiku'), model('openai/gpt-5', 'GPT-5')],
            }),
        ],
        preferences: { provider: 'claude_code', model: 'opus' },
    });
    await page.click('#model-slot [data-agent-model-menu]');
    await page.waitFor(`document.activeElement?.id === 'model-search'`, 'the search to take the keyboard');
    expect(await page.text('[data-model-rail="claude_code"][aria-selected="true"]').catch(() => 'missing'), 'it opens on the picked model’s provider').toBe('');
    expect(await page.eval<string[]>(`[...document.querySelectorAll('.model-menu-list .model-key')].map((key) => key.innerText)`), 'the default and three models').toEqual([
        '⌘1',
        '⌘2',
        '⌘3',
        '⌘4',
    ]);

    await page.type('haiku');
    await page.waitFor(`document.querySelectorAll('.model-menu-list [data-agent-model]').length === 2`, 'a Haiku from each provider');
    await page.press('2', { meta: true });
    await page.waitFor(`!document.querySelector('#model-slot .dropdown-menu')`, 'picking to close the menu');

    await page.click('#model-slot [data-agent-model-menu]');
    await page.waitFor(`document.querySelector('[data-agent-model="or|anthropic/claude-haiku"].selected')`, 'the second match to be the one picked');
    expect(await page.eval<string | null>(`document.querySelector('[data-model-rail].active')?.dataset.modelRail`), 'the menu opens on its provider').toBe('or');
    expect(await page.text('.model-col-head'), 'effort names the model it is for').toContain('Haiku');
    await page.eval(`document.querySelector('#model-slot .model-menu').dataset.first = 'yes'`);
    await page.waitFor(
        `!document.getAnimations().some((animation) => animation.playState === 'running' && animation.effect?.getTiming().iterations !== Infinity)`,
        'the bars to finish filling',
    );
    const left = await page.eval<boolean>(
        `[...document.querySelectorAll('.effort-line')].every((row) => row.querySelector('.effort-bar').getBoundingClientRect().right <= row.querySelector('.effort-name').getBoundingClientRect().left)`,
    );
    expect(left, 'each bar sits left of its name').toBe(true);
    const bars = await page.eval<number[]>(
        `[...document.querySelectorAll('.effort-line .effort-bar')].map((bar) => Math.round((bar.querySelector('i').getBoundingClientRect().width / bar.getBoundingClientRect().width) * 5))`,
    );
    expect(bars, 'each level’s bar fills one fifth more').toEqual([0, 1, 2, 3, 4, 5]);
    await page.click('[data-agent-effort="max"]');
    await page.waitFor(`document.querySelector('#model-slot .dropdown-button-detail')?.innerText === 'Max'`, 'the effort beside the model');
    expect(await page.eval<string>(`document.querySelector('.effort-line.selected')?.dataset.agentEffort`)).toBe('max');
    expect(await page.eval<string>(`document.querySelector('#model-slot .model-menu')?.dataset.first`), 'the menu stays open, not drawn again').toBe('yes');
    const rows = await page.eval<number[]>(
        `[...document.querySelectorAll('.model-menu-list [data-agent-model], .effort-line')].map((row) => Math.round(row.getBoundingClientRect().height))`,
    );
    expect(new Set(rows).size, 'effort rows are as tall as model rows').toBe(1);
    await page.press('Escape');
    await page.click('#new-agent-input');
    await page.type('Speed up search');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('create_agent').length === 1`, 'the agent to start');
    expect((await page.calls('create_agent'))[0]).toMatchObject({ effort: 'max', choice: { provider: 'or', model: 'anthropic/claude-haiku' } });
});

test('a screenshot in the conversation is loaded once and still shows when its group is opened', async () => {
    const shooter = agent({ id: 'shooter', project_id: 'shop', title: 'Check the header', status: 'idle' });
    const transcript: Entry[] = [
        { kind: 'user', text: 'Check the header.' },
        { kind: 'tool', id: 't1', name: 'browser_screenshot', summary: 'browser_screenshot', input: {}, output: 'Taken', is_error: false, image: '/attachments/shooter/shot.png' },
        { kind: 'assistant', text: 'It looks right.' },
    ];
    const page = await open({ agents: [shooter], transcripts: { shooter: transcript } });
    await openTask(page, 'shooter');
    await page.waitFor(`document.querySelector('.tool-image')?.naturalWidth > 0`, 'the screenshot');
    await page.click('.tool-group-row');
    await page.waitFor(`document.querySelector('.tool-group.open .tool-image')?.naturalWidth > 0`, 'the screenshot in the opened group');
    expect(await page.calls('attachment_data'), 'loaded once').toHaveLength(1);
});

/** Whether every checkbox on the page is drawn in Vixen's accent colour, and there is one. */
const CHECKBOXES_IN_ACCENT = `(() => {
    const probe = document.body.appendChild(document.createElement('i'));
    probe.style.color = 'var(--accent)';
    const accent = getComputedStyle(probe).color;
    probe.remove();
    const boxes = [...document.querySelectorAll('input[type="checkbox"]')];
    return boxes.length > 0 && boxes.every((box) => getComputedStyle(box).accentColor === accent);
})()`;

/** A screenshot the agent kept as one side of `page`, saved at `image`. */
function kept(id: string, side: 'before' | 'after', page: string, image: string, size?: string): Entry {
    return { kind: 'tool', id, name: 'browser_screenshot', summary: `${page}, ${side}`, input: {}, output: 'Taken', is_error: false, image, compared: { side, page, size } };
}

test('before and after pictures lie under a slider, each named only while it shows', async () => {
    const restyled = agent({ id: 'restyled', project_id: 'shop', title: 'Restyle the checkout', status: 'idle' });
    const transcript = [{ kind: 'user', text: 'Restyle the checkout.' } satisfies Entry, kept('t1', 'before', 'Checkout', '/compare-before.jpg')];
    const page = await open({ agents: [restyled], transcripts: { restyled: transcript } });
    await openTask(page, 'restyled');
    await page.waitFor(`document.querySelector('.side-panel [data-agent-view="compare"]')`, 'the row in the panel');
    await page.click('#view-tabs [data-agent-view="compare"]');
    expect(await page.text('.compare-head')).toContain('No after picture yet');
    await page.waitFor(`document.querySelector('.compare-before img')?.naturalWidth > 0`, 'the only picture');
    await page.click('.compare-before img');
    await page.waitFor(`document.querySelector('.image-preview')`, 'the picture to open large');
    await page.press('Escape');

    await page.emit('agent-entry', { agent_id: 'restyled', index: 2, entry: kept('t2', 'after', 'checkout', '/compare-after.jpg') });
    await page.waitFor(`[...document.querySelectorAll('.compare-stage img')].filter((image) => image.naturalWidth > 0).length === 2`, 'both pictures');
    expect(await page.text('.compare-stage'), 'named on the pictures here').toMatch(/Before\s+After/);
    const [before, after, stage] = [await page.box('.compare-before img'), await page.box('.compare-after img'), await page.box('.compare-stage')];
    expect([after.x, after.y, after.width], 'the pictures lie exactly on each other').toEqual([before.x, before.y, before.width]);
    expect(stage.height, 'as tall as the taller one').toBeGreaterThanOrEqual(after.height);

    const split = async () => {
        const line = await page.box('.compare-line');
        return (line.x + line.width / 2 - before.x) / before.width;
    };
    expect(await split()).toBeCloseTo(0.5, 2);
    // Which names are on top: the range over the pictures takes the pointer, so look under it.
    const named = () =>
        page.eval<string[]>(`[...document.querySelectorAll('.compare-tag')].filter((tag) => {
            const { x, y, width, height } = tag.getBoundingClientRect();
            return document.elementsFromPoint(x + width / 2, y + height / 2).find((element) => element.closest('figure')) === tag;
        }).map((tag) => tag.textContent)`);
    expect(await named()).toEqual(['Before', 'After']);
    await page.click('.compare-range');
    for (const [key, shown] of [
        ['Home', 'Before'],
        ['End', 'After'],
    ] as const) {
        await page.press(key);
        expect(await named(), `only ${shown} shows, and is named`).toEqual([shown]);
        const [handle, line, body] = [await page.box('.compare-handle'), await page.box('.compare-line'), await page.box('#agent-body')];
        expect(handle.x + handle.width / 2, 'the handle stays on its line').toBeCloseTo(line.x + line.width / 2, 1);
        expect(handle.x, 'whole on the left').toBeGreaterThanOrEqual(body.x);
        expect(handle.x + handle.width, 'and on the right').toBeLessThanOrEqual(body.x + body.width);
        expect(
            await page.eval<boolean>(`document.querySelector('#agent-body').scrollWidth <= document.querySelector('#agent-body').clientWidth`),
            'nothing to scroll to sideways',
        ).toBe(true);
    }
    // Pressing on the pictures brings the line to the pointer, and dragging takes it along.
    const y = Math.max(before.y, 0) + 150;
    const at = (share: number) => ({ x: before.x + before.width * share, y, button: 'left', clickCount: 1 });
    await page.mouse('mousePressed', at(0.25));
    expect(await split(), 'where it was pressed').toBeCloseTo(0.25, 1);
    await page.mouse('mouseMoved', { ...at(0.8), buttons: 1 });
    await page.mouse('mouseReleased', at(0.8));
    expect(await split(), 'where it was dragged').toBeCloseTo(0.8, 1);
    const dragged = await split();
    await page.press('ArrowLeft');
    expect(await split(), 'the arrow keys move it too').toBeLessThan(dragged);
    const left = await split();

    // A new after picture keeps the slider where it is, and so does looking elsewhere.
    await page.emit('agent-entry', { agent_id: 'restyled', index: 3, entry: kept('t3', 'after', 'Checkout', '/compare-after-2.jpg') });
    await page.waitFor(`document.querySelector('.compare-after img')?.dataset.attachment === '/compare-after-2.jpg'`, 'the newer after');
    expect(await split()).toBeCloseTo(left, 3);
    await page.click('#view-tabs [data-agent-view="chat"]');
    await page.waitFor(`document.querySelector('.composer')`, 'the conversation');
    expect(await page.text('#agent-body'), 'the conversation names them too').toMatch(/Before · Checkout/);
    await page.click('#view-tabs [data-agent-view="compare"]');
    await page.waitFor(`document.querySelector('.compare-after img')?.naturalWidth > 0`, 'the pictures again');
    expect(await split()).toBeCloseTo(left, 3);
    expect(await page.visible('.compare-handle')).toBe(true);
    expect(await page.overflowsSideways()).toBe(false);
});

test('pictures of different sizes never share a slider, and a phone’s are no wider than the phone', async () => {
    const restyled = agent({ id: 'restyled', project_id: 'shop', title: 'Restyle the checkout', status: 'idle' });
    const phone = 'phone 390×844';
    const transcript: Entry[] = [
        { kind: 'user', text: 'Restyle the checkout.' },
        kept('t1', 'before', 'Checkout', '/compare-before.jpg'),
        kept('t2', 'after', 'Checkout', '/compare-after.jpg', phone),
        kept('t3', 'before', 'Cart', '/compare-before.jpg', phone),
        kept('t4', 'after', 'Cart', '/compare-after.jpg', phone),
    ];
    const page = await open({ agents: [restyled], transcripts: { restyled: transcript } });
    await openTask(page, 'restyled');
    await page.click('#view-tabs [data-agent-view="compare"]');
    await page.waitFor(`[...document.querySelectorAll('.compare img')].filter((image) => image.naturalWidth > 0).length === 4`, 'the pictures');
    const heads = await page.eval<string[]>(`[...document.querySelectorAll('.compare-head')].map((head) => head.innerText.replace(/\\s+/g, ' '))`);
    expect(heads).toEqual([
        'Checkout After picture is at another size: phone 390×844',
        'Checkout Phone 390×844 Before picture is at another size: desktop 1280×800',
        'Cart Phone 390×844',
    ]);
    expect(await page.eval(`document.querySelectorAll('.compare-stage').length`), 'only the pair that fits').toBe(1);
    expect((await page.box('.compare-stage')).width).toBe(390);
    expect(await page.overflowsSideways()).toBe(false);
});

test('a task without pictures to compare has no Before and after view', async () => {
    const page = await open();
    await openTask(page, 'ready');
    expect(await page.visible('[data-agent-view="changes"]')).toBe(true);
    expect(await page.visible('[data-agent-view="compare"]')).toBe(false);
});

test('an image in the conversation opens large on a click, and Escape or a click closes it', async () => {
    const shared = agent({ id: 'shared', project_id: 'shop', title: 'Fix the header', status: 'idle' });
    const transcript: Entry[] = [{ kind: 'user', text: 'The header overlaps here.', images: ['/attachments/shared/header.png'] }];
    const page = await open({ agents: [shared], transcripts: { shared: transcript } });
    await openTask(page, 'shared');
    await page.waitFor(`document.querySelector('.message-image')?.naturalWidth > 0`, 'the image');

    await page.click('.message-image');
    await page.waitFor(`document.querySelector('.image-preview img')?.complete`, 'the preview');
    const large = await page.box('.image-preview img');
    const small = await page.box('.message-image');
    expect(large.width, 'larger than in the message').toBeGreaterThan(small.width * 2);
    await page.press('Escape');
    await page.waitFor(`!document.querySelector('.image-preview')`, 'Escape to close it');
    expect(await page.visible('.crumb-title'), 'and only the preview: the task stays open').toBe(true);

    await page.click('.message-image');
    await page.click('.image-preview');
    await page.waitFor(`!document.querySelector('.image-preview')`, 'a click to close it');
});

test('Take Screenshot ends every right-click menu and says the picture is on the clipboard', async () => {
    const page = await open();
    for (const where of ['#new-task-heading', '.sidebar']) {
        await page.rightClick(where);
        await page.waitFor(`document.querySelector('.context-menu')?.innerText.includes('Take Screenshot')`, `the menu on ${where}`);
        await page.press('Escape');
        await page.waitFor(`!document.querySelector('.context-menu')`, 'the menu to close');
    }
    await page.rightClick('#new-task-heading');
    await page.clickText('.context-menu button', 'Take Screenshot');
    await page.waitFor(`window.vixenFake.callsOf('take_screenshot').length === 1`, 'the screenshot to be taken');
    await page.waitFor(`document.querySelector('#toasts')?.innerText.includes('on the clipboard')`, 'the toast');
    expect(await page.eval<boolean>(`!document.querySelector('.context-menu')`), 'the menu is gone, out of the picture').toBe(true);
});

test('Fork From Here and Restore Files are small icons beside a message, named by their tooltips', async () => {
    const done = agent({
        id: 'done',
        project_id: 'shop',
        title: 'Add a footer',
        status: 'idle',
        branch: 'vixen/add-a-footer',
        base_commit: 'abc123',
        checkpoints: [{ entry: 0, commit: 'def456' }],
    });
    const page = await open({
        agents: [done],
        transcripts: {
            done: [
                { kind: 'user', text: 'Add a footer.' },
                { kind: 'assistant', text: 'Added.' },
            ],
        },
    });
    await openTask(page, 'done');
    await page.waitFor(`document.querySelector('[data-fork-from="0"]')`, 'Fork From Here');
    for (const selector of ['[data-fork-from="0"]', '[data-restore="0"]']) {
        const button = await page.box(selector);
        expect(button.width, `${selector} is an icon, not a word`).toBeLessThanOrEqual(24);
        expect(await page.text(selector)).toBe('');
    }
    expect(await page.eval<string>(`document.querySelector('[data-fork-from="0"]').getAttribute('aria-label')`)).toBe('Fork From Here');
    expect(await page.eval<string>(`document.querySelector('[data-restore="0"]').title`)).toContain('Restore Files');
});

/** Catch what the page puts on the clipboard in `window.copied`. */
async function catchClipboard(page: Page): Promise<void> {
    await page.eval(`Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: async (text) => { window.copied = text; } } })`);
}

test('each message and reply has a Copy button that copies it and shows a check mark', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await catchClipboard(page);

    await page.hover('.message-assistant[data-entry="2"]');
    const reply = '.message-assistant [data-copy-entry="2"]';
    await page.waitFor(`getComputedStyle(document.querySelector('${reply}')).opacity === '1'`, 'Copy to show on the reply');
    expect((await page.box(reply)).width, 'an icon, not a word').toBeLessThanOrEqual(24);
    expect(await page.eval<string>(`document.querySelector('${reply}').getAttribute('aria-label')`)).toBe('Copy Reply');
    await page.click(reply);
    await page.waitFor(
        `window.copied === 'I added a **confirmation page** at \`/confirm\` and linked it from the signup mail. The route is in \`server.js\`.'`,
        'the reply as Markdown',
    );
    expect(await page.eval<boolean>(`document.querySelector('${reply}').classList.contains('copied')`), 'a check mark says it copied').toBe(true);
    expect(await page.text('#toasts'), 'without a toast as well').toBe('');

    await page.hover('.message-user[data-entry="0"]');
    await page.click('.message-user [data-copy-entry="0"]');
    await page.waitFor(`window.copied === 'Add a confirmation page after signing up.'`, 'the message as typed');
    await page.waitFor(`!document.querySelector('${reply}').classList.contains('copied')`, 'the check mark to go again');
});

test('a reply gets a thumbs up or down that stays, and Redo asks before files go back', async () => {
    const done = agent({ id: 'done', project_id: 'shop', title: 'Add a footer', base_commit: 'abc123', checkpoints: [{ entry: 0, commit: 'def456' }] });
    const transcript: Entry[] = [
        { kind: 'user', text: 'Add a footer.' },
        { kind: 'assistant', text: 'Added.' },
    ];
    const page = await open({ agents: [done], transcripts: { done: transcript } });
    await openTask(page, 'done');
    const pressed = (good: boolean) => `document.querySelector('[data-rate-entry="1"][data-good="${good}"]').getAttribute('aria-pressed') === 'true'`;

    await page.hover('.message-assistant[data-entry="1"]');
    const labels = await page.eval<string[]>(`[...document.querySelectorAll('.message-assistant .message-actions button')].map((button) => button.getAttribute('aria-label'))`);
    expect(labels).toEqual(['Good Reply', 'Bad Reply', 'Redo Reply', 'Copy Reply']);
    await page.click('[data-rate-entry="1"][data-good="true"]');
    await page.waitFor(pressed(true), 'the thumbs up');
    await page.click('[data-rate-entry="1"][data-good="false"]');
    await page.waitFor(`${pressed(false)} && !(${pressed(true)})`, 'the thumbs down in its place');
    await page.hover('.message-user[data-entry="0"]');
    await page.waitFor(`getComputedStyle(document.querySelector('.message-rate.rated')).opacity === '1'`, 'the rating to stay without the pointer');
    await page.click('[data-rate-entry="1"][data-good="false"]');
    await page.waitFor(`!document.querySelector('.message-rate.rated')`, 'the rating to be taken back');
    expect((await page.calls('rate_reply')).map((call) => call.good)).toEqual([true, false, null]);

    await page.click('[data-redo-entry="1"]');
    expect(await page.text('#dialog-title')).toBe('Redo this reply?');
    await page.clickText('#dialog-actions button', 'Cancel');
    expect(await page.calls('redo_reply')).toEqual([]);
    await page.click('[data-redo-entry="1"]');
    await page.clickText('#dialog-actions button', 'Redo reply');
    await page.waitFor(`window.vixenFake.callsOf('redo_reply').length === 1`, 'the redo');
    expect(await page.calls('redo_reply')).toEqual([{ id: 'done', reply: 1 }]);
});

test('discarding a task shows it being discarded until its worktree is gone', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.eval(`window.vixenFake.hold('discard_agent')`);
    await page.click('[data-panel-menu="finish"]');
    await page.clickText('.context-item', 'Discard');
    await page.clickText('#dialog-actions button', 'Discard');

    const card = '.task-card[data-agent="ready"]';
    await page.waitFor(`document.querySelector('${card}')?.classList.contains('removing')`, 'the card to show it is going');
    expect(await page.text(card)).toContain('Discarding');
    expect(await page.text('#status-line')).toContain('Discarding');
    expect(await page.text('#finish-bar')).toContain('Discarding');
    expect(await page.eval<boolean>(`document.querySelector('[data-panel-menu="finish"]').disabled`), 'nothing else to do with it meanwhile').toBe(true);

    await page.eval(`window.vixenFake.release('discard_agent')`);
    await page.waitFor(`!document.querySelector('${card}')`, 'the task to go');
    await page.waitFor(`document.querySelector('#toasts')?.innerText.includes('Agent discarded')`, 'the toast');
    expect(await page.calls('discard_agent')).toEqual([{ id: 'ready' }]);
});

test('deleting an archived task shows it being deleted until it is gone', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.click('[data-panel-menu="finish"]');
    await page.clickText('.context-item', 'Archive…');
    await page.clickText('#dialog-actions button', 'Archive');
    await page.waitFor(`document.querySelector('#archived-bar')`, 'the task to be archived');

    await page.eval(`window.vixenFake.hold('discard_agent')`);
    await page.click('#archived-bar [data-action="delete-archived"]');
    await page.clickText('#dialog-actions button', 'Delete');
    await page.waitFor(`document.querySelector('#archived-bar')?.innerText.includes('Deleting')`, 'the bar to say it is being deleted');
    expect(await page.eval<boolean[]>(`[...document.querySelectorAll('#archived-bar button')].map((button) => button.disabled)`), 'Delete and Restore wait').toEqual([true, true]);
    expect(await page.text('.archived-card[data-archived="ready"]')).toContain('Deleting');

    await page.eval(`window.vixenFake.release('discard_agent')`);
    await page.waitFor(`!document.querySelector('#archived-bar') && !document.querySelector('.archived-card')`, 'the task to go');
    await page.waitFor(`document.querySelector('#toasts')?.innerText.includes('Task deleted')`, 'the toast');
});

test('while a task commits, its menus offer no second commit, even once its panel is drawn again', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.eval(`window.vixenFake.hold('commit_agent')`);
    await page.click('[data-panel-menu="finish"]');
    await page.clickText('.context-item', 'Commit');
    await page.waitFor(`window.vixenFake.callsOf('commit_agent').length === 1`, 'the commit to start');
    const ready = (await page.eval<{ id: string }[]>(`window.__TAURI__.core.invoke('list_agents')`)).find((task) => task.id === 'ready');
    await page.emit('agent-changed', ready);
    await page.waitFor(`document.querySelector('#finish-bar')?.innerText.includes('Committing…')`, 'the bar to still say it commits');
    expect(await page.eval<boolean>(`document.querySelector('[data-panel-menu="finish"]').disabled`)).toBe(true);

    await page.rightClick('.task-card[data-agent="ready"]');
    await page.waitFor(`document.querySelector('.context-item')`, 'the card’s menu');
    const disabled = await page.eval<string[]>(`[...document.querySelectorAll('.context-item:disabled')].map((item) => item.innerText.trim())`);
    expect(disabled).toEqual(expect.arrayContaining(['Commit', 'Commit & Push', 'Archive…']));
    await page.press('Escape');

    await page.eval(`window.vixenFake.release('commit_agent')`);
    await page.waitFor(`!document.querySelector('[data-panel-menu="finish"]').disabled`, 'the bar to be offered again');
    expect(await page.calls('commit_agent')).toHaveLength(1);
});

test('Commit and Commit and Push need no message, and a pull request’s title and description are written for it', async () => {
    const page = await open();
    await openTask(page, 'ready');

    await page.click('[data-panel-menu="finish"]');
    await page.clickText('.context-item', 'Commit');
    await page.waitFor(`window.vixenFake.callsOf('commit_agent').length === 1`, 'the commit');
    expect(await page.calls('commit_agent')).toEqual([{ id: 'ready', message: '' }]);
    await page.waitFor(`document.querySelector('#toasts')?.innerText.includes('Committed “Add the confirmation page”')`, 'what was committed');

    await page.click('[data-panel-menu="finish"]');
    await page.clickText('.context-item', 'Commit and Push');
    await page.waitFor(`window.vixenFake.callsOf('push_agent').length === 1`, 'the push');
    expect(await page.calls('push_agent')).toEqual([{ id: 'ready', message: '' }]);

    await page.click('[data-panel-menu="finish"]');
    await page.clickText('.context-item', 'Open Pull Request');
    await page.waitFor(
        `document.querySelector('#dialog-body textarea')?.value === 'Add a confirmation page\\n\\nIt links from the signup mail.'`,
        'the written title and description',
    );
    expect(await page.calls('write_commit_message')).toEqual([{ id: 'ready', wholeBranch: true }]);
    expect(await page.eval<boolean>(`document.querySelector('#dialog-body textarea').disabled`), 'and it can be changed').toBe(false);
    await page.clickText('#dialog-actions button', 'Open pull request');
    await page.waitFor(`window.vixenFake.callsOf('open_pull_request').length === 1`, 'the pull request');
    expect(await page.calls('open_pull_request')).toEqual([{ id: 'ready', message: 'Add a confirmation page\n\nIt links from the signup mail.' }]);
});

test('Commit on a right-clicked task never commits the task opened while it loads', async () => {
    const task = (id: string, title: string) => agent({ id, project_id: 'shop', title, base_commit: 'abc123', status: 'idle', changed_files: ['server.js'] });
    const page = await open({ agents: [task('first', 'Serve the confirmation page'), task('other', 'Tidy the server')] });
    await openTask(page, 'other');
    await page.eval(`window.vixenFake.hold('agent_transcript')`);
    await page.rightClick('.task-card[data-agent="first"]');
    await page.clickText('.context-item', 'Commit');
    await page.waitFor(`document.querySelector('.crumb-title').textContent === 'Serve the confirmation page'`, 'the right-clicked task to open');
    await page.click('.task-card[data-agent="other"]');
    await page.waitFor(`document.querySelector('.crumb-title').textContent === 'Tidy the server'`, 'the other task to open');
    await page.eval(`window.vixenFake.release('agent_transcript')`);
    await page.waitFor(
        `window.vixenFake.callsOf('commit_agent').length || document.querySelector('#toasts').innerText.includes('Nothing was done')`,
        'the menu’s action to be over',
    );
    expect(await page.calls('commit_agent')).toEqual([]);

    await page.rightClick('.task-card[data-agent="first"]');
    await page.clickText('.context-item', 'Commit');
    await page.waitFor(`window.vixenFake.callsOf('commit_agent').length === 1`, 'the commit');
    expect(await page.calls('commit_agent')).toEqual([{ id: 'first', message: '' }]);
});

test('typing a slash offers the agent’s commands, and Enter runs the one marked', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.click('#agent-input');
    await page.type('/');
    await page.waitFor(`document.querySelector('.command-menu')?.innerText.includes('/compact')`, 'the agent’s commands');
    expect(await page.clipped('.command-menu')).toEqual([]);
    expect(await page.eval<string[]>(`[...document.querySelectorAll('.command-group')].map((group) => group.innerText)`)).toEqual(['Commands', 'Skills']);
    expect(await page.eval<number>(`document.querySelectorAll('.command-option:not(:has(> svg))').length`), 'every command has an icon').toBe(0);
    await page.hover('.command-option[data-command="2"]');
    await page.waitFor(`document.querySelector('.command-option.marked')?.dataset.command === '2'`, 'the pointer to take the mark along');
    expect(await page.eval<number>(`document.querySelectorAll('.command-option.marked').length`), 'one row at a time').toBe(1);
    await page.type('com');
    await page.waitFor(`document.querySelector('.command-option.marked .command-name')?.textContent === '/compact'`, '/compact to be marked');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('send_to_agent').length === 1`, 'the command to be sent');
    expect(await page.calls('send_to_agent')).toEqual([{ id: 'ready', text: '/compact', images: [], files: [], ownWords: '/com[…]' }]);
    expect(await page.visible('.command-menu')).toBe(false);
    expect(await page.calls('chat_commands'), 'asked once, not with every letter').toHaveLength(1);
});

test('/skills lists the skills, and picking one leaves room for what it takes', async () => {
    const page = await open();
    await page.click('#new-agent-input');
    await page.type('/skills');
    await page.waitFor(`document.querySelectorAll('.command-option').length === 2`, 'only the skills');
    await page.press('ArrowDown');
    await page.press('ArrowUp');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('#new-agent-input').value === '/fix-issue '`, 'the skill in the message');
    expect(await page.visible('.command-menu')).toBe(false);
    expect(await page.calls('create_agent'), 'nothing started yet').toEqual([]);
    await page.type('12');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('create_agent').length === 1`, 'the task to start');
    expect((await page.calls('create_agent'))[0]).toMatchObject({ prompt: '/fix-issue 12' });
});

test('/model opens the model menu, and Escape closes the commands without losing the text', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.click('#agent-input');
    await page.type('/mod');
    await page.waitFor(`document.querySelector('.command-option.marked .command-name')?.textContent === '/model'`, '/model to be marked');
    await page.press('Escape');
    expect(await page.visible('.command-menu')).toBe(false);
    expect(await page.eval<string>(`document.querySelector('#agent-input').value`)).toBe('/mod');
    await page.type('el');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('#model-slot .model-menu')`, 'the model menu');
    expect(await page.eval<string>(`document.querySelector('#agent-input').value`)).toBe('');
    expect(await page.calls('send_to_agent')).toEqual([]);
});

test('clicking a command picks it and keeps the keyboard in the message', async () => {
    const page = await open();
    await page.click('#new-agent-input');
    await page.type('/ti');
    await page.waitFor(`document.querySelector('.command-option.marked .command-name')?.textContent === '/tidy'`, '/tidy to be marked');
    await page.click('.command-option.marked');
    await page.waitFor(`document.querySelector('#new-agent-input').value === '/tidy '`, 'the skill in the message');
    expect(await page.eval<string>(`document.activeElement.id`)).toBe('new-agent-input');
});

test('clicking /model opens the model menu and leaves it open', async () => {
    const page = await open();
    await page.click('#new-agent-input');
    await page.type('/mo');
    await page.waitFor(`document.querySelector('.command-option.marked .command-name')?.textContent === '/model'`, '/model to be marked');
    await page.click('.command-option.marked');
    await page.waitFor(`document.querySelector('#model-slot .model-menu')`, 'the model menu');
    await page.eval(`new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)))`);
    expect(await page.visible('#model-slot .model-menu')).toBe(true);
});

test('tasks interrupted when Vixen closed are continued together from the sidebar', async () => {
    const cut = ['One', 'Two', 'Three'].map((title) => agent({ id: title, project_id: 'shop', title, interrupted: true, base_commit: 'abc' }));
    const held = agent({ id: 'held', project_id: 'shop', title: 'Aside', interrupted: true, on_hold: { at: new Date().toISOString(), until: null } });
    const cantContinue = 'Couldn’t continue “Aside” (on hold).';
    const page = await open({ agents: [...cut, held], transcripts: { One: [], Two: [], Three: [] }, cantContinue }, { width: 1000, height: 700 });
    expect(await page.text('#continue-all')).toContain('3 tasks were interrupted');
    expect(await page.clipped('#task-pane')).toEqual([]);

    // Twice before the first is answered: asked once.
    await page.eval(`window.vixenFake.hold('continue_all_agents')`);
    await page.click('[data-action="continue-all"]');
    await page.click('[data-action="continue-all"]');
    expect(await page.calls('continue_all_agents')).toHaveLength(1);
    await page.eval(`window.vixenFake.release('continue_all_agents')`);

    await page.waitFor(`document.querySelector('.toast.error')?.innerText.includes('“Aside” (on hold)')`, 'which couldn’t go on');
    await page.eval(`document.querySelector('.toast.error').remove()`);
    expect(await page.visible('#continue-all')).toBe(false);
    expect(await page.text('.task-card[data-agent="Two"] .card-status')).toContain('Waiting');

    await page.click('.task-card[data-agent="Two"]');
    await page.waitFor(`document.querySelector('.status-line')?.innerText.includes('Continues when another agent finishes')`, 'what it waits for');
    await page.click('[data-action="continue"]');
    expect(await page.calls('continue_agent')).toEqual([{ id: 'Two' }]);
});

test('⌘K continues interrupted tasks together, and with only one its own button is enough', async () => {
    const cut = (id: string) => agent({ id, project_id: 'shop', title: `Task ${id}`, interrupted: true });
    const page = await open({ agents: [cut('a')], transcripts: { a: [], b: [] } });
    expect(await page.visible('#continue-all')).toBe(false);
    await page.press('k', { meta: true });
    await page.type('continue all');
    await page.waitFor(`document.querySelector('.palette-empty')`, 'nothing to offer');
    await page.press('Escape');

    await page.eval(`window.vixenFake.emit('agent-changed', ${JSON.stringify(cut('b'))})`);
    await page.waitFor(`!document.querySelector('#continue-all').hidden`, 'the offer');
    await page.press('k', { meta: true });
    await page.type('continue all');
    await page.waitFor(`document.querySelector('.palette-item.active')?.innerText.includes('Continue all 2 interrupted tasks')`, 'the item');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('continue_all_agents').length === 1`, 'them to be continued');
});

test('a task the Claude limit stopped says when it goes on, and can go on now or not at all', async () => {
    const until = Math.floor(Date.now() / 1000) + 3600;
    const stopped = agent({ id: 'stopped', project_id: 'shop', title: 'Work all night', limit_wait: { until, whole_plan: true } });
    const held = agent({ id: 'held', project_id: 'shop', title: 'Next task', status: 'queued' });
    const page = await open({ agents: [stopped, held], transcripts: { stopped: [], held: [] } }, { width: 1000, height: 700 });
    expect(await page.text('.task-card[data-agent="stopped"] .card-status')).toContain('Waiting');

    await page.click('.task-card[data-agent="stopped"]');
    await page.waitFor(`document.querySelector('.status-line')?.innerText.includes('Stopped at the Claude limit. Goes on')`, 'when it goes on');
    expect(await page.clipped('#agent-main')).toEqual([]);
    await page.click('[data-action="continue"]');
    await page.click('[data-action="cancel-limit-wait"]');
    expect(await page.calls('continue_agent')).toEqual([{ id: 'stopped' }]);
    expect(await page.calls('cancel_limit_wait')).toEqual([{ id: 'stopped' }]);

    await page.click('.task-card[data-agent="held"]');
    await page.waitFor(`document.querySelector('.status-line')?.innerText.includes('Starts once the Claude limit resets')`, 'what the queued task waits for');
    await page.click('.task-card[data-agent="stopped"]');
    await page.waitFor(`document.querySelector('.status-line')?.innerText.includes('Stopped at')`, 'the stopped task again');
});

test('a task the Claude limit stopped goes on on another account the user picks', async () => {
    const seconds = Math.floor(Date.now() / 1000);
    const stopped = agent({ id: 'stopped', project_id: 'shop', title: 'Work all night', runtime: 'claude_code', limit_wait: { until: seconds + 4 * 86400, whole_plan: true } });
    const signIn = (id: string, same_as: string | null = null) => ({ id, signed_in: true, plan: 'Claude Max plan', email: `${id}@example.com`, same_as });
    const account = (id: string, name: string, limited_until: number | null = null) => ({
        id,
        name,
        usage: { session: { utilization: 0.4, resets_at: seconds + 600, status: 'allowed' }, weekly: null },
        limited_until,
    });
    const page = await open(
        {
            agents: [stopped],
            transcripts: { stopped: [] },
            accounts: [account('work', 'Work <b>'), account('full', 'Full', seconds + 3600), account('twin', 'Twin'), account('out', 'Signed out')],
            signIns: [signIn(''), signIn('work'), signIn('full'), signIn('twin', 'Default')],
        },
        { width: 1000, height: 700 },
    );
    await page.click('.task-card[data-agent="stopped"]');
    await page.waitFor(`document.querySelector('[data-action="other-account"]')`, 'the way to another account');
    expect(await page.clipped('#agent-main')).toEqual([]);
    expect(await page.visible('#panel-account'), 'nothing to say on the default account').toBe(false);
    await page.click('[data-action="other-account"]');
    await page.waitFor(`document.querySelector('.context-menu')`, 'the accounts');
    const items = await page.eval<[string, boolean][]>(`[...document.querySelectorAll('.context-item')].map((item) => [item.innerText.trim(), item.disabled])`);
    expect(items.map(([label, disabled]) => [label.replace(/until .*/, 'until …'), disabled])).toEqual([
        ['Work <b> · Session 40%', false],
        ['Full · At its limit until …', true],
        ['Twin · Same sign-in, same limit', true],
        ['Manage Accounts…', false],
    ]);
    await page.clickText('.context-item', 'Work <b> · Session 40%');
    await page.waitFor(`document.querySelector('#panel-account')?.innerText.includes('Work <b>')`, 'the account the task runs on');
    expect(await page.calls('continue_on_account')).toEqual([{ id: 'stopped', account: 'work' }]);
    await page.waitFor(`!document.querySelector('[data-action="other-account"]')`, 'the wait to be over');
});

test('a message being typed goes on when Claude’s accounts change, and after coming back to it', async () => {
    const page = await open({ agents: [agent({ id: 'one', title: 'First task' }), agent({ id: 'two', title: 'Second task' })] });
    const typing = () => page.eval<unknown>(`[document.activeElement?.id, document.activeElement?.value, document.activeElement?.selectionStart]`);
    await openTask(page, 'one');
    await page.waitFor(`document.activeElement?.id === 'agent-input'`, 'the message box');
    await page.type('Fix the footer');
    await page.eval(`document.activeElement.setSelectionRange(3, 3)`);
    await page.emit('claude-accounts-changed', []);
    expect(await typing(), 'still being typed in, at the same place').toEqual(['agent-input', 'Fix the footer', 3]);

    await openTask(page, 'two');
    await page.waitFor(`document.activeElement?.id === 'agent-input' && document.activeElement.value === ''`, 'the other task');
    await openTask(page, 'one');
    await page.waitFor(`document.activeElement?.id === 'agent-input' && document.activeElement.value !== ''`, 'the first task');
    expect(await typing(), 'after what was typed').toEqual(['agent-input', 'Fix the footer', 14]);

    await page.eval(`window.vixenFake.hold('agent_transcript')`);
    await openTask(page, 'two');
    await openTask(page, 'one');
    await page.click('#agent-input');
    await page.eval(`document.activeElement.setSelectionRange(3, 7)`);
    await page.eval(`window.vixenFake.release('agent_transcript')`);
    await page.waitFor(`document.activeElement?.id === 'agent-input' && !document.querySelector('.spinner')`, 'the conversation');
    expect(await page.eval(`[document.activeElement.selectionStart, document.activeElement.selectionEnd]`), 'the words selected while it loaded').toEqual([3, 7]);
});

test('editing a message as a new one asks before it replaces what is being typed', async () => {
    const page = await open({ agents: [agent({ id: 'one' })], transcripts: { one: [{ kind: 'user', text: 'Fix the header' }] } });
    const typed = () => page.eval<string>(`document.querySelector('#agent-input').value`);
    const edit = async () => {
        await page.rightClick('.message-user[data-entry]');
        await page.clickText('.context-menu button', 'Edit as New Message');
    };
    await openTask(page, 'one');
    await page.waitFor(`document.activeElement?.id === 'agent-input' && document.querySelector('.message-user')`, 'the conversation');
    await edit();
    expect(await typed(), 'nothing was typed, so nothing is asked').toBe('Fix the header');
    await page.type(' and the footer');
    await edit();
    await page.waitFor(`document.querySelector('.dialog')`, 'the question');
    await page.clickText('.dialog button', 'Cancel');
    expect(await typed()).toBe('Fix the header and the footer');
    await edit();
    await page.waitFor(`document.querySelector('.dialog')`, 'the question again');
    await page.clickText('.dialog button', 'Replace');
    await page.waitFor(`document.querySelector('#agent-input').value === 'Fix the header'`, 'the message');
});

test('Claude accounts are added, renamed and removed on the Claude Code card', async () => {
    const page = await open({
        kinds: [kind({ id: 'claude_code', name: 'Claude Code', auth: 'none', api: 'claude_code', builtin: true })],
        providers: [provider({ id: 'claude_code', kind: 'claude_code', name: 'Claude Code', key_hint: '', models: ['opus'], available: [model('opus', 'Opus')] })],
        agents: [agent({ id: 'stopped', project_id: 'shop', title: 'Work all night', limit_wait: { until: Math.floor(Date.now() / 1000) + 3600, whole_plan: true } })],
        transcripts: { stopped: [] },
    });
    // From a stopped task, with only the default account.
    await page.click('.task-card[data-agent="stopped"]');
    await page.waitFor(`document.querySelector('[data-action="other-account"]')`, 'the way to another account');
    await page.click('[data-action="other-account"]');
    await page.waitFor(`document.querySelector('.context-menu')?.innerText.includes('No other account is signed in.')`, 'that there is none');
    await page.clickText('.context-item', 'Manage Accounts…');
    await page.waitFor(`document.querySelector('[data-claude-account=""]')?.innerText.includes('ann@example.com')`, 'the default account');

    await page.click('[data-account-action="add"]');
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'the name');
    await page.type('Work');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('[data-claude-account="account-1"]')?.innerText.includes('Not signed in.')`, 'the new account');
    expect(await page.calls('add_claude_account')).toEqual([{ name: 'Work' }]);
    expect(await page.clipped('#claude-accounts')).toEqual([]);

    await page.click('[data-account="account-1"][data-account-action="rename"]');
    await page.waitFor(`document.querySelector('#dialog input')?.value === 'Work'`, 'its name to change');
    await page.type('Studio');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('[data-claude-account="account-1"]')?.innerText.includes('Studio')`, 'the new name');

    await page.click('[data-account="account-1"][data-account-action="sign-in"]');
    await page.waitFor(`window.vixenFake.callsOf('sign_in_to_claude_account').length === 1`, 'Terminal to open');
    await page.click('[data-account="account-1"][data-account-action="remove"]');
    await page.waitFor(`document.querySelector('#dialog').innerText.includes('conversations stay')`, 'what removing does');
    await page.clickText('#dialog button', 'Remove');
    await page.waitFor(`!document.querySelector('[data-claude-account="account-1"]')`, 'it to be gone');
    expect(await page.calls('remove_claude_account')).toEqual([{ id: 'account-1' }]);
});

test('going on after the Claude limit is on until turned off in Settings', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="agents"]');
    expect(await page.eval(`document.querySelector('[data-toggle-pref="continue_after_limit"]').getAttribute('aria-checked')`)).toBe('true');
    await page.click('[data-toggle-pref="continue_after_limit"]');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').length > 0`, 'the setting to be saved');
    const saved = (await page.calls('save_preferences')).at(-1) as { preferences: { continue_after_limit: boolean } };
    expect(saved.preferences.continue_after_limit).toBe(false);
});

test('the bar opens a pull request in one click, once at a time, then pushes to it', async () => {
    const page = await open({}, { width: 1240, height: 800 });
    await openTask(page, 'ready');
    const main = '#finish-bar [data-action]';
    await barSays(page, 'No pull request yet');
    expect(await page.text(main)).toBe('Create pull request');
    await page.eval(`window.vixenFake.hold('open_pull_request')`);
    await page.click(main);
    await page.waitFor(`document.querySelector('#dialog-body textarea')?.value.startsWith('Add a confirmation page')`, 'the written title');
    expect(await page.calls('open_pull_request'), 'nothing is pushed before the user confirms').toEqual([]);
    expect(await page.eval<string[]>(`[...document.querySelectorAll('.branch-route code')].map((name) => name.textContent)`), 'which branch goes where').toEqual([
        'vixen/add-a-confirmation-page-after-signing-up',
        'main',
    ]);
    expect(await page.clipped('.dialog')).toEqual([]);
    await page.clickText('#dialog-actions button', 'Open pull request');
    await page.waitFor(`window.vixenFake.callsOf('open_pull_request').length === 1`, 'the pull request');
    expect(await page.eval(`!!document.querySelector('${main}')`), 'nothing to click meanwhile').toBe(false);
    expect(await page.eval(`document.querySelector('[data-panel-menu="finish"]').disabled`)).toBe(true);
    await page.eval(`window.vixenFake.release('open_pull_request')`);
    await page.waitFor(`document.querySelector('${main}')`, 'the bar to be offered again');

    const ready = (await page.eval<{ id: string }[]>(`window.__TAURI__.core.invoke('list_agents')`)).find((task) => task.id === 'ready');
    const opened = { ...ready, status: 'idle', pull_request: 'https://github.com/acme/shop/pull/7' };
    await page.emit('agent-changed', opened);
    await page.waitFor(`document.querySelector('${main}')?.innerText.trim() === 'Commit and push'`, 'the bar to push to the pull request');
    await page.emit('agent-changed', { ...opened, status: 'working', running: true });
    await barSays(page, 'The agent is working');
    expect(await page.eval(`!!document.querySelector('${main}')`)).toBe(false);
    expect(await page.eval(`document.querySelector('[data-panel-menu="finish"]').disabled`), 'its menu still opens').toBe(false);
});

test('the bar is offered again after its action fails', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.eval(`window.vixenFake.refuse('open_pull_request', 'This project has no remote to push to.', 1)`);
    const main = '#finish-bar [data-action="pull-request"]';
    await page.click(main);
    await page.waitFor(`document.querySelector('#dialog-body textarea')?.value.startsWith('Add a confirmation page')`, 'the written title');
    await page.clickText('#dialog-actions button', 'Open pull request');
    await page.waitFor(`document.querySelector('#toasts')?.innerText.includes('no remote to push to')`, 'why it failed');
    await page.waitFor(`document.querySelector('${main}')?.disabled === false`, 'the bar to be offered again');
    // Seen: an error still on the page fails the test.
    await page.eval(`document.querySelector('.toast.error').remove()`);
});

/** A finished task whose reply names files. */
function naming(id: string, text: string) {
    return {
        task: agent({ id, project_id: 'shop', title: `Task ${id}`, status: 'idle', base_commit: 'abc' }),
        entries: [
            { kind: 'user', text: 'Go.' },
            { kind: 'assistant', text },
        ] satisfies Entry[],
    };
}

test('a file named in a reply opens beside the conversation with its changes, and closes again', async () => {
    const { task, entries } = naming('named', 'Changed `server.js` and [the cart](src/cart.js:150). Not `missing.js`, nor `npm test`.');
    const page = await open({ agents: [task], transcripts: { named: entries } }, { width: 1240, height: 800 });
    await openTask(page, 'named');
    await page.waitFor(`document.querySelectorAll('.file-link').length === 2`, 'the files that exist to be links');
    expect(await page.eval(`[...document.querySelectorAll('.file-link')].map((link) => link.innerText)`)).toEqual(['server.js', 'the cart']);

    await page.click('[data-open-file="server.js"]');
    await page.waitFor(`document.querySelector('#file-panel .diff-line.removed')?.innerText.includes('app.listen(3000)')`, 'what changed in it');
    expect(await page.visible('#side-panel'), 'it takes the worktree panel’s place').toBe(false);
    const [column, panel] = [await page.box('.agent-column'), await page.box('#file-panel')];
    expect(panel.x, 'beside the conversation').toBeGreaterThanOrEqual(column.x + column.width - 1);
    expect(await page.overflowsSideways()).toBe(false);
    expect(await page.clipped('#file-panel')).toEqual([]);
    await page.click('[data-file-tab="file"]');
    await page.waitFor(`document.querySelectorAll('#file-panel .diff-line').length === 3`, 'the whole file');
    expect(await page.eval(`document.querySelectorAll('#file-panel .diff-line.added').length`), 'the added lines marked').toBe(2);
    await page.click('[data-file-action="editor"]');
    await page.waitFor(`window.vixenFake.callsOf('open_agent_file').length === 1`, 'the editor');
    expect(await page.calls('open_agent_file')).toEqual([{ id: 'named', path: 'server.js' }]);

    // The keyboard opens one too, at the line the reply names.
    await page.eval(`document.querySelector('[data-open-file="src/cart.js"]').focus()`);
    await page.press('Enter');
    await page.waitFor(`document.querySelector('.file-line-named')?.innerText.includes('line 150')`, 'the line named');
    const [line, body] = [await page.box('.file-line-named'), await page.box('.file-body')];
    expect(line.y > body.y && line.y < body.y + body.height, 'scrolled to').toBe(true);

    await page.click('[data-file-action="close"]');
    await page.waitFor(`!document.querySelector('#file-panel') && document.querySelector('#side-panel')`, 'the worktree panel back');
});

test('the open file follows the agent’s edits, and a name becomes a link once its file is made', async () => {
    const { task, entries } = naming('busy', 'Look at `src/cart.js`, then I make `new.js`.');
    const page = await open({ agents: [task], transcripts: { busy: entries } }, { width: 1240, height: 800 });
    await openTask(page, 'busy');
    await page.waitFor(`document.querySelector('.file-link')`, 'the link');
    await page.click('.file-link');
    await page.waitFor(`document.querySelector('#file-panel')?.innerText.includes('line 200')`, 'the file');
    await page.emit('agent-changed', { ...task, status: 'working', running: true });
    await page.eval(`window.vixenFake.file('src/cart.js', 'const cart = [];'); window.vixenFake.file('new.js', 'made');`);
    await page.emit('agent-changed', task);
    await page.waitFor(`document.querySelector('#file-panel')?.innerText.includes('const cart = [];')`, 'the file as it is now');
    await page.waitFor(`document.querySelectorAll('.file-link').length === 2`, 'the new file to be a link');
    await page.eval(`window.vixenFake.file('src/cart.js', null)`);
    await page.emit('agent-changed', { ...task, status: 'working', running: true });
    await page.emit('agent-changed', task);
    await page.waitFor(`document.querySelector('.file-note')?.innerText.includes('isn\\'t in this task')`, 'a deleted file to say so');
});

test('a slow file never shows in place of the one opened after it, nor in another task', async () => {
    const one = naming('one', '`server.js` and `src/cart.js`');
    const two = naming('two', 'Nothing here.');
    const page = await open({ agents: [one.task, two.task], transcripts: { one: one.entries, two: two.entries } }, { width: 1240, height: 800 });
    await page.eval(`window.vixenFake.diff([])`);
    await openTask(page, 'one');
    await page.waitFor(`document.querySelectorAll('.file-link').length === 2`, 'the links');
    await page.eval(`window.vixenFake.hold('read_agent_file')`);
    await page.click('[data-open-file="server.js"]');
    await page.click('[data-open-file="src/cart.js"]');
    await page.waitFor(`window.vixenFake.callsOf('read_agent_file').length === 2`, 'both to be read');
    await page.eval(`window.vixenFake.release('read_agent_file', true)`);
    await page.waitFor(`document.querySelector('#file-panel')?.innerText.includes('line 1')`, 'the second file');
    expect(await page.text('#file-panel')).not.toContain('express');
    await openTask(page, 'two');
    expect(await page.visible('#file-panel'), 'it stays with its own task').toBe(false);
});

const EDITOR = '#file-panel .file-edit-text';

/** Open `path`, which a reply names, and edit it, with the caret put at the start. */
async function editNamed(page: Page, path: string): Promise<void> {
    await page.waitFor(`document.querySelector('[data-open-file="${path}"]')`, 'the link');
    await page.click(`[data-open-file="${path}"]`);
    await page.waitFor(`document.querySelector('[data-file-action="edit"]')`, 'the Edit button');
    await page.click('[data-file-action="edit"]');
    await page.waitFor(`document.activeElement?.matches('${EDITOR}')`, 'the editor');
    await page.eval(`document.querySelector('${EDITOR}').setSelectionRange(0, 0)`);
}

const typed = (page: Page) => page.eval<string>(`document.querySelector('${EDITOR}').value`);

test('a file is edited beside the conversation, saved with ⌘S, and Escape asks before it loses an edit', async () => {
    const { task, entries } = naming('edit', 'See `server.js`.');
    const page = await open({ agents: [task], transcripts: { edit: entries } }, { width: 1240, height: 800 });
    await page.eval(`window.vixenFake.file('server.js', 'if (a) {\\r\\n  go();\\r\\n}\\r\\n')`);
    await openTask(page, 'edit');
    await editNamed(page, 'server.js');
    expect(await typed(page)).toBe('if (a) {\n  go();\n}\n');
    expect(await page.text('.file-edit-numbers')).toBe('1\n2\n3\n4');
    expect(await page.eval(`document.querySelector('[data-edit="save"]').disabled`), 'nothing to save yet').toBe(true);

    await page.press('Tab');
    await page.type('// <b>mine</b> ');
    expect(await typed(page)).toBe('  // <b>mine</b> if (a) {\n  go();\n}\n');
    expect(await page.text('.file-edit-state')).toBe('Unsaved');
    expect(await page.clipped('#file-panel')).toEqual([]);
    const diffs = (await page.calls('agent_diff')).length;
    await page.press('s', { meta: true });
    await page.waitFor(`document.querySelector('.file-edit-state').textContent === ''`, 'it to be saved');
    expect(await page.calls('save_agent_file')).toEqual([
        { id: 'edit', path: 'server.js', text: '  // <b>mine</b> if (a) {\n  go();\n}\n', expected: 'if (a) {\r\n  go();\r\n}\r\n' },
    ]);
    await page.waitFor(`window.vixenFake.callsOf('agent_diff').length > ${diffs}`, 'the changes to load again');
    expect(await page.eval(`document.querySelector('.file-changed').hidden`), 'its own save is no change to warn of').toBe(true);

    // Escape: kept, then let go.
    await page.type('more ');
    await page.press('Escape');
    await page.clickText('#dialog-actions button', 'Keep editing');
    expect(await typed(page)).toContain('more ');
    expect(await page.eval(`document.activeElement?.matches('${EDITOR}')`), 'the keyboard is back in the editor').toBe(true);
    await page.press('Escape');
    await page.clickText('#dialog-actions button', 'Discard');
    await page.click('[data-file-tab="file"]');
    await page.waitFor(`document.querySelector('#file-panel .file-body')?.innerText.includes('<b>mine</b>')`, 'the saved file, its text shown as text');
    expect(await page.text('#file-panel')).not.toContain('more ');
    // Nothing typed: Escape just closes the editor.
    await page.click('[data-file-action="edit"]');
    await page.waitFor(`document.activeElement?.matches('${EDITOR}')`, 'the editor');
    await page.press('Escape');
    await page.waitFor(`!document.querySelector('${EDITOR}')`, 'the file again');
    expect(await page.visible('#dialog')).toBe(false);
});

test('a file among the changes is edited at the change on screen', async () => {
    const { task, entries } = naming('place', 'Done.');
    const page = await open({ agents: [task], transcripts: { place: entries } }, { width: 1240, height: 800 });
    const line = (number: number, kind: string) => ({ kind, old_number: kind === 'added' ? null : number, new_number: number, text: `// line ${number}` });
    const file = {
        path: 'src/cart.js',
        old_path: null,
        status: 'modified',
        binary: false,
        additions: 1,
        deletions: 0,
        hunks: [{ header: '@@ -149,2 +149,3 @@', lines: [line(149, 'context'), line(150, 'added'), line(151, 'context')] }],
    };
    await page.eval(`window.vixenFake.diff(${JSON.stringify([file, { ...file, path: 'gone.js', status: 'deleted' }])})`);
    await openTask(page, 'place');
    await page.click('[data-agent-view="changes"]');
    await page.waitFor(`document.querySelectorAll('.diff-file').length === 2`, 'the changes');
    expect(await page.eval(`[...document.querySelectorAll('[data-edit-file]')].map((button) => button.dataset.editFile)`), 'a deleted file has nothing to edit').toEqual([
        'src/cart.js',
    ]);
    expect(await page.text('.diff-hunk'), 'where the change is, in words').toBe('Lines 149–151');
    await page.click('[data-edit-file="src/cart.js"]');
    await page.waitFor(`document.activeElement?.matches('${EDITOR}')`, 'the editor');
    expect(await page.eval(`document.querySelector('.diff-file').open`), 'the file stays unfolded').toBe(true);
    const at = await page.eval<{ line: number; top: number; height: number }>(`(() => {
        const area = document.querySelector('${EDITOR}');
        const line = area.value.slice(0, area.selectionStart).split('\\n').length;
        return { line, top: (line - 1) * parseFloat(getComputedStyle(area).lineHeight) - area.scrollTop, height: area.clientHeight };
    })()`);
    expect(at.line).toBe(150);
    expect(at.top > 0 && at.top < at.height, 'on screen').toBe(true);
    await page.waitFor(`document.querySelector('.file-edit-numbers').scrollTop === document.querySelector('${EDITOR}').scrollTop`, 'the numbers beside it');
    expect(await page.overflowsSideways()).toBe(false);
});

test('a save over the agent’s newer version is refused, keeps what was typed, and offers both ways on', async () => {
    const { task, entries } = naming('clash', 'See `server.js`.');
    const page = await open({ agents: [task], transcripts: { clash: entries } }, { width: 1240, height: 800 });
    await page.eval(
        `window.copied = null; navigator.clipboard.writeText = (text) => { window.copied = text; return Promise.resolve(); }; window.vixenFake.file('server.js', 'old')`,
    );
    await openTask(page, 'clash');
    await editNamed(page, 'server.js');
    await page.type('mine ');
    await page.eval(`window.vixenFake.file('server.js', 'the agent’s')`);
    await page.click('[data-edit="save"]');
    await page.waitFor(`document.querySelector('.file-changed-text')?.innerText.includes('changed since you opened it')`, 'why it wasn’t saved');
    expect(await typed(page)).toBe('mine old');
    expect(await page.eval(`window.__TAURI__.core.invoke('read_agent_file', { id: 'clash', path: 'server.js' }).then((file) => file.text)`)).toBe('the agent’s');
    // Again, it's refused again.
    await page.press('s', { meta: true });
    await page.waitFor(`window.vixenFake.callsOf('save_agent_file').length === 2 && document.querySelector('.file-edit-state').textContent === 'Unsaved'`, 'the second try');

    await page.click('[data-edit="copy"]');
    await page.waitFor(`window.copied === 'mine old'`, 'the text to be copied');
    await page.click('[data-edit="load"]');
    await page.clickText('#dialog-actions button', 'Load');
    await page.waitFor(`document.querySelector('${EDITOR}').value === 'the agent’s'`, 'the newer version');
    expect(await page.eval(`document.querySelector('.file-changed').hidden`)).toBe(true);

    // Deleted meanwhile: nothing to load, and nothing made again.
    await page.type('x');
    await page.eval(`window.vixenFake.file('server.js', null)`);
    await page.press('s', { meta: true });
    await page.waitFor(`document.querySelector('.file-changed-text')?.innerText.includes('Copy your text to keep it')`, 'that it’s gone');
    expect(await page.visible('[data-edit="load"]')).toBe(false);
    expect(await page.eval(`window.__TAURI__.core.invoke('read_agent_file', { id: 'clash', path: 'server.js' }).then((file) => file.text)`)).toBeNull();
});

test('what’s typed in a file and the caret stay while the agent works, and in another task and back', async () => {
    const one = naming('typing', 'See `src/cart.js` and `server.js`.');
    const two = naming('other', 'See `server.js`.');
    const page = await open({ agents: [one.task, two.task], transcripts: { typing: one.entries, other: two.entries } }, { width: 1240, height: 800 });
    await openTask(page, 'typing');
    await editNamed(page, 'src/cart.js');
    await page.eval(`{ const area = document.querySelector('${EDITOR}'); area.setSelectionRange(1200, 1200); area.scrollTop = 1700; }`);
    await page.type('typed');
    const place = () =>
        page.eval<unknown[]>(
            `(() => { const area = document.querySelector('${EDITOR}'); return [area.value.slice(1195, 1210), area.selectionStart, area.scrollTop, document.activeElement === area]; })()`,
        );
    const before = await place();
    expect(before).toEqual([expect.stringContaining('typed'), 1205, 1700, true]);

    // The agent works on the same file, and its turn ends.
    const reads = (await page.calls('read_agent_file')).length;
    await page.emit('agent-changed', { ...one.task, status: 'working', running: true });
    await page.eval(`window.vixenFake.file('src/cart.js', 'the agent’s')`);
    await page.emit('agent-entry', { agent_id: 'typing', index: 2, entry: { kind: 'assistant', text: 'Changed it.' } });
    await page.emit('agent-changed', one.task);
    await page.waitFor(`window.vixenFake.callsOf('read_agent_file').length > ${reads} && !document.querySelector('.file-changed').hidden`, 'the editor to say it changed');
    expect(await place()).toEqual(before);
    // The whole task drawn again.
    await page.eval(`document.querySelector('[data-agent-view="changes"]').click()`);
    await page.waitFor(`document.querySelector('.diff')`, 'the changes');
    expect(await place()).toEqual(before);

    // Another file in the same panel, and this one again.
    await page.eval(`document.querySelector('[data-agent-view="chat"]').click()`);
    await page.waitFor(`document.querySelector('[data-open-file="server.js"]')`, 'the links');
    await page.eval(`document.querySelector('${EDITOR}').scrollTop = 1600`);
    await page.click('[data-open-file="server.js"]');
    await page.waitFor(`document.querySelector('#file-panel .file-name')?.innerText === 'server.js'`, 'the other file');
    await page.click('[data-open-file="src/cart.js"]');
    await page.waitFor(`document.querySelector('${EDITOR}')`, 'the editor again');
    expect((await place()).slice(0, 3)).toEqual([before[0], before[1], 1600]);

    await openTask(page, 'other');
    expect(await page.visible(EDITOR)).toBe(false);
    await page.waitFor(`document.querySelector('.file-link')`, 'its link');
    await page.click('.file-link');
    await page.waitFor(`document.querySelector('#file-panel .file-name')?.innerText === 'server.js'`, 'a file of its own');
    await openTask(page, 'typing');
    await page.waitFor(`document.querySelector('${EDITOR}')`, 'the editor again');
    expect((await place()).slice(0, 3)).toEqual([before[0], before[1], 1600]);
});

test('a save that fails or is slow keeps what was typed, and ⌘S twice saves the last text', async () => {
    const { task, entries } = naming('slow', 'See `server.js`.');
    const page = await open({ agents: [task], transcripts: { slow: entries } }, { width: 1240, height: 800 });
    await page.eval(`window.vixenFake.file('server.js', 'old')`);
    await openTask(page, 'slow');
    await editNamed(page, 'server.js');
    await page.type('a');
    await page.eval(`window.vixenFake.refuse('save_agent_file', 'Vixen is committing this task\\'s work. Try again in a moment.', 1)`);
    await page.press('s', { meta: true });
    await page.waitFor(`document.querySelector('.toast.error')?.innerText.includes('committing')`, 'why it wasn’t saved');
    await page.eval(`document.querySelector('.toast.error').remove()`);
    expect(await typed(page)).toBe('aold');
    expect(await page.text('.file-edit-state')).toBe('Unsaved');

    await page.eval(`window.vixenFake.hold('save_agent_file')`);
    await page.press('s', { meta: true });
    await page.type('b');
    await page.press('s', { meta: true });
    expect((await page.calls('save_agent_file')).length, 'one at a time').toBe(2);
    await page.eval(`window.vixenFake.release('save_agent_file')`);
    await page.waitFor(`document.querySelector('.file-edit-state').textContent === ''`, 'both to be saved');
    expect((await page.calls('save_agent_file')).slice(1)).toEqual([
        { id: 'slow', path: 'server.js', text: 'aold', expected: 'old' },
        { id: 'slow', path: 'server.js', text: 'abold', expected: 'aold' },
    ]);
});

test('an unsaved edit is asked about before a merge, and offered when the task goes away', async () => {
    const { task, entries } = naming('leave', 'See `server.js`.');
    const page = await open({ agents: [task], transcripts: { leave: entries } }, { width: 1240, height: 800 });
    await page.eval(
        `window.copied = null; navigator.clipboard.writeText = (text) => { window.copied = text; return Promise.resolve(); }; window.vixenFake.file('server.js', 'old')`,
    );
    await openTask(page, 'leave');
    await editNamed(page, 'server.js');
    await page.type('mine ');
    // The worktree panel takes the file's place; the edit waits with the file.
    await page.click('[data-action="toggle-panel"]');
    await page.click('#finish-bar [data-action="pull-request"]');
    await page.waitFor(`document.querySelector('#dialog-title')?.innerText === 'Go on without your unsaved edit?'`, 'the question');
    expect(await page.text('#dialog-body')).toContain('server.js');
    await page.clickText('#dialog-actions button', 'Cancel');
    expect(await page.calls('open_pull_request')).toEqual([]);
    await page.click('[data-open-file="server.js"]');
    await page.waitFor(`document.querySelector('${EDITOR}')?.value === 'mine old'`, 'the edit again');

    await page.emit('agent-removed', { id: 'leave' });
    await page.waitFor(`document.querySelector('#dialog-title')?.innerText === 'Your edit wasn’t saved'`, 'the offer');
    await page.clickText('#dialog-actions button', 'Copy my text');
    await page.waitFor(`window.copied === 'mine old'`, 'the text to be copied');
});

test('a task that only reads the project has no Edit button', async () => {
    const { task, entries } = naming('reads', 'See `server.js`.');
    const page = await open({ agents: [{ ...task, looking: true, base_commit: '' }], transcripts: { reads: entries } }, { width: 1240, height: 800 });
    await openTask(page, 'reads');
    await page.waitFor(`document.querySelector('.file-link')`, 'the link');
    await page.click('.file-link');
    await page.waitFor(`document.querySelector('#file-panel')?.innerText.includes('express')`, 'the file');
    expect(await page.visible('[data-file-action="edit"]')).toBe(false);
});

test('an open file and a terminal on the side take turns, and share the window with one at the bottom', async () => {
    const { task, entries } = naming('both', '`server.js`');
    const page = await open({ agents: [task], transcripts: { both: entries } }, { width: 1240, height: 800 });
    await openTask(page, 'both');
    await page.press('j', { meta: true });
    await page.waitFor(`document.querySelector('#terminal-panel .xterm') && document.querySelector('.file-link')`, 'the terminal');
    await page.click('.file-link');
    await page.waitFor(`document.querySelector('#file-panel') && !document.querySelector('#terminal-panel')`, 'the file in its place');
    await page.press('j', { meta: true });
    await page.waitFor(`!document.querySelector('#file-panel') && document.querySelector('#terminal-panel .xterm')`, 'the terminal back');

    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-pref="terminal_position"][data-value="bottom"]');
    await openTask(page, 'both');
    await page.waitFor(`document.querySelector('.file-link')`, 'the link');
    await page.click('.file-link');
    await page.waitFor(`document.querySelector('#file-panel') && document.querySelector('#terminal-panel')`, 'both');
    const [file, terminal] = [await page.box('#file-panel'), await page.box('#terminal-panel')];
    expect(terminal.y).toBeGreaterThanOrEqual(file.y + file.height - 1);
    expect((await page.calls('open_terminal')).length, 'one shell all along').toBe(1);
});

/** Press + or − of a text size in Settings `times` times. */
async function resizeText(page: Page, size: 'interface_size' | 'code_size' | 'terminal_size', step: 1 | -1, times: number): Promise<void> {
    for (let press = 0; press < times; press++) await page.click(`[data-size="${size}"][data-step="${step}"]`);
}

test('text sizes from Settings apply at once, each to its own text, and are saved', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.click('[data-agent-view="changes"]');
    await page.waitFor(`document.querySelector('.diff-table')`, 'the changes');
    const size = (selector: string) => page.eval<number>(`parseFloat(getComputedStyle(document.querySelector('${selector}')).fontSize)`);
    expect([await size('.diff-table'), await size('.crumbs'), await size('.settings-label')], 'as it always was').toEqual([11.5, 13, 13]);

    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="look"]');
    await resizeText(page, 'interface_size', 1, 2);
    expect(await size('.settings-label')).toBeCloseTo(14);
    expect(await size('.diff-table'), 'code keeps its own size').toBe(11.5);
    expect(await page.eval(`document.activeElement.dataset.size`), 'the keyboard stays on the button').toBe('interface_size');
    await resizeText(page, 'code_size', 1, 6);
    expect(await size('.diff-table')).toBeCloseTo(11.5 * 1.25);
    expect(await size('.crumbs')).toBeCloseTo(14);
    const saved = (await page.calls('save_preferences')).at(-1)?.preferences;
    expect(saved).toMatchObject({ interface_size: 14, code_size: 15, terminal_size: 12.5 });

    await page.click('[data-size="interface_size"][data-step="0"]');
    expect(await size('.settings-label')).toBe(13);
    expect(await page.visible('[data-size="interface_size"][data-step="0"]'), 'nothing left to reset').toBe(false);
});

test('a size that can’t be saved goes back to what it was', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="look"]');
    await page.eval(`window.vixenFake.refuse('save_preferences', 'The disk is full.', 1)`);
    await resizeText(page, 'interface_size', 1, 1);
    await page.waitFor(`document.querySelector('.toast.error')`, 'why it failed');
    expect(await page.eval(`getComputedStyle(document.querySelector('.settings-label')).fontSize`)).toBe('13px');
    await page.eval(`document.querySelector('.toast.error').remove()`);
});

for (const interfaceSize of [11, 16]) {
    test(`nothing is cut off with interface text of ${interfaceSize} px`, async () => {
        const page = await open({ preferences: { interface_size: interfaceSize, code_size: 20 } }, { width: 1000, height: 700 });
        await page.waitFor(`getComputedStyle(document.body).fontSize === '${interfaceSize}px'`, 'the size to apply');
        expect(await page.clipped('#agent-main'), 'the composer').toEqual([]);
        await openTask(page, 'ready');
        expect(await page.clipped('#agent-main'), 'a task').toEqual([]);
        await page.click('[data-agent-view="changes"]');
        await page.waitFor(`document.querySelector('.diff-table')`, 'the changes');
        expect(await page.clipped('#agent-main'), 'the changes').toEqual([]);
        await page.click('.nav-item[data-view="settings"]');
        for (const section of await page.eval<string[]>(`[...document.querySelectorAll('[data-section]')].map((item) => item.dataset.section)`)) {
            await page.click(`[data-section="${section}"]`);
            expect(await page.clipped('#settings'), section).toEqual([]);
            // A control taller than its own box would spill over what's under it.
            const spilled = `[...document.querySelectorAll('#settings button, #settings input')].filter((control) => control.scrollHeight > control.clientHeight + 2).map((control) => control.outerHTML.slice(0, 80))`;
            expect(await page.eval(spilled), section).toEqual([]);
        }
        expect(await page.overflowsSideways()).toBe(false);
    });
}

test('an open terminal takes its new size and font at once, and tells its shell', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.press('j', { meta: true });
    await page.waitFor(`document.querySelector('#terminal-panel .xterm-rows')?.innerText.includes('$')`, 'the shell');
    const [opened] = await page.calls('open_terminal');
    const rowStyle = (property: string) => page.eval<string>(`getComputedStyle(document.querySelector('#terminal-panel .xterm-rows')).${property}`);
    expect(await rowStyle('fontSize')).toBe('12.5px');

    // Changed while its task is behind Settings: it fits as soon as it shows again.
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="look"]');
    await resizeText(page, 'terminal_size', 1, 11);
    await openTask(page, 'ready');
    await page.waitFor(`window.vixenFake.callsOf('resize_terminal').length > 0`, 'the shell to hear its new size');
    expect(await rowStyle('fontSize')).toBe('18px');
    const told = (await page.calls('resize_terminal')).at(-1) ?? {};
    expect(Number(told.cols)).toBeLessThan(Number(opened.cols));
    expect(Number(told.rows)).toBeLessThan(Number(opened.rows));
    expect((await page.calls('open_terminal')).length, 'the same shell').toBe(1);

    // And while it's on screen.
    const heard = (await page.calls('resize_terminal')).length;
    await page.eval(`import('/look.ts').then(({ applyLook }) => applyLook({ terminal_size: 10, code_font: 'Courier New' }))`);
    await page.waitFor(`window.vixenFake.callsOf('resize_terminal').length > ${heard}`, 'the shell to hear it again');
    expect(await rowStyle('fontSize')).toBe('10px');
    expect(await rowStyle('fontFamily')).toMatch(/^"Courier New", "SF Mono"/);
});

test('the code font is picked from a menu, and code shows in it at once', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.click('[data-agent-view="changes"]');
    await page.waitFor(`document.querySelector('.diff-table')`, 'the changes');
    const family = () => page.eval<string>(`getComputedStyle(document.querySelector('.diff-table')).fontFamily`);
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="look"]');
    await page.click('[data-dropdown="code_font"]');
    expect(await page.eval(`[...document.querySelectorAll('[data-pref="code_font"]')].map((option) => option.innerText.trim())`)).toEqual([
        'SF Mono (default)',
        'Courier New',
        'Menlo',
    ]);
    await page.click('[data-pref="code_font"][data-value="Courier New"]');
    expect((await page.calls('save_preferences')).at(-1)?.preferences).toMatchObject({ code_font: 'Courier New' });
    expect(await page.eval(`document.querySelector('[data-dropdown="code_font"]').innerText.trim()`)).toBe('Courier New');
    expect(await family()).toMatch(/^"Courier New", "SF Mono"/);

    await page.click('[data-dropdown="code_font"]');
    await page.click('[data-pref="code_font"][data-value=""]');
    expect((await page.calls('save_preferences')).at(-1)?.preferences).toMatchObject({ code_font: '' });
    expect(await family()).toMatch(/^"SF Mono"/);
});

test('a saved code font this Mac doesn’t have stays picked, falls back, and can’t break the page', async () => {
    const nasty = `x"; } body { display: none } <img src=x onerror=alert(1)>`;
    const page = await open({ preferences: { code_font: nasty } });
    await openTask(page, 'ready');
    await page.click('[data-agent-view="changes"]');
    await page.waitFor(`document.querySelector('.diff-table')`, 'the changes');
    expect(await page.eval(`getComputedStyle(document.body).display`)).toBe('block');
    expect(await page.eval<string>(`getComputedStyle(document.querySelector('.diff-table')).fontFamily`)).toContain('"SF Mono", ui-monospace');
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="look"]');
    await page.click('[data-dropdown="code_font"]');
    expect(await page.eval(`document.querySelector('[data-pref="code_font"].selected').dataset.value`)).toBe(nasty);
    expect(await page.eval(`document.querySelectorAll('#settings img').length`)).toBe(0);
});

/** A file whose second line was only indented, and whose third changed. */
const indented = {
    path: 'total.js',
    old_path: null,
    status: 'modified',
    binary: false,
    additions: 2,
    deletions: 2,
    hunks: [
        {
            header: '@@ -1,3 +1,3 @@',
            lines: [
                { kind: 'context', old_number: 1, new_number: 1, text: 'if (cart) {' },
                { kind: 'removed', old_number: 2, new_number: null, text: 'total();' },
                { kind: 'removed', old_number: 3, new_number: null, text: 'pay(cart);' },
                { kind: 'added', old_number: null, new_number: 2, text: '    total();' },
                { kind: 'added', old_number: null, new_number: 3, text: 'await pay(cart);' },
            ],
        },
    ],
};

test('changes side by side: comments go on the right side and line, and narrow windows stack', async () => {
    const page = await open({ preferences: { diff_layout: 'side_by_side' } }, { width: 1500, height: 800 });
    await openTask(page, 'ready');
    await page.click('[data-agent-view="changes"]');
    await page.waitFor(`document.querySelector('.diff-sides')`, 'the two sides');
    const [removed, added] = [await page.box('.diff-sides .diff-text.removed'), await page.box('.diff-sides .diff-text.added')];
    expect(removed.y, 'on one row').toBe(added.y);
    expect(added.x).toBeGreaterThan(removed.x + removed.width);
    expect(added.width, 'as wide as each other').toBeCloseTo(removed.width, 0);

    // The same row holds removed line 2 and added line 2.
    await page.click('[data-comment-line="2"][data-comment-side="old"]');
    await page.type('Keep the old port.');
    expect((await page.box('#comment-input')).x, 'on the old side').toBeLessThan(added.x - 60);
    await page.press('Enter');
    await page.click('[data-comment-line="2"][data-comment-side="new"]');
    await page.type('Name the route.');
    expect((await page.box('#comment-input')).x, 'on the new side').toBeGreaterThan(removed.x + removed.width);

    // Made narrower while the comment is being written.
    await page.resize(1000, 800);
    await page.waitFor(`document.querySelector('.diff-table:not(.diff-sides)')`, 'the stacked layout');
    expect(await page.eval(`document.querySelector('#comment-input').value`)).toBe('Name the route.');
    expect(await page.eval(`document.activeElement.id`), 'still typing').toBe('comment-input');
    await page.resize(1500, 800);
    await page.waitFor(`document.querySelector('.diff-sides')`, 'the two sides again');
    await page.press('Enter');
    await page.waitFor(`document.querySelectorAll('.diff-comment').length === 2`, 'both comments');
    await page.click('[data-action="send-comments"]');
    await page.waitFor(`window.vixenFake.callsOf('send_to_agent').length === 1`, 'the comments to go');
    const { text } = (await page.calls('send_to_agent'))[0] as { text: string };
    expect(text).toContain('`server.js` removed line 2 (`app.listen(3000);`): Keep the old port.');
    expect(text).toContain("`server.js` line 2 (`app.get('/confirm', confirm);`): Name the route.");
});

test('hidden whitespace changes are counted, shown on request, and still merged', async () => {
    const lead = agent({ id: 'lead', project_id: 'shop', title: 'Lead', status: 'idle', base_commit: 'abc' });
    const worker = agent({ id: 'worker', project_id: 'shop', title: 'Fix the cart', status: 'idle', base_commit: 'abc', role: 'worker', parent_id: 'lead' });
    const page = await open({ agents: [lead, worker] });
    await page.eval(`window.vixenFake.diff(${JSON.stringify([indented])})`);
    await openTask(page, 'worker');
    await page.click('[data-agent-view="changes"]');
    await page.waitFor(`document.querySelectorAll('.diff-line').length === 5`, 'every change');
    expect(await page.visible('.diff-hidden')).toBe(false);
    await page.click('[data-comment-line="2"][data-comment-side="old"]');
    await page.type('Why move this?');
    await page.press('Enter');

    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="look"]');
    await page.click('[data-toggle-pref="diff_hide_whitespace"]');
    await openTask(page, 'worker');
    await page.click('[data-agent-view="changes"]');
    await page.waitFor(`document.querySelectorAll('.diff-line').length === 4`, 'the indented line as unchanged');
    expect(await page.text('.diff-hidden')).toContain('1 whitespace change hidden');
    expect(await page.text('.diff-summary'), 'the totals count everything').toContain('+2');
    expect(await page.text('.diff-stray'), 'a comment on a hidden line isn’t sent unseen').toContain('Why move this?');

    await page.click('[data-action="toggle-whitespace"]');
    await page.waitFor(`document.querySelectorAll('.diff-line').length === 5`, 'every change again');
    expect(await page.visible('.diff-stray')).toBe(false);
    await page.click('[data-action="toggle-whitespace"]');
    await page.waitFor(`document.querySelectorAll('.diff-line').length === 4`, 'them hidden again');

    await page.click('[data-panel-menu="finish"]');
    await page.clickText('.context-item', 'Commit and Merge into Lead');
    await page.waitFor(`document.querySelector('#dialog-body')?.innerText.includes('Including 1 whitespace change hidden')`, 'the dialog to say so');
    await page.click('#dialog-actions .button-primary');
    await page.waitFor(`window.vixenFake.callsOf('merge_agent').length === 1`, 'the merge');
    expect((await page.calls('merge_agent'))[0], 'the fingerprint of all of them').toMatchObject({ reviewed: 'reviewed-files' });
});

test('a file with only whitespace changes stays listed, and says so', async () => {
    const page = await open({ preferences: { diff_hide_whitespace: true } });
    const only = { ...indented, hunks: [{ header: '@@ -2 +2 @@', lines: [indented.hunks[0].lines[1], indented.hunks[0].lines[3]] }] };
    await page.eval(`window.vixenFake.diff(${JSON.stringify([only])})`);
    await openTask(page, 'ready');
    await page.click('[data-agent-view="changes"]');
    await page.waitFor(`document.querySelector('.diff-file')?.innerText.includes('Only whitespace changed.')`, 'the file');
    expect(await page.text('.diff-hidden')).toContain('1 whitespace change hidden');
});

test('the file beside the conversation takes the diff options too', async () => {
    const { task, entries } = naming('named', 'Changed `total.js`.');
    const page = await open(
        { agents: [task], transcripts: { named: entries }, preferences: { diff_layout: 'side_by_side', diff_hide_whitespace: true } },
        { width: 2000, height: 800 },
    );
    await page.eval(`window.vixenFake.diff(${JSON.stringify([indented])}); window.vixenFake.file('total.js', 'if (cart) {')`);
    await openTask(page, 'named');
    await page.waitFor(`document.querySelector('.file-link')`, 'the link');
    await page.click('.file-link');
    await page.waitFor(`document.querySelector('#file-panel .diff-sides')`, 'the two sides');
    expect(await page.text('#file-panel .diff-hidden')).toBe('1 whitespace change hidden');
    await page.resize(1240, 800);
    await page.waitFor(`document.querySelector('#file-panel .diff-table:not(.diff-sides)')`, 'stacked where it’s narrow');
});

for (const scheme of ['dark', 'light'] as const) {
    test(`changes in blue and orange can be read in ${scheme} mode, and red and green stay the default`, async () => {
        const page = await open({}, { scheme });
        await openTask(page, 'ready');
        await page.click('[data-agent-view="changes"]');
        await page.waitFor(`document.querySelector('.diff-table')`, 'the changes');
        const colour = () => page.eval<string>(`getComputedStyle(document.querySelector('.diff-line.added')).backgroundColor`);
        const green = await colour();
        expect(green).toBe(scheme === 'dark' ? 'rgba(52, 211, 153, 0.14)' : 'rgba(21, 145, 63, 0.12)');
        await page.click('.nav-item[data-view="settings"]');
        await page.click('[data-section="look"]');
        await page.click('[data-pref="diff_colors"][data-value="blue_orange"]');
        expect(await colour()).not.toBe(green);
        await openTask(page, 'ready');
        await page.click('[data-agent-view="changes"]');
        await page.waitFor(`document.querySelector('.diff-line.removed')`, 'the changes');
        // The view fades in as it opens.
        await page.waitFor(`document.getAnimations().every((animation) => animation.animationName !== 'fade-in')`, 'the view to finish opening');
        expect(await page.hardToRead('.diff-file')).toEqual([]);
    });
}

/** A tool call that ended, well or not. */
function ended(id: string, name: string, summary: string, failed = false): Entry {
    return { kind: 'tool', id, name, summary, input: { summary }, output: failed ? 'It broke' : 'Fine', is_error: failed };
}

test('Settings hides successful tool calls or all of them, never what the user has to see', async () => {
    const task = agent({ id: 'calls', project_id: 'shop', title: 'Fix the tests', status: 'needs_you', base_commit: 'abc' });
    const transcript: Entry[] = [
        { kind: 'user', text: 'Fix the tests.' },
        ended('a', 'Read', 'cart.js'),
        ended('b', 'Bash', 'npm test', true),
        kept('c', 'before', 'Cart', '/attachments/calls/before.png'),
        { kind: 'assistant', text: 'Looking further.' },
        ended('d', 'Read', 'server.js'),
        { kind: 'assistant', text: 'Found it.' },
        { kind: 'permission', request_id: 'r1', tool_name: 'Bash', summary: 'rm old.js', input: { command: 'rm old.js' }, decision: null },
        { kind: 'permission', request_id: 'r2', tool_name: 'ExitPlanMode', summary: 'plan', input: { plan: 'Mend the cart.' }, decision: null },
    ];
    const page = await open({ agents: [task], transcripts: { calls: transcript } });
    const pick = async (value: string) => {
        await page.click('.nav-item[data-view="settings"]');
        await page.click('[data-section="look"]');
        await page.click(`[data-pref="tool_calls"][data-value="${value}"]`);
        await page.click('.task-card[data-agent="calls"]');
        await page.waitFor(`document.querySelector('.permission')?.offsetParent`, 'the conversation');
    };
    const groups = () => page.eval<string[]>(`[...document.querySelectorAll('.tool-group-row')].map((row) => row.innerText.replace(/\\s+/g, ' ').trim())`);
    const alwaysThere = async () => {
        expect(await page.eval<number>(`document.querySelector('.transcript').children.length`), 'one element for each block').toBe(7);
        expect(await page.visible('.permission [data-allow="true"]'), 'the permission request').toBe(true);
        expect(await page.text('.transcript'), 'the plan').toContain('Mend the cart.');
        expect(await page.text('.tool-shot'), 'the picture to compare').toContain('Before · Cart');
        expect(await page.text('.transcript')).toContain('Found it.');
    };
    await page.click('.task-card[data-agent="calls"]');
    await page.waitFor(`document.querySelector('.permission')`, 'the conversation');
    expect(await groups()).toEqual(['Used 3 tools Read, Bash, Screenshot 1 failed', 'Used a tool Read']);
    await alwaysThere();

    await pick('hide_successful');
    expect(await groups()).toEqual(['A tool failed Bash']);
    await alwaysThere();
    await page.click('.tool-group-row');
    await page.waitFor(`document.querySelectorAll('.tool-list .tool').length === 1`, 'only the failed call in the group');
    expect(await page.text('.tool-list')).toContain('npm test');

    await pick('hide_all');
    expect(await groups()).toEqual([]);
    await alwaysThere();

    await pick('all');
    expect(await groups()).toHaveLength(2);
});

test('with calls hidden, a conversation updates in place as the agent works, and a call that fails shows', async () => {
    const working = agent({ id: 'busy', project_id: 'shop', title: 'Speed up the cart', status: 'working', running: true, base_commit: 'abc' });
    const page = await open({ agents: [working], transcripts: { busy: [{ kind: 'user', text: 'Speed it up.' }] }, preferences: { tool_calls: 'hide_successful' } });
    await openTask(page, 'busy');
    const say = (index: number, entry: Entry) => page.emit('agent-entry', { agent_id: 'busy', index, entry });
    await say(1, { kind: 'tool', id: 't1', name: 'Bash', summary: 'npm test', input: {}, output: null, is_error: false });
    await say(2, { kind: 'assistant', text: 'Then this.' });
    await page.waitFor(`document.querySelector('.message-assistant')`, 'the reply');
    expect(await page.visible('.tool-group'), 'a call still running').toBe(false);
    await say(1, ended('t1', 'Bash', 'npm test', true));
    await page.waitFor(`document.querySelector('.tool-group')?.innerText.includes('A tool failed')`, 'the failed call');
    expect(await page.eval(`[...document.querySelector('.transcript').children].map((block) => block.classList[1])`), 'in its own place').toEqual([
        'message-user',
        'tool-group',
        'message-assistant',
    ]);
});

test('⌘K still shows a tool call it found in a conversation that hides them', async () => {
    const page = await open({ preferences: { tool_calls: 'hide_all' } });
    await openTask(page, 'ready');
    expect(await page.visible('.tool-group')).toBe(false);
    await page.press('k', { meta: true });
    await page.waitFor(`document.activeElement?.id === 'palette-input'`, 'the palette');
    await page.type('server.js');
    await page.waitFor(`document.querySelector('.palette-item.active')?.innerText.includes('Edit: server.js')`, 'the call');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('.transcript > .found.tool-group.open .tool')?.offsetParent`, 'the call, lit up');
});

// ---- Searching Settings ---------------------------------------------------------------

/** Open Settings and type `query` in its search field. */
async function searchSettings(page: Page, query: string): Promise<void> {
    if (!(await page.visible('#settings-search'))) await page.click('.nav-item[data-view="settings"]');
    await page.click('#settings-search');
    await page.type(query);
}

/** The labels of the settings found, in order. */
const settingsFound = (page: Page) => page.eval<string[]>(`[...document.querySelectorAll('.settings-result-label')].map((label) => label.innerText)`);
const litRow = `document.querySelector('#settings-content .lit .settings-label')?.innerText`;

/** Settings with every row it can have: each provider, service and list set up. Everything the user would keep private has "zqx" in it. */
const fullSettings = (phone: 'ntfy' | 'pushover', update: Scenario['update'] = {}): Scenario => ({
    preferences: {
        phone,
        writing_style: 'own',
        web_search: 'brave',
        delete_archived_after: '30',
        instructions: 'zqx instructions',
        writing_instructions: 'zqx writing',
        branch_prefix: 'zqx/',
        code_font: 'zqx Mono',
        quiet_hours: true,
    },
    keeps: { old: 'Its work isn’t merged.' },
    update,
    archived: [archivedTask({ id: 'old', project_id: 'shop', title: 'zqx spike', archived: { at: '2020-01-01T10:00:00+01:00', work: null } })],
    kinds: [
        kind({ id: 'claude_code', name: 'Claude Code', auth: 'none', api: 'claude_code', builtin: true }),
        kind({ id: 'openrouter', name: 'OpenRouter', auth: 'bearer', api: 'open_ai', key_url: 'https://openrouter.ai/keys', default_base_url: 'https://openrouter.ai/api' }),
        kind({ id: 'mistral', name: 'Mistral', auth: 'bearer', api: 'open_ai' }),
    ],
    providers: [
        provider({ id: 'claude_code', kind: 'claude_code', name: 'Claude Code', key_hint: '', models: ['opus'], available: [model('opus', 'Opus')] }),
        provider({ id: 'router', key_hint: 'zqxk', base_url: 'https://zqx.example.com', models: ['kimi'], available: [model('kimi', 'Kimi K2')] }),
        provider({ id: 'mistral', kind: 'mistral', name: 'Mistral', key_hint: '' }),
    ],
    clis: [{ provider: 'codex', name: 'Codex', path: '/opt/zqx/codex', help: 'Signed in with ChatGPT.' }],
    schedules: [
        {
            id: 'nightly',
            name: 'Nightly tidy',
            project_id: 'shop',
            prompt: 'zqx prompt',
            repeat: 'daily',
            time: '09:00',
            weekday: 1,
            on: true,
            overlap: false,
            created_at: '2026-12-18T10:00:00+01:00',
            next_run: '2026-12-19T09:00:00+01:00',
            last_run: null,
            last_error: 'zqx went wrong',
            last_agent: null,
            last_skipped: null,
        },
    ],
    triggers: [
        {
            id: 'bugs',
            name: 'Fix reported bugs',
            project_id: 'shop',
            prompt: 'zqx prompt',
            when: 'github_issue',
            label: 'zqx',
            sentry_project: '',
            severity: 'high',
            webhook_path: 'zqx',
            outsiders: false,
            plan_first: true,
            daily_limit: 5,
            on: true,
            last_run: null,
            last_error: 'zqx went wrong',
            waiting: 0,
            left_alone: 0,
        },
    ],
    settings: {
        search_services: [searchService('brave', 'Brave', 'zqxb'), searchService('tavily', 'Tavily')],
        linear_key_hint: 'zqxl',
        sentry_token_hint: 'zqxs',
        phone: { ntfy: { hint: 'ntfy.sh/…zqx', error: '' }, pushover: { hint: '…zqx', error: 'zqx was refused.' } },
        relay: { host: 'smtp.zqx.com', port: 587, security: 'tls', username: 'zqx-user', from: 'zqx@example.com', last_to: 'zqx@example.com' },
        relay_password: true,
        templates: [
            { name: 'Review', text: 'zqx template' },
            { name: 'Release', text: 'zqx template' },
        ],
        worktree_root: '/Users/zqx/worktrees',
        data_dir: '/Users/zqx/data',
        claude_path: '/opt/zqx/claude',
        mail_api: 'http://127.0.0.1:2580/zqx/api/mails',
    },
});

/** ngrok as the tunnel, which has fields of its own. */
async function useNgrok(page: Page): Promise<void> {
    await page.eval(
        `window.__TAURI__.core.invoke('save_webhook_settings', { settings: { provider: 'ngrok', ngrok_domain: 'zqx.ngrok.app', expose_subdomain: 'zqx', expose_domain: '' }, ngrokKey: 'zqx' })`,
    );
    await page.emit('webhooks-changed', await page.eval(`window.__TAURI__.core.invoke('webhook_status')`));
}

test('a setting in another section is found by a choice it has, and picking it opens, scrolls to and lights up its row', async () => {
    const page = await open({}, { width: 1240, height: 560 });
    await searchSettings(page, 'SQUASH');
    expect(await settingsFound(page)).toEqual(['Merge pull requests']);
    expect(await page.text('#settings-results h2')).toBe('Git');
    expect(await page.eval(`[...document.querySelectorAll('#settings-results mark')].map((mark) => mark.innerText)`)).toEqual(['Squash']);
    await page.click('.settings-result');
    await page.waitFor(`${litRow} === 'Merge pull requests'`, 'the row to light up');
    expect(await page.text('.settings-nav-item.active')).toBe('Git');
    expect(await page.eval(`document.querySelector('#settings-search').value`), 'the search is over').toBe('');

    await searchSettings(page, 'crash');
    await page.press('Enter');
    await page.waitFor(`${litRow} === 'Error reports'`, 'a row at the end of a long section');
    expect(await page.onTop('#settings-content .lit .toggle'), 'scrolled into view').toBe(true);
    await page.waitFor(`!document.querySelector('.lit')`, 'the light to go out');
    expect(await page.calls('save_preferences'), 'searching saves nothing').toEqual([]);
});

test('settings are found by words people use for them', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    const first: Record<string, string> = {
        'dark mode': 'Theme',
        appearance: 'Theme',
        keybinding: 'Keyboard shortcuts',
        'font size': 'Interface text',
        'force résumé': '',
        topic: 'Phone',
        iphone: 'Phone',
        telemetry: 'Error reports',
        'subdomain tunnel': 'Tunnel',
        cron: 'Schedules',
        newline: 'Send messages with',
        budget: 'Spending limit',
        'maximum reviewer': 'Review rounds',
        'tests cpu': 'Checks at once',
        timeout: 'Time limit for scripts',
        'mails to keep': 'Mails to keep',
        'webhooks to keep': 'Webhooks to keep',
        alacritty: 'Terminal',
        snippets: 'Templates',
    };
    for (const [query, label] of Object.entries(first)) {
        await searchSettings(page, query);
        expect((await settingsFound(page))[0] ?? '', query).toBe(label);
        if (query === 'font size') expect(await settingsFound(page)).toEqual(['Interface text', 'Code text', 'Terminal text']);
        await page.press('Escape');
    }
});

test('the search works with the keyboard alone, and Enter changes nothing in the row it opens', async () => {
    const page = await open({ preferences: { shortcuts: { 'find-task': '⌘E' } } });
    await page.click('.nav-item[data-view="settings"]');
    await page.press('f', { meta: true });
    expect(await page.eval(`document.activeElement?.id`), '⌘F no longer searches').not.toBe('settings-search');
    await page.press('e', { meta: true });
    await page.waitFor(`document.activeElement?.id === 'settings-search'`, 'the changed shortcut to focus the field');
    expect(await page.eval(`document.activeElement.title`)).toBe('Search settings (⌘E)');

    await page.type('terminal');
    const found = await settingsFound(page);
    expect(found.length).toBeGreaterThan(3);
    const active = `document.getElementById(document.querySelector('#settings-search').getAttribute('aria-activedescendant'))`;
    const activeLabel = `${active}.querySelector('.settings-result-label').innerText`;
    expect(await page.eval(activeLabel)).toBe(found[0]);
    expect(await page.eval(`document.querySelector('#settings-search').getAttribute('aria-expanded')`)).toBe('true');
    await page.press('ArrowDown');
    expect(await page.eval(activeLabel)).toBe(found[1]);
    expect(await page.eval(`${active}.getAttribute('aria-selected')`)).toBe('true');
    await page.press('ArrowUp');
    await page.press('ArrowUp');
    expect(await page.eval(activeLabel), 'around to the last').toBe(found.at(-1));
    await page.press('Escape');

    // A row whose first control is a switch.
    await page.type('sandbox commands');
    await page.press('Enter');
    await page.waitFor(`${litRow} === 'Sandbox commands'`, 'the row');
    expect(await page.eval(`document.activeElement.querySelector('.settings-label')?.innerText`), 'the row has the keyboard').toBe('Sandbox commands');
    await page.press('Tab');
    expect(await page.eval(`document.activeElement.dataset.togglePref`), 'and Tab goes on to its switch').toBe('sandbox');
    expect(await page.calls('save_preferences')).toEqual([]);
});

test('Escape clears the settings search first, back where the section was, and only then closes a menu', async () => {
    const page = await open({}, { width: 1240, height: 600 });
    await page.click('.nav-item[data-view="settings"]');
    await page.eval(`document.querySelector('[data-dropdown="editor"]').click()`);
    const scrolled = `document.querySelector('#view-settings .page-body').scrollTop`;
    const before = await page.eval<number>(scrolled);
    expect(before).toBeGreaterThan(0);
    await page.press('f', { meta: true });
    await page.type('mail');
    expect(await page.visible('#settings-content')).toBe(false);
    await page.press('Escape');
    expect(await page.eval(`document.querySelector('#settings-search').value`)).toBe('');
    expect(await page.eval(`document.activeElement.id`), 'ready to type again').toBe('settings-search');
    expect(await page.visible('.dropdown.open'), 'the menu is still open').toBe(true);
    expect(await page.eval<number>(scrolled)).toBe(before);
    await page.press('Escape');
    expect(await page.visible('.dropdown.open')).toBe(false);
});

for (const scheme of ['light', 'dark'] as const) {
    test(`settings found fit a narrow window and read well in ${scheme}, and a search without results says so`, async () => {
        for (const width of [940, 800]) {
            await page?.close();
            const narrow = await open({ preferences: { interface_size: 16, appearance: scheme } }, { width, height: 560, scheme });
            await searchSettings(narrow, 'tasks');
            expect((await settingsFound(narrow)).length).toBeGreaterThan(5);
            const cut = `[...document.querySelectorAll('.settings-result *, #settings-results h2, #settings-search')].filter((part) => part.scrollWidth > part.clientWidth + 1 && getComputedStyle(part).display !== 'inline').map((part) => part.innerText)`;
            expect(await narrow.eval(cut)).toEqual([]);
            expect(await narrow.overflowsSideways()).toBe(false);
            expect(await narrow.hardToRead('#settings')).toEqual([]);
            await narrow.press('Escape');
            await narrow.type(`<b>${'nothing'.repeat(20)}`);
            expect(await narrow.text('#settings-search-status')).toBe(`No settings match “<b>${'nothing'.repeat(20)}”.`);
            expect(await narrow.eval(`document.querySelector('#settings-search-status').scrollWidth <= document.querySelector('.settings-main').clientWidth`)).toBe(true);
            await narrow.press('Enter');
            expect(await narrow.visible('#settings-search-status'), 'Enter without results does nothing').toBe(true);
        }
    });
}

/**
 * Search for each row of each section by its label and pick it. Gives what is wrong: a row that
 * isn't found or that a result doesn't lead to, two with the same id, and a control outside every row,
 * which the search can't know of.
 */
const walkSettings = `(() => {
    const wrong = [];
    let walked = 0;
    const rows = '.settings-row:not(.storage-row), .provider-head, .settings-section-head';
    const field = document.querySelector('#settings-search');
    const search = (query) => { field.value = query; field.dispatchEvent(new Event('input', { bubbles: true })); };
    const labelOf = (row) => {
        const label = row.querySelector('.settings-label')?.cloneNode(true);
        label?.querySelectorAll('[data-unsearched]').forEach((part) => part.remove());
        return row.dataset.label ?? label?.textContent.replace(/\\s+/g, ' ').trim() ?? '';
    };
    const cards = () => [...document.querySelectorAll('#settings-content .provider-card')].map((card) => card.dataset.provider);
    const walk = (section, open) => {
        const show = () => {
            document.querySelector('[data-section="' + section + '"]').click();
            if (open && !document.querySelector('.provider-card.open[data-provider="' + open + '"]')) document.querySelector('[data-provider-open="' + open + '"]').click();
        };
        show();
        const loose = [...document.querySelectorAll('#settings-content :is(button, input:not([type="hidden"]), textarea)')].filter((control) => !control.closest(rows + ', .storage-row, .model-list, .provider-footer'));
        wrong.push(...loose.map((control) => 'outside every row in ' + section + ': ' + control.outerHTML.slice(0, 120)));
        const count = document.querySelectorAll('#settings-content :is(' + rows + ')').length;
        if (!count) wrong.push('no rows in ' + section);
        for (let at = 0; at < count; at++) {
            show();
            const row = document.querySelectorAll('#settings-content :is(' + rows + ')')[at];
            const label = labelOf(row);
            const inCard = row.closest('.provider-body') ? open : '';
            walked++;
            search(label);
            // Every result with this label, picked in turn: one has to lead to this very row.
            const results = [...document.querySelectorAll('.settings-result')].map((result, index) => [result.querySelector('.settings-result-label').textContent, index]).filter(([text]) => text === label);
            const led = results.some(([, index]) => {
                search(label);
                document.querySelectorAll('.settings-result')[index].click();
                const lit = document.querySelectorAll('#settings-content .lit');
                if (lit.length !== 1) wrong.push('leads nowhere: ' + section + ' › ' + label);
                const now = document.querySelectorAll('#settings-content :is(' + rows + ')');
                const same = document.querySelector('.settings-nav-item.active').dataset.section === section && lit[0] && labelOf(lit[0]) === label;
                return same && (!inCard || lit[0].closest('.provider-card').dataset.provider === inCard) && (section === 'providers' || now[at] === lit[0]);
            });
            if (!led) wrong.push('not found: ' + section + ' › ' + (label || row.outerHTML.slice(0, 120)));
        }
    };
    for (const section of [...document.querySelectorAll('[data-section]')].map((item) => item.dataset.section)) {
        if (section !== 'providers') { walk(section, ''); continue; }
        document.querySelector('[data-section="providers"]').click();
        for (const card of ['', ...cards()]) walk('providers', card);
    }
    return { wrong, walked };
})()`;

const states: [string, Scenario][] = [
    ['nothing set up', {}],
    ['everything set up and ntfy as the phone’s app', fullSettings('ntfy')],
    ['Pushover, in a development build', fullSettings('pushover', { supported: false })],
];
for (const [name, scenario] of states) {
    test(`every setting drawn can be found and leads to its row, with ${name}`, async () => {
        const page = await open(scenario);
        await page.click('.nav-item[data-view="settings"]');
        if (scenario.settings) await useNgrok(page);
        const { wrong, walked } = await page.eval<{ wrong: string[]; walked: number }>(walkSettings);
        expect(wrong, 'give a new setting a .settings-row with a label, as rowHtml does, and a key if its label isn’t the only one').toEqual([]);
        expect(walked).toBeGreaterThan(60);
        expect(await page.calls('save_preferences')).toEqual([]);
    });
}

for (const phone of ['ntfy', 'pushover'] as const) {
    test(`keys, addresses, prompts and paths are never found or shown by the settings search, with ${phone}`, async () => {
        const page = await open(fullSettings(phone));
        await page.click('.nav-item[data-view="settings"]');
        await useNgrok(page);
        await page.click('[data-section="tools"]');
        await page.click('[data-linear-key-form] input');
        await page.type('zqxTyped');
        await searchSettings(page, 'zqx');
        expect(await settingsFound(page)).toEqual([]);
        await page.press('Escape');
        // The rows that hold them are found, without them.
        for (const query of ['e', 'a', 'key', 'phone', 'server', 'review', 'worktrees']) {
            await page.type(query);
            expect((await settingsFound(page)).length, query).toBeGreaterThan(0);
            expect(await page.eval<string>(`document.querySelector('#settings-results').outerHTML`), query).not.toContain('zqx');
            await page.press('Escape');
        }
        await page.press('k', { meta: true });
        await page.type('phone');
        await page.waitFor(`document.querySelector('#palette-list').innerText.includes('Settings')`, 'settings in ⌘K');
        expect(await page.text('#palette-list')).not.toContain('zqx');
    });
}

test('what is half typed in a settings field is still there after a search, also one that opened another section', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="mail"]');
    await page.click('[data-relay-security="tls"]');
    await page.click('#relay-form input[name="host"]');
    await page.type('smtp.exam');
    await page.click('#relay-form input[name="password"]');
    await page.type('hunter');
    const typed = `['host', 'port', 'password', 'security'].map((name) => document.querySelector('#relay-form [name="' + name + '"]').value)`;

    await searchSettings(page, 'mail');
    await page.emit('mail-server-changed', { port: 2525, running: true, error: null });
    expect(await page.visible('#settings-results'), 'drawing the section again leaves the results').toBe(true);
    await page.press('Escape');
    expect(await page.eval(typed)).toEqual(['smtp.exam', '465', 'hunter', 'tls']);

    // To a row in the same section, and to one in another and back.
    await searchSettings(page, 'smtp port');
    await page.press('Enter');
    await page.waitFor(`${litRow} === 'SMTP port'`, 'the port');
    expect(await page.eval(typed)).toEqual(['smtp.exam', '465', 'hunter', 'tls']);
    // The row has the keyboard now, not a field: opening Settings again reads and draws it anew.
    const reads = (await page.calls('get_settings')).length;
    await page.click('.nav-item[data-view="settings"]');
    await page.waitFor(`window.vixenFake.callsOf('get_settings').length > ${reads}`, 'the settings to be read again');
    expect(await page.eval(typed)).toEqual(['smtp.exam', '465', 'hunter', 'tls']);
    await searchSettings(page, 'squash');
    await page.press('Enter');
    await page.waitFor(`${litRow} === 'Merge pull requests'`, 'the row');
    await page.click('[data-section="mail"]');
    expect(await page.eval(typed)).toEqual(['smtp.exam', '465', 'hunter', 'tls']);
    expect(await page.text('[data-relay-security].active')).toBe('TLS');
    expect(await page.calls('save_relay')).toEqual([]);
});

test('a key that was saved doesn’t come back in its field', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="mail"]');
    await page.click('#relay-form input[name="host"]');
    await page.type('smtp.example.com');
    await page.click('#relay-form input[name="password"]');
    await page.type('hunter2');
    await page.press('Enter');
    await searchSettings(page, 'squash');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('save_relay').length === 1`, 'the save');
    await page.click('[data-section="mail"]');
    expect(await page.eval(`document.querySelector('#relay-form input[name="password"]').value`)).toBe('');
});

test('results follow Settings as it’s drawn again, and keep the field, its caret and the highlighted one', async () => {
    const page = await open({ updateFound: '0.0.3' });
    await searchSettings(page, 'claude');
    await page.press('ArrowDown');
    await page.press('ArrowDown');
    const active = `document.querySelector('.settings-result.active .settings-result-label')?.innerText`;
    const picked = await page.eval<string>(active);
    await page.press('ArrowLeft');
    await page.emit('coding-tools-changed', [
        { program: 'claude', name: 'Claude Code', version: '9.9.9', status: 'Up to date.', standing: 'current' },
        { program: 'gemini', name: 'Gemini for claude', version: '1.0', status: '', standing: 'current' },
    ]);
    await page.waitFor(`document.querySelector('#settings-results').innerText.includes('Claude Code 9.9.9')`, 'the new version');
    expect(await settingsFound(page)).toContain('Gemini for claude 1.0');
    expect(await page.eval(active)).toBe(picked);
    expect(await page.eval(`[document.activeElement.id, document.activeElement.selectionStart]`)).toEqual(['settings-search', 5]);

    // Gone while its result shows: the results no longer have it.
    await page.emit('coding-tools-changed', []);
    await page.waitFor(`!document.querySelector('#settings-results').innerText.includes('9.9.9')`, 'the tools to go');
});

test('a row found in Storage stays in view and lit while the tasks above it are measured', async () => {
    const sizes = Array.from({ length: 40 }, (_, index) => ({
        id: null,
        title: `left-${index}`,
        project_id: null,
        path: `/Users/me/.vixen/worktrees/shop/left-${index}`,
        archived: false,
        bytes: 1_000_000,
        kept_by: null,
    }));
    const page = await open({ sizes }, { width: 1240, height: 600 });
    await searchSettings(page, 'delete archived');
    await page.press('Enter');
    await page.waitFor(`document.querySelectorAll('#storage-sizes .storage-row').length === 40`, 'the tasks to be measured');
    expect(await page.eval(litRow)).toBe('Delete archived tasks');
    expect(await page.onTop('#settings-content .lit .dropdown-button')).toBe(true);
});

test('each section of Settings has its name on top once, and its rows fit a narrow window with their switches in line', async () => {
    const page = await open({}, { width: 1000, height: 700 });
    await page.click('.nav-item[data-view="settings"]');
    for (const id of await page.eval<string[]>(`[...document.querySelectorAll('#settings-nav [data-section]')].map((item) => item.dataset.section)`)) {
        await page.click(`#settings-nav [data-section="${id}"]`);
        const name = await page.text('.settings-title');
        expect(name).toBe(await page.eval<string>(`document.querySelector('#settings-nav .active span').innerText`));
        const titles = await page.eval<string[]>(`[...document.querySelectorAll('#settings-content h2')].filter((title) => title.offsetParent).map((title) => title.innerText)`);
        expect(
            titles.filter((title) => title === name),
            id,
        ).toHaveLength(1);
        const squeezed = await page.eval<string[]>(
            `[...document.querySelectorAll('#settings-content .settings-text')].filter((text) => text.offsetParent && text.getBoundingClientRect().width < 170).map((text) => text.innerText)`,
        );
        expect(squeezed, id).toEqual([]);
        expect(await page.overflowsSideways(), id).toBe(false);
    }
    await page.click('[data-section="notifications"]');
    const rights = await page.eval<number[]>(
        `[...document.querySelectorAll('#settings-content :is(.toggle, [role="switch"]):not([hidden])')].map((item) => Math.round(item.getBoundingClientRect().right))`,
    );
    expect(new Set(rights).size, rights.join(', ')).toBe(1);
});

test('⌘K finds settings too, after the tasks, and opens the one picked', async () => {
    const page = await open();
    await page.press('k', { meta: true });
    await page.type('checkout');
    await page.waitFor(`document.querySelector('.palette-item.active')?.innerText.includes('checkout')`, 'the task');
    await page.press('Escape');
    await page.press('k', { meta: true });
    await page.type('dark mode');
    await page.waitFor(`document.querySelector('.palette-item.active')?.innerText.includes('Theme')`, 'the setting');
    await page.press('Enter');
    await page.waitFor(`${litRow} === 'Theme'`, 'the row');
    expect(await page.visible('#view-settings')).toBe(true);
    expect(await page.visible('#palette')).toBe(false);
});

/** Type in the open task's message box and send it. */
async function sendInTask(page: Page, text: string): Promise<void> {
    await page.click('#agent-input');
    await page.type(text);
    await page.press('Enter');
}

const working = () => agent({ id: 'busy', project_id: 'shop', title: 'Build the checkout', status: 'working', running: true, cost_usd: 0.4, base_commit: 'abc' });

test('/btw asks beside a working task, takes a follow-up, and Escape hides it without stopping either', async () => {
    const page = await open({ agents: [working()], transcripts: { busy: [{ kind: 'user', text: 'Build the checkout', images: [] }] } }, { width: 1000, height: 700 });
    await openTask(page, 'busy');
    await sendInTask(page, '/btw Why two tables?');
    await page.waitFor(`document.querySelector('#side-body .bubble')?.textContent === 'Why two tables?'`, 'the question in the overlay');
    expect(await page.calls('ask_side')).toEqual([{ id: 'busy', question: 'Why two tables?' }]);
    expect(await page.eval<string>(`document.querySelector('#agent-input').value`)).toBe('');
    expect(await page.text('#agent-body'), 'the task’s own conversation is left alone').not.toContain('Why two tables?');
    expect(await page.eval<number>(`document.querySelectorAll('.task-card').length`), 'it isn’t in the task list').toBe(1);

    await page.eval(`(() => {
        const side = { ...${JSON.stringify(agent({ id: 'side-busy', project_id: 'shop', side_of: 'busy', looking: true, cost_usd: 0.05 }))} };
        window.vixenFake.emit('agent-entry', { agent_id: 'side-busy', index: 1, entry: { kind: 'assistant', text: 'One holds **orders**.' } });
        window.vixenFake.emit('agent-changed', side);
    })()`);
    await page.waitFor(`document.querySelector('#side-body .markdown strong')?.textContent === 'orders'`, 'the answer');
    expect(await page.text('#side-head')).toContain('$0.05');
    expect(await page.text('.side-panel'), 'the task’s cost counts it').toContain('$0.45');
    expect(await page.clipped('#side-chat')).toEqual([]);

    await page.click('#side-input');
    await page.type('And the other?');
    await page.press('Enter');
    await page.waitFor(`document.querySelectorAll('#side-body .bubble').length === 2`, 'the follow-up in the same conversation');
    await page.press('Escape');
    await page.waitFor(`document.querySelector('#side-chat').hidden`, 'the overlay to hide');
    expect(await page.eval<string>(`document.activeElement.id`)).toBe('agent-input');
    expect(await page.calls('stop_agent')).toEqual([]);
    expect(await page.calls('send_to_agent'), 'the task heard nothing').toEqual([]);

    await sendInTask(page, '/btw ');
    await page.waitFor(`document.querySelectorAll('#side-body .bubble').length === 2`, 'the same conversation again');
    expect(await page.calls('ask_side')).toHaveLength(2);
});

test('the side question button opens it empty, marks an answer that came while hidden, and hides it', async () => {
    const page = await open({ agents: [working()], transcripts: { busy: [] } });
    await openTask(page, 'busy');
    await page.click('[data-action="side"]');
    await page.waitFor(`document.activeElement?.id === 'side-input'`, 'the box to take the keyboard');
    expect(await page.text('#side-body')).toContain('never interrupts');
    expect((await page.box('#side-chat')).height, 'room for the answer from the start').toBeGreaterThan(400);
    await page.type('Is it tested?');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('#side-status .spinner')`, 'the agent to look into it');
    await page.click('[data-action="side"]');
    expect(await page.visible('#side-chat')).toBe(false);
    await page.eval(`window.vixenFake.emit('agent-changed', ${JSON.stringify(agent({ id: 'side-busy', project_id: 'shop', side_of: 'busy', unseen: true }))})`);
    await page.waitFor(`document.querySelector('.side-dot') && document.querySelector('.task-card .side-hint')`, 'the marks');
});

test('a side question that needs approval can be allowed in the overlay', async () => {
    const side = agent({ id: 'aside', project_id: 'shop', side_of: 'busy', status: 'needs_you' });
    const asks: Entry = { kind: 'permission', request_id: 'r1', tool_name: 'WebFetch', summary: '', input: { url: 'https://example.com' }, decision: null };
    const page = await open({ agents: [working(), side], transcripts: { busy: [], aside: [asks] } });
    expect(await page.eval<number>(`document.querySelectorAll('.task-card').length`)).toBe(1);
    await openTask(page, 'busy');
    await page.click('[data-action="side"]');
    await page.click('[data-side-permission="r1"][data-allow="true"]');
    await page.waitFor(`window.vixenFake.callsOf('answer_permission').length === 1`, 'the answer to go');
    expect((await page.calls('answer_permission'))[0]).toEqual({ id: 'aside', requestId: 'r1', allow: true });
});

test('Keep as Task moves the side conversation to the task list and opens it with its history', async () => {
    const page = await open({ agents: [working()], transcripts: { busy: [] } });
    await openTask(page, 'busy');
    await sendInTask(page, '/btw Why two tables?');
    await page.click('[data-side="keep"]');
    await page.waitFor(`document.querySelector('.task-card.selected')?.dataset.agent === 'side-busy'`, 'the kept task to open');
    await page.waitFor(`document.querySelector('#agent-body .bubble')?.textContent === 'Why two tables?'`, 'its history');
    expect(await page.visible('#side-chat')).toBe(false);
    expect(await page.eval<number>(`document.querySelectorAll('.task-card').length`)).toBe(2);
});

test('a side question that can’t go is put back in its box', async () => {
    const page = await open({ agents: [working()], transcripts: { busy: [] } });
    await openTask(page, 'busy');
    await page.eval(`window.vixenFake.refuse('ask_side', 'Claude Code isn’t signed in.')`);
    await sendInTask(page, '/btw Why two tables?');
    await page.waitFor(`document.querySelector('#side-input')?.value === 'Why two tables?'`, 'the question back in the box');
    await page.waitFor(`document.querySelector('.toast.error')`, 'why it didn’t go');
    expect(await page.eval<number>(`document.querySelectorAll('#side-body .bubble').length`)).toBe(0);
    await page.eval(`document.querySelectorAll('.toast.error').forEach((toast) => toast.remove())`);
});

test('a second question typed while the first is on its way waits in the box', async () => {
    const page = await open({ agents: [working()], transcripts: { busy: [] } });
    await openTask(page, 'busy');
    await page.eval(`window.vixenFake.hold('ask_side')`);
    await sendInTask(page, '/btw Why two tables?');
    await page.waitFor(`document.querySelector('#side-body .bubble')`, 'the question on its way');
    await page.click('#side-input');
    await page.type('And the other?');
    await page.press('Enter');
    expect(await page.eval<string>(`document.querySelector('#side-input').value`)).toBe('And the other?');
    expect(await page.calls('ask_side')).toHaveLength(1);
    await page.eval(`window.vixenFake.release('ask_side')`);
    await page.waitFor(`document.querySelector('#side-head [data-side="keep"]')`, 'the conversation to open');
    await page.press('Enter');
    await page.waitFor(`document.querySelectorAll('#side-body .bubble').length === 2`, 'the second question');
});

test('archiving the task closes the overlay and lists its side conversation as a task', async () => {
    const side = agent({ id: 'aside', project_id: 'shop', title: 'Why two tables?', side_of: 'busy' });
    const page = await open({ agents: [working(), side], transcripts: { busy: [], aside: [] } });
    await openTask(page, 'busy');
    await page.click('[data-action="side"]');
    await page.waitFor(`document.querySelector('#side-head [data-side="keep"]')`, 'the overlay');
    await page.eval(`window.vixenFake.emit('agent-changed', ${JSON.stringify({ ...side, side_of: null })})`);
    await page.waitFor(`document.querySelector('#side-chat').hidden`, 'the overlay to close');
    await openTask(page, 'aside');
    expect(await page.text('.crumb-title')).toBe('Why two tables?');
});

// ---- Dictation ----------------------------------------------------------------------------

/** Press the microphone and wait until it listens. Gives the recording's name. */
async function dictate(page: Page): Promise<string> {
    await page.click('[data-dictate]');
    await page.waitFor(`document.querySelector('.dictate-button.listening')`, 'the microphone to be on');
    return String((await page.calls('start_dictation')).at(-1)?.session);
}

const heard = (page: Page, session: string, text: string) => page.emit('dictation-heard', { session, text, ended: false, error: null });
const message = (page: Page, box = '#agent-input') => page.eval<string>(`document.querySelector('${box}').value`);
const listening = (page: Page) => page.visible('.dictate-button.listening');

test('dictated words appear at the caret as they are recognised, and wait to be sent', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.click('#agent-input');
    await page.type('Also now');
    for (let step = 0; step < 3; step++) await page.press('ArrowLeft');
    const session = await dictate(page);
    expect(await page.text('.dictate-button')).toBe('Listening');
    expect(await page.clipped('#agent-main')).toEqual([]);
    await page.screenshot('dictation-listening');
    await heard(page, session, 'check the');
    expect(await message(page)).toBe('Also check the now');
    await heard(page, session, 'check the mail');
    expect(await message(page)).toBe('Also check the mail now');

    await page.click('[data-dictate]');
    expect(await listening(page)).toBe(false);
    expect(await page.calls('stop_dictation')).toEqual([{ session, keepLastWords: true }]);
    await heard(page, session, 'check the mail page');
    await page.emit('dictation-heard', { session, text: null, ended: true, error: null });
    await heard(page, session, 'check nothing');
    expect(await message(page), 'the last words still come, and nothing after the end').toBe('Also check the mail page now');
    expect(await page.calls('send_to_agent')).toEqual([]);

    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('send_to_agent').length === 1`, 'the message to go');
    expect((await page.calls('send_to_agent'))[0].text).toBe('Also check the mail page now');
});

test('the shortcut starts dictation in a new task, and Escape stops it', async () => {
    const page = await open();
    await page.click('#new-agent-input');
    await page.press('d', { meta: true, shift: true });
    await page.waitFor(`document.querySelector('.dictate-button.listening')`, 'the microphone to be on');
    const session = String((await page.calls('start_dictation'))[0].session);
    await heard(page, session, 'Build a shop');
    expect(await message(page, '#new-agent-input')).toBe('Build a shop');
    await page.press('Escape');
    expect(await listening(page)).toBe(false);
    expect(await page.calls('stop_dictation')).toEqual([{ session, keepLastWords: true }]);
    expect(await page.calls('create_agent')).toEqual([]);
});

test('switching task stops the microphone, and late words land in no message', async () => {
    const page = await open();
    await openTask(page, 'ready');
    const session = await dictate(page);
    await heard(page, session, 'for this task');
    await openTask(page, 'looking');
    expect(await page.calls('stop_dictation')).toEqual([{ session, keepLastWords: false }]);
    await heard(page, session, 'for this task and more');
    expect(await message(page)).toBe('');
    expect(await listening(page)).toBe(false);
    await openTask(page, 'ready');
    expect(await message(page), 'what was there is kept').toBe('for this task');
});

test('late words after a stop do not follow the user to another task either', async () => {
    const page = await open();
    await openTask(page, 'ready');
    const session = await dictate(page);
    await page.click('[data-dictate]');
    await openTask(page, 'looking');
    await heard(page, session, 'too late');
    expect(await message(page)).toBe('');
    expect((await page.calls('stop_dictation')).at(-1)).toEqual({ session, keepLastWords: false });
});

test('sending the message stops the microphone and drops late words', async () => {
    const page = await open();
    await openTask(page, 'ready');
    const session = await dictate(page);
    await heard(page, session, 'ship it');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('send_to_agent').length === 1`, 'the message to go');
    expect((await page.calls('send_to_agent'))[0], 'dictated words are the user’s own').toMatchObject({ ownWords: 'ship it' });
    await heard(page, session, 'ship it now');
    expect(await page.calls('stop_dictation')).toEqual([{ session, keepLastWords: false }]);
    expect(await message(page)).toBe('');
    expect(await listening(page)).toBe(false);
});

test('leaving the message box for mail, the changes or another window stops the microphone', async () => {
    const page = await open();
    await openTask(page, 'ready');
    const leave = [
        () => page.click('.nav-item[data-view="mail"]'),
        () => page.click('[data-agent-view="changes"]'),
        () =>
            page.eval(
                `Object.defineProperty(document, 'hidden', { value: true, configurable: true }); document.dispatchEvent(new Event('visibilitychange')); delete document.hidden`,
            ),
    ];
    for (const [index, go] of leave.entries()) {
        const session = await dictate(page);
        await go();
        await page.waitFor(`window.vixenFake.callsOf('stop_dictation').length === ${index + 1}`, 'the microphone to stop');
        expect((await page.calls('stop_dictation')).at(-1)).toEqual({ session, keepLastWords: false });
        await page.press('1', { meta: true });
        if (await page.visible('[data-agent-view="chat"]')) await page.click('[data-agent-view="chat"]');
    }
});

test('stopping while macOS still asks for permission keeps the microphone off', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.eval(`window.vixenFake.hold('start_dictation')`);
    await page.click('[data-dictate]');
    await page.waitFor(`document.querySelector('.dictate-button.starting')`, 'the button to say it starts');
    await page.press('Escape');
    expect(await page.calls('stop_dictation')).toHaveLength(1);
    await page.eval(`window.vixenFake.release('start_dictation')`);
    await page.waitFor(`window.vixenFake.callsOf('stop_dictation').length === 2`, 'a microphone that came on after all to be stopped');
    expect(await listening(page)).toBe(false);
});

test('dictation that can’t start or fails says why and leaves the message as it was', async () => {
    const page = await open();
    await openTask(page, 'ready');
    const toasts = () => page.eval<string[]>(`[...document.querySelectorAll('.toast.error')].map((toast) => { toast.remove(); return toast.innerText; })`);
    await page.click('#agent-input');
    await page.type('Kept');
    const denied = 'Allow Vixen in System Settings › Privacy & Security › Microphone to dictate.';
    await page.eval(`window.vixenFake.refuse('start_dictation', ${JSON.stringify(denied)}, 1)`);
    await page.click('[data-dictate]');
    await page.waitFor(`document.querySelector('.toast.error')`, 'why it can’t');
    expect(await toasts()).toEqual([denied]);
    expect(await page.visible('.dictate-button.off')).toBe(true);

    const session = await dictate(page);
    await page.emit('dictation-heard', { session, text: null, ended: true, error: 'Speech recognition stopped. Start dictation again.' });
    expect(await toasts()).toEqual(['Speech recognition stopped. Start dictation again.']);
    expect(await listening(page)).toBe(false);
    expect(await message(page)).toBe('Kept');
});

test('dictation’s language is picked in Settings, and switching it off hides the button', async () => {
    const page = await open();
    expect(await page.visible('[data-dictate]')).toBe(true);
    await page.press(',', { meta: true });
    await page.click('[data-dropdown="dictation_language"]');
    await page.click('[data-pref="dictation_language"][data-value="nl-BE"]');
    await page.click('[data-toggle-pref="dictation"]');
    const saved = (await page.calls('save_preferences')).at(-1)?.preferences as { dictation: boolean; dictation_language: string };
    expect([saved.dictation, saved.dictation_language]).toEqual([false, 'nl-BE']);
    await page.press('1', { meta: true });
    expect(await page.visible('[data-dictate]')).toBe(false);
    await page.press('d', { meta: true, shift: true });
    expect(await page.calls('start_dictation')).toEqual([]);
});

/** What the open task's message box holds. */
const messageTyped = (page: Page) => page.eval<string>(`document.querySelector('#agent-input').value`);

const sentBefore: Entry[] = [
    { kind: 'user', text: 'Build the cart.', typed_by_user: true },
    { kind: 'user', text: 'Add coupons:\n- by code\n- by date', typed_by_user: true },
    { kind: 'user', text: 'Also cover the empty cart.', typed_by_user: false },
    { kind: 'user', text: '/review the coupons', typed_by_user: true },
    { kind: 'user', text: '[GitHub] News on your pull request', typed_by_user: false },
];

test('a follow-up from the agent that started a task shows as another agent’s, not as the user’s', async () => {
    const alerts = agent({ id: 'alerts', project_id: 'shop', title: 'Add alerts', base_commit: 'abc' });
    const entries: Entry[] = [
        { kind: 'user', text: 'Add alerts.', typed_by_user: false },
        { kind: 'user', text: '[Task] From the agent working on “Add <b>search</b>”.\n\nCover the empty case', typed_by_user: false },
        { kind: 'user', text: '[Task] is what I typed', typed_by_user: true },
    ];
    const page = await open({ agents: [alerts], transcripts: { alerts: entries } });
    await openTask(page, 'alerts');
    const report = await page.text('.message-report');
    expect(report).toContain('From another agent');
    expect(report).toContain('Add <b>search</b>');
    expect(report).not.toContain('[Task]');
    expect(await page.eval(`document.querySelectorAll('.message-user').length`), 'what the user typed stays theirs').toBe(2);
});

test('↑ and ↓ in an empty message box step through what the user sent, and Enter sends the one shown', async () => {
    const cart = agent({ id: 'cart', project_id: 'shop', title: 'Build the cart', base_commit: 'abc' });
    const page = await open({ agents: [cart], transcripts: { cart: sentBefore } });
    await openTask(page, 'cart');
    await page.click('#agent-input');
    const steps: string[] = [];
    for (const key of ['ArrowUp', 'ArrowUp', 'ArrowUp', 'ArrowUp', 'ArrowDown', 'ArrowDown', 'ArrowDown']) {
        await page.press(key);
        steps.push(await messageTyped(page));
    }
    const coupons = 'Add coupons:\n- by code\n- by date';
    expect(steps).toEqual(['/review the coupons', coupons, 'Build the cart.', 'Build the cart.', coupons, '/review the coupons', '']);
    expect(await page.visible('.command-menu'), 'a recalled command opens no menu').toBe(false);
    expect(await page.calls('send_to_agent'), 'stepping sends nothing').toEqual([]);

    await page.press('ArrowUp');
    await page.press('ArrowUp');
    // Drawn again with the worktree panel, the box keeps what it shows.
    await page.click('[data-action="toggle-panel"]');
    expect(await messageTyped(page)).toBe(coupons);
    await page.click('#agent-input');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('send_to_agent').length === 1`, 'the message to be sent');
    expect(await page.calls('send_to_agent')).toEqual([{ id: 'cart', text: coupons, images: [], files: [], ownWords: '' }]);
    expect(await messageTyped(page), 'the box empties').toBe('');
    await page.click('[data-action="toggle-panel"]');
    expect(await messageTyped(page), 'and stays empty').toBe('');
});

test('an edited or typed message keeps the arrows for the caret, and another task has its own messages', async () => {
    const cart = agent({ id: 'cart', project_id: 'shop', title: 'Build the cart', base_commit: 'abc' });
    const footer = agent({ id: 'footer', project_id: 'shop', title: 'Fix the footer', base_commit: 'abc' });
    const page = await open({ agents: [cart, footer], transcripts: { cart: sentBefore, footer: [{ kind: 'user', text: 'Fix the footer.' }] } });
    await openTask(page, 'cart');
    await page.click('#agent-input');
    await page.press('ArrowUp');
    await page.press('ArrowUp');

    // Left while a message is recalled: neither task keeps it.
    await openTask(page, 'footer');
    await page.waitFor(`document.querySelector('.crumb-title')?.textContent === 'Fix the footer'`, 'the other task');
    expect(await messageTyped(page)).toBe('');
    await page.click('#agent-input');
    await page.press('ArrowUp');
    expect(await messageTyped(page)).toBe('Fix the footer.');
    await openTask(page, 'cart');
    await page.waitFor(`document.querySelector('.crumb-title')?.textContent === 'Build the cart'`, 'the first task again');
    expect(await messageTyped(page), 'no draft was made of it').toBe('');

    await page.click('#agent-input');
    await page.press('ArrowUp');
    await page.press('ArrowUp');
    await page.type('!');
    const edited = 'Add coupons:\n- by code\n- by date!';
    const caret = `document.querySelector('#agent-input').selectionStart`;
    await page.press('ArrowUp');
    expect(await messageTyped(page), 'the edited message stays').toBe(edited);
    expect(await page.eval<number>(caret), 'and the caret moves up a line').toBeLessThan(edited.length);
    await page.press('ArrowDown');
    await page.press('ArrowDown');
    expect(await messageTyped(page)).toBe(edited);

    // Once edited it is a draft like any other.
    await openTask(page, 'footer');
    await page.waitFor(`document.querySelector('.crumb-title')?.textContent === 'Fix the footer'`, 'the other task');
    await openTask(page, 'cart');
    await page.waitFor(`document.querySelector('#agent-input')?.value === ${JSON.stringify(edited)}`, 'the draft to be kept');

    await page.press('/', { meta: true });
    await page.waitFor(`!document.querySelector('#dialog').hidden`, 'the list of shortcuts');
    expect(await page.text('#dialog-body')).toContain('In an empty message box, ↑ and ↓ bring back what you sent.');
});

const passed = [
    { name: 'tests', outcome: 'passed' as const, url: null },
    { name: 'lint', outcome: 'passed' as const, url: null },
];
const prTask = { id: 'pr', project_id: 'shop', title: 'Add a page', branch: 'vixen/answer-to-everything' };
const green = { conflicts: false, checks: passed };

test('the bar shows each state of a task, fits the narrowest window and reads well in light and dark', async () => {
    const failing = [{ name: 'tests', outcome: 'failed' as const, url: null }];
    const running = [{ name: 'tests', outcome: 'running' as const, url: null }];
    const states = [
        { task: agent({ ...prTask, base_commit: 'abc' }), title: 'No pull request yet', button: 'Create pull request' },
        { task: withPullRequest(prTask, green), at: branch({ to_commit: 2, to_push: 1 }), title: 'Local changes', button: 'Commit and push' },
        { task: withPullRequest(prTask, green), title: 'Ready to merge', button: 'Merge' },
        { task: withPullRequest(prTask, green, { state: 'MERGED' }), title: 'Merged', button: null },
        { task: withPullRequest(prTask, green, { state: 'CLOSED' }), title: 'Closed', button: 'Open on GitHub' },
        { task: withPullRequest(prTask, { ...green, checks: running }), title: 'Checks running', button: null },
        { task: withPullRequest(prTask, { ...green, checks: failing }), title: 'Checks failed', button: 'Fix checks' },
        { task: withPullRequest(prTask, { ...green, conflicts: true }), title: 'Conflicts', button: 'Fix conflicts' },
        { task: withPullRequest(prTask, { ...green, review: 'changes_requested' }), title: 'Changes requested', button: 'Open on GitHub' },
        { task: withPullRequest(prTask, { ...green, review: 'review_required' }), title: 'Review needed', button: 'Open on GitHub' },
        { task: withPullRequest(prTask, { ...green, draft: true }), title: 'Draft', button: 'Open on GitHub' },
        { task: withPullRequest(prTask, { ...green, conflicts: null }), title: 'Checking…', button: null },
        { task: withPullRequest(prTask, green, { error: 'offline' }), title: 'Couldn’t check GitHub', button: 'Check again' },
        { task: withPullRequest(prTask, green), at: branch({ busy: true }), title: 'Vixen is working on the branch…', button: null },
        { task: withPullRequest({ ...prTask, status: 'working', running: true }, green), title: 'The agent is working', button: null },
        { task: agent({ ...prTask, base_commit: 'abc' }), at: branch({ pull_requests: false, to_push: null }), title: 'Not merged yet', button: 'Merge' },
    ];
    for (const scheme of ['light', 'dark'] as const) {
        for (const [index, { task, at, title, button }] of states.entries()) {
            const page = await open({ agents: [task], branches: { pr: at ?? branch() }, transcripts: { pr: [] } }, { width: 940, height: 560, scheme });
            await openTask(page, 'pr');
            await barSays(page, title);
            const main = await page.eval<string | null>(`document.querySelector('#finish-bar .finish-actions .button:not(.finish-more)')?.innerText.trim() ?? null`);
            expect(main, title).toBe(button);
            expect(await page.eval(`document.querySelector('.finish-chip')?.innerText.trim() ?? null`), title).toBe(task.pull_request ? '#7' : null);
            expect(await page.clipped('#finish-bar'), title).toEqual([]);
            expect(await page.hardToRead('#finish-bar'), `${title} in ${scheme}`).toEqual([]);
            const fits = `(() => { const bar = document.querySelector('.finish-bar').getBoundingClientRect(); const more = document.querySelector('.finish-more').getBoundingClientRect(); return bar.right <= innerWidth && more.right <= bar.right; })()`;
            expect(await page.eval(fits), title).toBe(true);
            const looks = `[...new Set([...document.querySelectorAll('.finish-actions .button')].map((part) => getComputedStyle(part).backgroundColor))]`;
            expect(await page.eval<string[]>(looks), `${title}: the arrow has its button's color`).toHaveLength(1);
            await page.screenshot(`finish-${scheme}-${index}`);
            expect(await page.problems()).toEqual([]);
            if (scheme === 'light' || index < states.length - 1) await page.close();
        }
    }
});

test('Merge merges the shown commit once, and after a failure the bar shows how it really is', async () => {
    const page = await open({ agents: [withPullRequest(prTask, green)], branches: { pr: branch() }, transcripts: { pr: [] } }, { width: 1240, height: 800 });
    await openTask(page, 'pr');
    await barSays(page, 'Ready to merge');
    const merge = '#finish-bar [data-merge-head]';
    await page.eval(`window.vixenFake.refuse('merge_pull_request', 'The branch changed since you looked at it.', 1); window.vixenFake.hold('merge_pull_request')`);
    await page.eval(`(() => { const button = document.querySelector('${merge}'); button.click(); button.click(); document.querySelector('${merge}')?.click(); })()`);
    await barSays(page, 'Merging…');
    expect(await page.calls('merge_pull_request')).toEqual([{ id: 'pr', head: 'abc' }]);
    // The panel being drawn again doesn't bring the button back.
    await page.emit('agent-changed', withPullRequest(prTask, { ...green, read_at: '2026-12-25T10:00:00Z' }));
    await barSays(page, 'Merging…');

    // It failed because someone committed: the bar never goes back to what it showed before.
    await page.eval(
        `window.vixenFake.branch('pr', ${JSON.stringify(branch({ head: 'def', to_push: 1 }))}); window.vixenFake.hold('branch_state'); window.vixenFake.release('merge_pull_request')`,
    );
    await page.waitFor(`document.querySelector('.toast.error')`, 'why it failed');
    await barSays(page, 'Checking…');
    await page.eval(`window.vixenFake.release('branch_state')`);
    await barSays(page, 'Local changes');
    expect(await page.calls('merge_pull_request')).toHaveLength(1);
    await page.eval(`document.querySelector('.toast.error').remove()`);
    // All of it is committed: pushing asks nothing.
    await page.clickText('#finish-bar .button', 'Push');
    await page.waitFor(`window.vixenFake.callsOf('open_pull_request').length === 1`, 'the push');
    expect(await page.calls('open_pull_request')).toEqual([{ id: 'pr', message: '' }]);

    await page.click('.finish-chip');
    await page.waitFor(`window.vixenFake.callsOf('open_url').length === 1`, 'GitHub to open');
});

test('the bar stays in every view and with the panel closed, and an old answer about the branch is dropped', async () => {
    const page = await open({ agents: [withPullRequest(prTask, green)], branches: { pr: branch({ to_commit: 1 }) }, transcripts: { pr: [] } }, { width: 1240, height: 800 });
    await page.eval(`window.vixenFake.hold('branch_state')`);
    await openTask(page, 'pr');
    await barSays(page, 'Checking…');
    // The agent starts and is done again while git still answers.
    await page.waitFor(`window.vixenFake.callsOf('branch_state').length >= 1`, 'the first look');
    await page.emit('agent-changed', withPullRequest({ ...prTask, status: 'working', running: true }, green));
    await barSays(page, 'The agent is working');
    const before = (await page.calls('branch_state')).length;
    await page.eval(`window.vixenFake.releaseOldest('branch_state')`);
    await page.emit('agent-changed', withPullRequest(prTask, green));
    await page.waitFor(`window.vixenFake.callsOf('branch_state').length > ${before}`, 'a new look');
    await barSays(page, 'Checking…');
    await page.eval(`window.vixenFake.release('branch_state')`);
    await barSays(page, 'Local changes');

    const top = `document.querySelector('.finish-bar').offsetTop`;
    const place = await page.eval<number>(top);
    await page.click('[data-action="toggle-panel"]');
    await page.click('#view-tabs [data-agent-view="changes"]');
    await barSays(page, 'Local changes');
    expect(await page.eval(top)).toBe(place);
});

test('Stop says at once that the agent is stopping, and asks it only once', async () => {
    const page = await open({ agents: [agent({ id: 'busy', status: 'working', running: true, base_commit: 'abc' })], transcripts: { busy: [] } });
    await openTask(page, 'busy');
    await page.eval(`window.vixenFake.hold('stop_agent')`);
    await page.click('#status-line [data-action="stop"]');
    await page.waitFor(`document.querySelector('#status-line').innerText.trim() === 'Stopping…'`, 'it to say so before Rust answers');
    await page.press('.', { meta: true });
    await page.press('.', { meta: true });
    await page.eval(`window.vixenFake.release('stop_agent')`);
    // Still at work while it finishes up.
    await page.eval(`window.vixenFake.emit('agent-changed', ${JSON.stringify(agent({ id: 'busy', status: 'working', running: true, base_commit: 'abc', cost_usd: 1 }))})`);
    expect(await page.text('#status-line')).toBe('Stopping…');
    expect(await page.calls('stop_agent')).toEqual([{ id: 'busy' }]);

    await page.eval(`window.vixenFake.emit('agent-changed', ${JSON.stringify(agent({ id: 'busy', status: 'idle', base_commit: 'abc' }))})`);
    await page.waitFor(`document.querySelector('#status-line').innerText.trim() === ''`, 'the line to go once it stopped');
    // The next turn is an ordinary one, and a stop that fails can be tried again.
    await page.eval(`window.vixenFake.emit('agent-changed', ${JSON.stringify(agent({ id: 'busy', status: 'working', running: true, base_commit: 'abc' }))})`);
    await page.waitFor(`document.querySelector('#status-line [data-action="stop"]')`, 'Stop for the next turn');
    await page.eval(`window.vixenFake.refuse('stop_agent', 'The agent isn’t running.', 1)`);
    await page.click('#status-line [data-action="stop"]');
    await page.waitFor(`document.querySelector('.toast.error') && document.querySelector('#status-line [data-action="stop"]')`, 'why, and Stop again');
    await page.eval(`document.querySelector('.toast.error').remove()`);
});

test('Stop in a side question says at once that it is stopping', async () => {
    const side = { id: 'aside', project_id: 'shop', side_of: 'x', looking: true, running: true };
    const page = await open({
        agents: [agent({ id: 'x', status: 'working', running: true, base_commit: 'abc' }), agent({ ...side, status: 'working' })],
        transcripts: { x: [], aside: [] },
    });
    await openTask(page, 'x');
    await page.click('[data-action="side"]');
    await page.waitFor(`document.querySelector('[data-side="stop"]')`, 'the side question at work');
    await page.click('[data-side="stop"]');
    await page.waitFor(`document.querySelector('#side-status').innerText.trim() === 'Stopping…'`, 'it to say so');
    expect(await page.calls('stop_agent')).toEqual([{ id: 'aside' }]);
    expect(await page.text('#status-line'), 'the task itself goes on').not.toContain('Stopping');
    await page.eval(`window.vixenFake.emit('agent-changed', ${JSON.stringify(agent({ ...side, running: false, status: 'idle' }))})`);
    await page.waitFor(`!document.querySelector('#side-status').innerText.includes('Stopping')`, 'the line to go once it stopped');
});

test('Ask Agent to Merge shows its message first, and sends it as changed', async () => {
    const page = await open({ agents: [withPullRequest(prTask, { ...green, conflicts: true })], branches: { pr: branch({ merge_method: 'squash' }) }, transcripts: { pr: [] } });
    await openTask(page, 'pr');
    await barSays(page, 'Conflicts');
    await page.click('[data-panel-menu="finish"]');
    await page.clickText('.context-item', 'Ask Agent to Merge…');
    const field = `document.querySelector('#dialog-body textarea')`;
    await page.waitFor(`${field}?.value.includes('gh pr merge --squash')`, 'the message');
    expect(await page.eval<string>(`document.querySelector('.branch-route code:last-child').textContent`), 'where it goes').toBe('main');
    expect(await page.eval<boolean>(`${field}.selectionStart === ${field}.value.length`), 'the first key doesn’t replace it').toBe(true);
    expect(await page.calls('send_to_agent')).toEqual([]);
    await page.eval(`${field}.value = 'Merge it, but keep the old header.'`);
    await page.clickText('#dialog-actions button', 'Send');
    await page.waitFor(`window.vixenFake.callsOf('send_to_agent').length === 1`, 'the message to go');
    expect(await page.calls('send_to_agent')).toEqual([{ id: 'pr', text: 'Merge it, but keep the old header.' }]);
});

test('a message to the agent that couldn’t be sent is there to send again', async () => {
    const page = await open({ agents: [withPullRequest(prTask, { ...green, conflicts: true })], branches: { pr: branch() }, transcripts: { pr: [] } });
    await openTask(page, 'pr');
    await barSays(page, 'Conflicts');
    await page.eval(`window.vixenFake.refuse('send_to_agent', 'The agent couldn’t be started.', 1)`);
    await page.click('[data-panel-menu="finish"]');
    await page.clickText('.context-item', 'Ask Agent to Merge…');
    const field = `document.querySelector('#dialog-body textarea')`;
    await page.waitFor(`${field}?.value.includes('gh pr merge')`, 'the message');
    await page.eval(`${field}.value = 'Merge it, but keep the old header.'`);
    await page.clickText('#dialog-actions button', 'Send');
    await page.waitFor(`document.querySelector('.toast.error')`, 'why it failed');
    await page.waitFor(`!document.querySelector('#dialog').hidden && ${field}?.value === 'Merge it, but keep the old header.'`, 'the message again');
    await page.eval(`document.querySelector('.toast.error').remove()`);
    await page.clickText('#dialog-actions button', 'Send');
    await page.waitFor(`window.vixenFake.callsOf('send_to_agent').length === 2`, 'the second try');
    expect((await page.calls('send_to_agent')).at(-1)).toEqual({ id: 'pr', text: 'Merge it, but keep the old header.' });
});

test('a commit message of your own is there again after a merge or pull request that failed', async () => {
    for (const { command, button, send } of [
        { command: 'merge_agent', button: '[data-action="merge"]', send: 'Commit & merge' },
        { command: 'open_pull_request', button: '[data-action="pull-request"]', send: 'Open pull request' },
    ]) {
        const page = await open({
            agents: [agent({ ...prTask, base_commit: 'abc', base_branch: 'main' })],
            branches: { pr: branch({ pull_requests: command !== 'merge_agent', to_push: null }) },
            transcripts: { pr: [] },
        });
        await openTask(page, 'pr');
        await page.eval(`window.vixenFake.refuse('${command}', 'Main has changes that aren’t committed.', 1)`);
        const field = `document.querySelector('#dialog-body textarea')`;
        await page.click(`#finish-bar ${button}`);
        await page.waitFor(`${field}?.value.startsWith('Add ')`, 'the written message');
        await page.eval(`${field}.value = 'My own words'`);
        await page.clickText('#dialog-actions button', send);
        await page.waitFor(`document.querySelector('.toast.error')`, 'why it failed');
        await page.eval(`document.querySelector('.toast.error').remove()`);
        await page.click(`#finish-bar ${button}`);
        await page.waitFor(`!document.querySelector('#dialog').hidden && ${field}?.value === 'My own words'`, 'the message as it was typed');
        await page.clickText('#dialog-actions button', send);
        await page.waitFor(`window.vixenFake.callsOf('${command}').length === 2`, 'the second try');
        expect((await page.calls(command)).at(-1)).toMatchObject({ id: 'pr', message: 'My own words' });
        if (command === 'merge_agent') await page.close();
    }
});

test('a project that can’t have pull requests commits and merges here, and its menu never mentions one', async () => {
    const page = await open({
        agents: [agent({ ...prTask, base_commit: 'abc', base_branch: 'main' })],
        branches: { pr: branch({ pull_requests: false, to_push: null }) },
        transcripts: { pr: [] },
    });
    await openTask(page, 'pr');
    await barSays(page, 'Not merged yet');
    await page.click('[data-panel-menu="finish"]');
    await page.waitFor(`document.querySelector('.context-menu')`, 'the menu');
    const menu = await page.text('.context-menu');
    expect(menu).toContain('Commit & Merge into main');
    expect(menu).not.toMatch(/pull request|push|ask agent/i);
    await page.press('Escape');
    await page.click('#finish-bar [data-action="merge"]');
    await page.waitFor(`document.querySelector('#dialog-body textarea')?.value === 'Add the confirmation page'`, 'the written message');
    await page.clickText('#dialog-actions button', 'Commit & merge');
    await page.waitFor(`window.vixenFake.callsOf('merge_agent').length === 1`, 'the merge');
    expect(await page.calls('merge_agent')).toMatchObject([{ id: 'pr', reviewed: 'reviewed-files' }]);
});

/** Open Settings on one section. */
async function openSettings(page: Page, section: string): Promise<void> {
    await page.click('.nav-item[data-view="settings"]');
    await page.click(`.settings-nav-item[data-section="${section}"]`);
}

/** Pick `value` in the Settings menu `key`. */
async function pickSetting(page: Page, key: string, value: string): Promise<void> {
    await page.click(`[data-dropdown="${key}"]`);
    await page.click(`[data-pref="${key}"][data-value="${value}"]`);
}

/** What the Settings menu `key` shows. */
const settingShown = (page: Page, key: string) => page.eval<string>(`document.querySelector('[data-dropdown="${key}"]').innerText.trim()`);

/** Close the error toasts, which a test expected. */
const closeErrors = (page: Page) => page.eval(`document.querySelectorAll('.toast.error').forEach((toast) => toast.remove())`);

const dialogOpen = `!document.querySelector('#dialog').hidden`;
const dialogClosed = `document.querySelector('#dialog').hidden`;

test('the Agents settings are in groups with room, and nothing in them is cut off', async () => {
    const page = await open({}, { width: 1000, height: 700 });
    await openSettings(page, 'agents');
    expect(await page.eval(`[...document.querySelectorAll('#settings-content h2')].map((title) => title.innerText)`)).toEqual([
        'Agents',
        'Model',
        'Permissions',
        'Starting tasks',
        'While tasks work',
        'Limits',
        'When tasks finish',
        'Instructions',
        'Templates',
    ]);
    expect(await page.clipped('#settings')).toEqual([]);
    for (const [key, value] of [
        ['review_rounds', '5'],
        ['checks_at_once', '4'],
        ['script_timeout', '60'],
    ]) {
        await pickSetting(page, key, value);
        await page.waitFor(`window.vixenFake.callsOf('save_preferences').at(-1)?.args.preferences.${key} === '${value}'`, `${key} to be saved`);
    }
    expect(await settingShown(page, 'script_timeout')).toBe('1 hour');
});

test('with ⌘Enter picked, Enter makes a new line in every message box and ⌘Enter sends', async () => {
    const page = await open();
    await openTask(page, 'ready');
    expect(await page.eval(`document.querySelector('#agent-composer .send-button').title`)).toBe('Send (Enter)');
    await openSettings(page, 'general');
    await page.click('[data-pref="send_with"][data-value="command_enter"]');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').at(-1)?.args.preferences.send_with === 'command_enter'`, 'the key to be saved');
    expect(await page.text('#settings-content')).toContain('Enter makes a new line.');

    await openTask(page, 'ready');
    expect(await page.eval(`document.querySelector('#agent-composer .send-button').title`)).toBe('Send (⌘Enter)');
    await page.click('#agent-input');
    await page.type('One');
    await page.press('Enter');
    await page.type('two');
    expect(await messageTyped(page)).toBe('One\ntwo');
    expect(await page.calls('send_to_agent')).toEqual([]);
    await page.press('Enter', { meta: true });
    await page.waitFor(`window.vixenFake.callsOf('send_to_agent').length === 1`, 'the message to be sent');
    expect((await page.calls('send_to_agent'))[0]).toMatchObject({ text: 'One\ntwo' });

    await page.click('[data-agent-view="changes"]');
    await page.click('.diff-comment-add');
    await page.waitFor(`document.activeElement?.id === 'comment-input'`, 'the comment box');
    await page.type('Use');
    await page.press('Enter');
    await page.type('the port.');
    expect(await page.eval(`document.querySelector('#comment-input').value`)).toBe('Use\nthe port.');
    await page.press('Enter', { meta: true });
    await page.waitFor(`document.querySelector('[data-action="send-comments"]')`, 'the comment to be added');

    await page.click('#new-agent, [title^="New agent"]');
    await page.click('#new-agent-input');
    await page.type('Add');
    await page.press('Enter');
    await page.type('a sitemap.');
    expect(await page.calls('create_agent')).toEqual([]);
    await page.press('Enter', { meta: true });
    await page.waitFor(`window.vixenFake.callsOf('create_agent').length === 1`, 'the task to start');
});

test('with ⌘Enter picked, plan feedback and side questions take it too', async () => {
    const planning = agent({
        id: 'planning',
        project_id: 'shop',
        title: 'Add a newsletter signup',
        base_commit: 'abc',
        status: 'needs_you',
        pending_permissions: 1,
        permission_mode: 'plan',
    });
    const plan: Entry = { kind: 'permission', request_id: 'p1', tool_name: 'ExitPlanMode', summary: 'Handed you its plan', input: { plan: '1. Add a form.' }, decision: null };
    const page = await open({ agents: [planning, working()], transcripts: { planning: [plan], busy: [] }, preferences: { send_with: 'command_enter' } });
    await openTask(page, 'planning');
    await page.waitFor(`document.querySelector('[data-plan-feedback="p1"]')`, 'the plan');
    expect(await page.eval(`document.querySelector('[data-plan-feedback="p1"]').placeholder`)).toBe('What should change? ⌘Enter sends it back.');
    await page.click('[data-plan-feedback="p1"]');
    await page.type('Also mail.');
    await page.press('Enter');
    expect(await page.calls('revise_plan')).toEqual([]);
    await page.press('Enter', { meta: true });
    await page.waitFor(`window.vixenFake.callsOf('revise_plan').length === 1`, 'the plan to be sent back');

    await openTask(page, 'busy');
    await page.click('#agent-input');
    await page.type('/btw Why?');
    await page.press('Enter', { meta: true });
    await page.waitFor(`window.vixenFake.callsOf('ask_side').length === 1`, 'the side question');
    await page.waitFor(`document.querySelector('#side-head [data-side="keep"]')`, 'the conversation to open');
    await page.click('#side-input');
    await page.type('And');
    await page.press('Enter');
    await page.type('then?');
    expect(await page.eval(`document.querySelector('#side-input').value`)).toBe('And\nthen?');
    expect(await page.eval(`document.querySelector('#side-composer .send-button').title`)).toBe('Ask (⌘Enter)');
    await page.press('Enter', { meta: true });
    await page.waitFor(`document.querySelectorAll('#side-body .bubble').length === 2`, 'the second question');
});

test('with ⌘Enter picked, Enter in the commit message makes a new line', async () => {
    const page = await open({
        agents: [agent({ ...prTask, base_commit: 'abc', base_branch: 'main' })],
        branches: { pr: branch({ pull_requests: false, to_push: null }) },
        transcripts: { pr: [] },
        preferences: { send_with: 'command_enter' },
    });
    await openTask(page, 'pr');
    await barSays(page, 'Not merged yet');
    await page.click('#finish-bar [data-action="merge"]');
    await page.waitFor(`document.querySelector('#dialog-body textarea')?.value === 'Add the confirmation page'`, 'the written message');
    await page.press('End');
    await page.press('Enter');
    expect(await page.eval(dialogOpen), 'Enter doesn’t merge').toBe(true);
    expect(await page.calls('merge_agent')).toEqual([]);
    await page.press('Enter', { meta: true });
    await page.waitFor(`window.vixenFake.callsOf('merge_agent').length === 1`, 'the merge');
});

test('with ⌘Enter picked, a field of one line still takes Enter', async () => {
    const page = await open({ preferences: { send_with: 'command_enter' } });
    await openSettings(page, 'agents');
    await pickSetting(page, 'agent_budget', 'custom');
    await page.waitFor(dialogOpen, 'the amount to be asked');
    await page.type('3');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').at(-1)?.args.preferences.agent_budget === '3'`, 'the limit to be saved');
});

test('a spending limit of the user’s own is asked again until it can be one', async () => {
    const page = await open();
    await openSettings(page, 'agents');
    await pickSetting(page, 'agent_budget', 'custom');
    await page.waitFor(dialogOpen, 'the amount to be asked');
    for (const refused of ['0', '-5', 'Infinity', '99999']) {
        await page.eval(`document.querySelector('#dialog-body input').select()`);
        await page.type(refused);
        await page.press('Enter');
        await page.waitFor(`document.querySelector('.toast.error')?.innerText.includes('from $0.01 to $1000')`, `${refused} to be refused`);
        expect(await page.eval(`document.querySelector('#dialog-body input').value`), 'what was typed is there to change').toBe(refused);
        await closeErrors(page);
    }
    expect(await page.calls('save_preferences')).toEqual([]);
    await page.eval(`document.querySelector('#dialog-body input').select()`);
    await page.type('7,5');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').at(-1)?.args.preferences.agent_budget === '7.50'`, 'the limit to be saved');
    expect(await settingShown(page, 'agent_budget')).toBe('$7.50');
    expect(await page.text('#settings-content')).toContain('Stops at $7.50 and asks to go on.');
    await pickSetting(page, 'agent_budget', 'custom');
    await page.waitFor(dialogOpen, 'to change it');
    await page.press('Escape');
    expect(await settingShown(page, 'agent_budget'), 'cancelled, it stays').toBe('$7.50');
});

test('keeping fewer mails says how many go, and deletes none when cancelled, not counted or not saved', async () => {
    const page = await open({ caught: { mails: 299, webhooks: 0 } });
    const listed = `document.querySelectorAll('.mail-item[data-id]').length`;
    await page.waitFor(`${listed} === 300`, 'the mails');
    await openSettings(page, 'mail');
    await pickSetting(page, 'mails_kept', '100');
    await page.waitFor(dialogOpen, 'to be asked first');
    expect(await page.text('#dialog')).toContain('Delete 200 mails?');
    expect((await page.calls('caught_past_limit'))[0]).toEqual({ what: 'mails', keep: 100 });
    await page.clickText('#dialog button', 'Cancel');
    await page.waitFor(dialogClosed, 'the question to close');
    expect(await settingShown(page, 'mails_kept')).toBe('1,000');
    expect(await page.calls('save_preferences')).toEqual([]);

    await page.eval(`window.vixenFake.refuse('caught_past_limit', 'Vixen couldn’t count.', 1)`);
    await pickSetting(page, 'mails_kept', '100');
    await page.waitFor(`document.querySelector('.toast.error')`, 'the count to fail');
    await closeErrors(page);
    expect(await page.calls('save_preferences'), 'not counted, nothing changes').toEqual([]);

    await page.eval(`window.vixenFake.refuse('save_preferences', 'The disk is full.', 1)`);
    await pickSetting(page, 'mails_kept', '100');
    await page.waitFor(dialogOpen, 'to be asked again');
    await page.clickText('#dialog button', 'Delete 200 Mails');
    await page.waitFor(`document.querySelector('.toast.error')?.innerText.includes('The disk is full.')`, 'saving to fail');
    await closeErrors(page);
    expect(await settingShown(page, 'mails_kept'), 'back to what is saved').toBe('1,000');
    expect(await page.eval(listed), 'no mail left the list').toBe(300);

    await pickSetting(page, 'mails_kept', '100');
    await page.waitFor(dialogOpen, 'to be asked again');
    await page.clickText('#dialog button', 'Delete 200 Mails');
    await page.waitFor(`${listed} === 100`, 'the older mails to go');
    // More, or as many as there are, deletes nothing.
    await pickSetting(page, 'mails_kept', '2500');
    await page.waitFor(`window.vixenFake.callsOf('save_preferences').at(-1)?.args.preferences.mails_kept === '2500'`, 'more to be kept');
    expect(await page.eval(dialogClosed)).toBe(true);
});

test('keeping fewer webhooks asks first and takes the older ones off the list', async () => {
    const page = await open({ caught: { mails: 0, webhooks: 150 } });
    const listed = `document.querySelectorAll('[data-webhook-id]').length`;
    await page.waitFor(`${listed} > 150`, 'the webhooks');
    await openSettings(page, 'webhooks');
    await pickSetting(page, 'webhooks_kept', '100');
    await page.waitFor(dialogOpen, 'to be asked first');
    expect(await page.text('#dialog-title')).toMatch(/^Delete \d+ webhooks\?$/);
    await page.press('Enter');
    await page.waitFor(`${listed} === 100`, 'the older webhooks to go');
    expect(await settingShown(page, 'webhooks_kept')).toBe('100');
    expect(await page.clipped('#settings')).toEqual([]);
});

test('templates are added, renamed and changed in Settings, and a name that is taken loses nothing typed', async () => {
    const page = await open({ settings: { templates: [{ name: 'Release', text: 'Release it.' }] } });
    await openSettings(page, 'agents');
    await page.click('[data-new-template]');
    await page.click('#template-name');
    await page.type('release');
    await page.click('#template-text');
    await page.type('Review');
    await page.press('Enter');
    await page.type('it all.');
    await page.clickText('#dialog button', 'Add Template');
    await page.waitFor(`document.querySelector('.toast.error')?.innerText.includes('already a template called “Release”')`, 'the name to be refused');
    await closeErrors(page);
    expect(await page.eval(`document.querySelector('#template-text').value`)).toBe('Review\nit all.');
    await page.eval(`document.querySelector('#template-name').select()`);
    await page.click('#template-name');
    await page.eval(`document.querySelector('#template-name').select()`);
    await page.type('Review');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('[data-edit-template="Review"]')`, 'the new template');

    await page.click('[data-edit-template="Review"]');
    await page.eval(`document.querySelector('#template-name').select()`);
    await page.click('#template-name');
    await page.eval(`document.querySelector('#template-name').select()`);
    await page.type('Look over');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('[data-edit-template="Look over"]')`, 'its new name');
    expect(await page.eval(`[...document.querySelectorAll('[data-edit-template]')].map((button) => button.dataset.editTemplate)`)).toEqual(['Look over', 'Release']);
    expect((await page.calls('edit_template')).at(-1)).toEqual({ original: 'Review', name: 'Look over', text: 'Review\nit all.' });

    await page.click('[data-delete-template="Release"]');
    await page.waitFor(`!document.querySelector('[data-edit-template="Release"]')`, 'it to be removed');
    expect(await page.clipped('#settings')).toEqual([]);
});

test('what is typed in Settings stays while something else in it is changed, and goes once saved or cancelled', async () => {
    const page = await open({ providers: [provider({ id: 'router', name: 'OpenRouter' })] });
    const valueOf = (selector: string) => page.eval<string>(`document.querySelector(${JSON.stringify(selector)}).value`);
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="git"]');
    await page.click('input[name="prefix"]');
    await page.press('End');
    await page.type('mine');
    const typed = await valueOf('input[name="prefix"]');
    await page.click('[data-dropdown="merge_method"]');
    await page.waitFor(`document.querySelector('.dropdown.open')`, 'the menu');
    expect(await valueOf('input[name="prefix"]'), 'after opening a menu').toBe(typed);
    await page.press('Escape');
    await page.waitFor(`!document.querySelector('.dropdown.open')`, 'the menu to close');
    await page.click('[data-toggle-pref="follow_pull_request_template"]');
    expect(await valueOf('input[name="prefix"]'), 'after a switch').toBe(typed);

    await page.click('[data-section="providers"]');
    await page.click('[data-provider-open="router"]');
    await page.click('[data-key-form="router"] input');
    await page.type('sk-secret');
    await page.click('[data-provider-field="name"][data-id="router"]');
    await page.press('End');
    await page.type(' 2');
    // Leaving the name saves it; the click that left it still counts.
    await page.click('[data-key-form="router"] button[type="submit"]');
    await page.waitFor(`window.vixenFake.callsOf('set_provider_key').length === 1`, 'the key to be saved with the first click');
    expect(await page.calls('set_provider_key')).toEqual([{ id: 'router', key: 'sk-secret' }]);
    expect(((await page.calls('save_provider'))[0] as { provider: { name: string } }).provider.name).toBe('OpenRouter 2');
    await page.waitFor(`document.querySelector('[data-provider="router"] .settings-label').innerText.includes('OpenRouter 2')`, 'the card to show the name');
    await page.waitFor(`document.querySelector('[data-key-form="router"] input')?.value === ''`, 'the saved key to leave its field');
});

test('instructions that couldn’t be saved don’t say they were', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="agents"]');
    await page.eval(`window.vixenFake.refuse('save_preferences', 'Vixen couldn’t save your settings.')`);
    await page.click('#settings-instructions');
    await page.type('Run the tests first.');
    await page.waitFor(`document.querySelector('.toast.error')`, 'why not');
    expect(await page.eval<boolean>(`document.querySelector('#instructions-saved').hidden`)).toBe(true);
    await page.eval(`window.vixenFake.refuse('save_preferences', null)`);
    await page.type(' Twice.');
    await page.waitFor(`!document.querySelector('#instructions-saved').hidden`, 'word that it is saved now');
    await page.eval(`document.querySelectorAll('.toast.error').forEach((toast) => toast.remove())`);
});

test('running a task again asks before it replaces the new task being written, with its files', async () => {
    const page = await open();
    await page.click('#new-agent-input');
    await page.type('Something half written');
    await page.eval(`(() => {
        const data = new DataTransfer();
        data.items.add(new File(['x'], 'notes.txt', { type: 'text/plain' }));
        document.querySelector('#new-agent-input').dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }));
    })()`);
    await page.waitFor(`document.querySelector('[data-remove-attachment]')`, 'the file');
    const runAgain = async () => {
        await openTask(page, 'ready');
        await page.click('[data-action="run-again"]');
        await page.waitFor(`!document.querySelector('#dialog').hidden`, 'the question');
    };
    await runAgain();
    await page.clickText('#dialog-actions button', 'Cancel');
    await page.click('[data-action="new-task"]');
    await page.waitFor(`document.querySelector('#new-agent-input')?.value === 'Something half written'`, 'the draft, untouched');
    expect(await page.visible('[data-remove-attachment]')).toBe(true);
    await runAgain();
    await page.clickText('#dialog-actions button', 'Replace');
    await page.waitFor(`document.querySelector('#new-agent-input')`, 'the composer');
    expect(await page.eval<string>(`document.querySelector('#new-agent-input').value`)).not.toContain('half written');
    expect(await page.eval<boolean>(`!!document.querySelector('[data-remove-attachment]')`), 'the file went too').toBe(false);
});

test('the Enter that picks a word in an input method doesn’t send, confirm or choose anything', async () => {
    const page = await open();
    const pickWord = (selector: string) =>
        page.eval(
            `document.querySelector(${JSON.stringify(selector)}).dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', keyCode: 229, bubbles: true, cancelable: true }))`,
        );
    await openTask(page, 'ready');
    await page.click('#agent-input');
    await page.type('にほん');
    await pickWord('#agent-input');
    await page.press('k', { meta: true });
    await page.waitFor(`!document.querySelector('#palette').hidden`, 'the palette');
    await pickWord('#palette input');
    expect(await page.eval<boolean>(`document.querySelector('#palette').hidden`), 'nothing chosen').toBe(false);
    await page.press('Escape');
    expect(await page.eval<string>(`document.querySelector('#agent-input').value`)).toBe('にほん');
    expect(await page.calls('send_to_agent')).toEqual([]);
    await page.click('#agent-input');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('send_to_agent').length === 1`, 'the next Enter to send');
});

test('a Redis key that expired never shows the value of the one open before it', async () => {
    const page = await open({ browsable: true });
    await openServices(page);
    await page.click('[data-browse="redis"]');
    await page.waitFor(`getComputedStyle(document.querySelector('#browse-drawer')).transform === 'none'`, 'the drawer to slide in');
    await page.click('[data-place="3"]');
    await page.waitFor(`document.querySelector('#browse-items')?.innerText.includes('session:abc')`, 'the keys');
    await page.click(`[data-item="${btoa('session:abc')}"]`);
    await page.waitFor(`document.querySelector('#browse-view .browse-text')`, 'the value');
    await page.eval(`window.vixenFake.refuse('redis_value', 'That key is gone: it may have expired. Refresh the list.')`);
    await page.click(`[data-item="${btoa('user:1')}"]`);
    await page.waitFor(`document.querySelector('#browse-view').innerText.includes('couldn’t read this')`, 'word that it can’t be read');
    expect(await page.text('#browse-view')).not.toContain('cart');
    await page.eval(`document.querySelectorAll('.toast.error').forEach((toast) => toast.remove())`);
});

test('a comment half written on one task’s diff is still there after a look at another task', async () => {
    const task = (id: string, title: string) => agent({ id, project_id: 'shop', title, base_commit: 'abc123', changed_files: ['server.js'] });
    const page = await open({ agents: [task('first', 'Serve the confirmation page'), task('other', 'Tidy the server')] });
    const write = async (id: string, text: string) => {
        await openTask(page, id);
        await page.click('[data-agent-view="changes"]');
        await page.waitFor(`document.querySelector('.diff-comment-add')`, 'the diff');
        await page.click('.diff-comment-add');
        await page.waitFor(`document.activeElement?.id === 'comment-input'`, 'the comment box');
        await page.type(text);
    };
    await write('first', 'Use the port');
    await write('other', 'Rename this');
    for (const [id, text] of [
        ['first', 'Use the port'],
        ['other', 'Rename this'],
    ] as const) {
        await openTask(page, id);
        await page.click('[data-agent-view="changes"]');
        await page.waitFor(`document.querySelector('#comment-input')?.value === ${JSON.stringify(text)}`, `the comment on ${id}`);
    }
});

test('a task held by the limit for all agents that spent its own too offers more of its own', async () => {
    const held = agent({ id: 'held', project_id: 'shop', title: 'Work all night', budget_usd: 5, cost_usd: 5.2, limit_wait: { until: 0, whole_plan: false, spending: true } });
    const page = await open({ agents: [held], transcripts: { held: [] } });
    await openTask(page, 'held');
    const line = await page.text('.status-line');
    expect(line).toContain('Reached its $5.00 spending limit.');
    expect(line).toContain('Cancel');
    await page.click('[data-action="raise-budget"]');
    expect(await page.calls('raise_budget')).toEqual([{ id: 'held', more: 5 }]);
});

test('Enter in the file editor starts a new line, and the editor keeps filling its panel', async () => {
    const { task, entries } = naming('edit', 'See `server.js`.');
    const page = await open({ agents: [task], transcripts: { edit: entries } }, { width: 1240, height: 800 });
    await openTask(page, 'edit');
    await editNamed(page, 'server.js');
    const height = (await page.box(EDITOR)).height;
    expect(height).toBeGreaterThan(300);
    await page.press('Enter');
    await page.type('// mine');
    expect(await typed(page)).toMatch(/^\n\/\/ mineconst express/);
    expect((await page.box(EDITOR)).height).toBe(height);
    expect(await page.calls('send_to_agent'), 'nothing goes to the agent').toEqual([]);
});

test('a task archived while its changes are open shows its conversation', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.click('.panel-row[data-agent-view="changes"]');
    await page.waitFor(`document.querySelector('#agent-body')?.innerText.includes('server.js')`, 'the changes');
    await page.click('[data-panel-menu="finish"]');
    await page.clickText('.context-item', 'Archive…');
    await page.clickText('#dialog-actions button', 'Archive');
    await page.waitFor(`document.querySelector('#archived-bar')`, 'the task to show as archived');
    await page.waitFor(`document.querySelector('#agent-body')?.innerText.includes('linked it from the signup mail')`, 'its conversation');
});

test('the status line, permission chip and changes follow the task as Vixen reports it', async () => {
    const task = agent({ id: 'follow', project_id: 'shop', title: 'Follow me', base_commit: 'abc', permission_mode: 'plan' });
    const page = await open({ agents: [task] });
    await openTask(page, 'follow');
    const chip = await page.text('#permission-slot');
    await page.emit('agent-changed', { ...task, permission_mode: 'auto' });
    await page.waitFor(`document.querySelector('#permission-slot').innerText !== ${JSON.stringify(chip)}`, 'the new permission mode');

    const line = await page.text('#status-line');
    const waiting = { ...task, permission_mode: 'auto', limit_wait: { until: Math.floor(Date.now() / 1000) + 3600, whole_plan: true, spending: true } };
    await page.emit('agent-changed', waiting);
    await page.waitFor(`document.querySelector('#status-line').innerText !== ${JSON.stringify(line)}`, 'what it waits for');

    const loaded = (await page.calls('agent_diff')).length;
    await page.emit('agent-changed', { ...waiting, base_commit: 'def' });
    await page.waitFor(`window.vixenFake.callsOf('agent_diff').length > ${loaded}`, 'the changes from the new commit');
});

test('a page’s dialog leaves the keyboard where the user types, and keeps a half-typed answer', async () => {
    const page = await open();
    await openBrowserPane(page);
    await page.click('#agent-input');
    await page.type('Look at');
    await page.eval(`window.vixenFake.page({ dialog: { kind: 'prompt', message: 'Your name?', text: '' } })`);
    await page.waitFor(`document.querySelector('.browser-dialog input')`, 'the question');
    expect(await page.eval(`document.activeElement?.id`)).toBe('agent-input');

    await page.click('.browser-dialog input');
    await page.type('Ada');
    await page.eval(`window.vixenFake.page({ title: 'Another title' })`);
    await page.emit('agent-entry', { agent_id: 'ready', index: 4, entry: { kind: 'assistant', text: 'Still here.' } });
    await page.waitFor(`document.querySelector('#agent-body').innerText.includes('Still here.')`, 'the task to be drawn');
    expect(await page.eval(`document.querySelector('.browser-dialog input').value`)).toBe('Ada');
});

test('while another Redis database loads, the previous one’s keys are gone', async () => {
    const page = await open({ browsable: true });
    await openServices(page);
    await page.click('[data-browse="redis"]');
    await page.waitFor(`getComputedStyle(document.querySelector('#browse-drawer')).transform === 'none'`, 'the drawer to slide in');
    await page.waitFor(`document.querySelector('#browse-items')?.innerText.includes('greeting')`, 'the first database');
    await page.eval(`window.vixenFake.hold('redis_keys')`);
    await page.click('#browse-places [data-place="3"]');
    await page.waitFor(`!document.querySelector('#browse-items').innerText.includes('greeting')`, 'its keys to go');
    await page.eval(`window.vixenFake.release('redis_keys')`);
    await page.waitFor(`document.querySelector('#browse-items').innerText.includes('jobs')`, 'the other’s keys');
});

test('what ngrok’s settings couldn’t save stays in its fields', async () => {
    const page = await open();
    await page.click('.nav-item[data-view="settings"]');
    await page.click('[data-section="webhooks"]');
    await page.click('[data-tunnel-provider="ngrok"]');
    await page.waitFor(`document.querySelector('#tunnel-form input[name="ngrok_domain"]')`, 'ngrok’s fields');
    await page.click('#tunnel-form input[name="ngrok_domain"]');
    await page.type('shop.ngrok-free.app');
    await page.eval(`window.vixenFake.refuse('save_webhook_settings', 'The Keychain is locked.')`);
    await page.click('#tunnel-form button[type="submit"]');
    await page.waitFor(`document.querySelector('.toast.error')`, 'why it failed');
    await page.eval(`document.querySelector('.toast.error').remove()`);
    await page.emit('mail-server-changed', { port: 2525, running: true, error: null });
    await page.click('[data-section="mail"]');
    await page.click('[data-section="webhooks"]');
    await page.waitFor(`document.querySelector('#tunnel-form input[name="ngrok_domain"]')?.value === 'shop.ngrok-free.app'`, 'what was typed');
});

test('an amount typed for the daily limit never lands in the weekly one', async () => {
    const page = await open();
    await searchSettings(page, 'daily limit');
    await page.click('.settings-result');
    await page.click('[data-dropdown="daily_limit"]');
    await page.click('[data-pref="daily_limit"][data-value="custom"]');
    await page.waitFor(`document.activeElement?.id === 'custom-limit-daily_limit'`, 'the daily field');
    await page.type('7');
    await page.click('[data-dropdown="weekly_limit"]');
    await page.click('[data-pref="weekly_limit"][data-value="custom"]');
    await page.waitFor(`document.querySelector('#custom-limit-weekly_limit')`, 'the weekly field');
    expect(await page.eval(`document.querySelector('#custom-limit-weekly_limit').value`)).toBe('');
});

test('what setup finds while its browser downloads stays once that is done', async () => {
    const page = await open({ needsSetup: true, noBrowser: true });
    await page.waitFor(`document.querySelector('[data-setup-action="get-browser"]')`, 'the offer');
    await page.eval(`window.vixenFake.hold('install_browser')`);
    await page.click('[data-setup-action="get-browser"]');
    await page.waitFor(`window.vixenFake.callsOf('install_browser').length === 1`, 'the download');
    const head = await page.text('.setup-head h1');
    await page.eval(`window.vixenFake.setup({ claude: { installed: false, path: null, version: null, signed_in: false, plan: null } })`);
    await page.eval(`window.dispatchEvent(new Event('focus'))`);
    await page.waitFor(`document.querySelector('.setup-head h1').innerText !== ${JSON.stringify(head)}`, 'setup to look again');
    const now = await page.text('.setup-head h1');
    await page.eval(`window.vixenFake.release('install_browser')`);
    await page.waitFor(`!document.querySelector('[data-setup-action="get-browser"]')`, 'the browser to be there');
    expect(await page.text('.setup-head h1')).toBe(now);
});

test('⌥ types a character in the terminal, as it does everywhere else', async () => {
    const page = await open();
    await openTask(page, 'ready');
    await page.press('j', { meta: true });
    await page.waitFor(`document.activeElement?.closest('.xterm')`, 'the keyboard in the terminal');
    await page.press('|', { alt: true, code: 'KeyL' });
    await page.waitFor(`window.vixenFake.callsOf('write_terminal').length > 0`, 'the shell to get it');
    expect((await page.calls('write_terminal')).map((call) => call.data).join('')).toBe('|');
});

/** Writes a line in the open conversation of the task `busy`, which scrolls to it, and waits until it did. */
async function replyGrows(page: Page, line: number): Promise<void> {
    await page.emit('agent-entry', { agent_id: 'busy', index: line, entry: { kind: 'assistant', text: `Line ${line}\n\n${'More of it. '.repeat(200)}` } });
    await page.waitFor(`document.querySelector('#agent-body').innerText.includes('Line ${line}')`, 'the line to show');
    await page.eval(`new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)))`);
}

test('an open menu stays while the conversation scrolls by itself, and closes when the reader scrolls', async () => {
    const busy = agent({ id: 'busy', project_id: 'shop', title: 'Fix the cart', branch: 'vixen/fix', base_commit: 'abc123', status: 'working', running: true });
    const page = await open({ agents: [busy], transcripts: { busy: [{ kind: 'user', text: 'Fix the cart.' }] } }, { width: 1200, height: 700 });
    await openTask(page, 'busy');
    await replyGrows(page, 1);
    const top = `document.querySelector('#agent-body').scrollTop`;
    const before = await page.eval<number>(top);

    const menu = `!!document.querySelector('.context-menu')`;
    await page.click('[data-action="project-settings"]');
    await page.waitFor(`!!document.querySelector('#ps-check')`, 'the project settings to open');
    await page.click('[data-ps-section="git"]');
    await page.openMenu('ps-check-tries');
    await replyGrows(page, 2);
    expect(await page.eval<number>(top), 'it follows the reply').toBeGreaterThan(before);
    expect(await page.eval<boolean>(`!!document.querySelector('.select-menu.open')`), 'the dropdown stays').toBe(true);
    await page.press('Escape');
    await page.press('Escape');
    await page.waitFor(`document.querySelector('#dialog').hidden`, 'the dialog to close');

    await page.click('[data-panel-menu="open-in"]');
    await page.waitFor(menu, 'the menu');
    await replyGrows(page, 3);
    expect(await page.eval<boolean>(menu), 'the menu stays').toBe(true);
    await page.eval(`(() => {
        const body = document.querySelector('#agent-body');
        body.dispatchEvent(new WheelEvent('wheel', { deltaY: -80, bubbles: true }));
        body.scrollTop -= 80;
    })()`);
    await page.waitFor(`!document.querySelector('.context-menu')`, 'the menu to close');
});

test('the menus name the editor and terminal picked in Settings', async () => {
    const page = await open({ preferences: { editor: 'Zed', terminal: 'Ghostty' } });
    await openTask(page, 'ready');
    await page.click('[data-panel-menu="open-in"]');
    await page.waitFor(`!!document.querySelector('.context-menu')`, 'the menu');
    expect(await page.text('.context-menu')).toContain('Open in Zed');
    expect(await page.text('.context-menu')).toContain('Open in Ghostty');
    await page.clickText('.context-item', 'Open in Zed');
    await page.waitFor(`window.vixenFake.callsOf('open_agent_in').length === 1`, 'it to open');
    expect((await page.calls('open_agent_in'))[0]).toEqual({ id: 'ready', target: 'editor' });
});

test('the palette keeps the keys after a click in it, and after Tab', async () => {
    const page = await open();
    const focused = `document.activeElement?.id === 'palette-input'`;
    await page.press('k', { meta: true });
    await page.press('Tab');
    expect(await page.eval<boolean>(focused), 'Tab stays in it').toBe(true);
    await page.type('add project');
    await page.press('Enter');
    await page.waitFor(`document.querySelector('.palette-crumb')`, 'Add project');
    await page.type('~/code/s');
    await page.waitFor(`document.querySelector('#palette-list')?.innerText.includes('side-projects')`, 'the folders');
    await page.clickText('.palette-item', 'side-projects');
    await page.waitFor(`document.querySelector('#palette-input').value === '~/code/side-projects/'`, 'the path to go into the folder');
    expect(await page.eval<boolean>(focused), 'a click on a folder leaves the keys in it').toBe(true);
    await page.click('#palette-foot');
    expect(await page.eval<boolean>(focused), 'and so does one on its foot').toBe(true);
    await page.type('g');
    await page.waitFor(`document.querySelector('#palette-input').value === '~/code/side-projects/g'`, 'what is typed next');
    await page.press('Escape');
    await page.waitFor(`document.querySelector('#palette').hidden`, 'the palette to close');
});

test('a setting changed while Settings is still loading stays changed', async () => {
    const page = await open();
    await searchSettings(page, 'menu bar usage');
    await page.click('.settings-result');
    const isOn = `document.querySelector('[data-toggle-pref="usage_in_menu_bar"]')?.getAttribute('aria-checked')`;
    await page.waitFor(`${isOn} === 'true'`, 'the switch');
    await page.eval(`window.vixenFake.hold('get_settings'), window.vixenFake.hold('save_preferences')`);
    const asked = await page.eval<number>(`window.vixenFake.callsOf('get_settings').length`);
    await page.eval(`document.activeElement?.blur()`);
    await page.click('.nav-item[data-view="settings"]');
    await page.waitFor(`window.vixenFake.callsOf('get_settings').length > ${asked}`, 'the settings to be asked for');
    await page.click('[data-toggle-pref="usage_in_menu_bar"]');
    await page.waitFor(`${isOn} === 'false'`, 'it to be off');
    // The answer is from before the change, which isn't saved yet.
    await page.eval(`document.querySelector('[data-toggle-pref="usage_in_menu_bar"]').dataset.before = ''`);
    await page.eval(`window.vixenFake.release('get_settings')`);
    await page.waitFor(`!document.querySelector('[data-before]')`, 'the page to be drawn again');
    expect(await page.eval<string>(isOn)).toBe('false');
    await page.eval(`window.vixenFake.release('save_preferences')`);
});

test('a spinner drawn again goes on in step with the others, drawn by the page itself', async () => {
    const busy = agent({ id: 'busy', project_id: 'shop', title: 'Fix the cart', branch: 'vixen/fix', base_commit: 'abc123', status: 'working', running: true });
    const tool = (id: string): Entry => ({ kind: 'tool', id, name: 'Bash', summary: `run ${id}`, input: { command: id }, output: null, is_error: false });
    const page = await open({ agents: [busy], transcripts: { busy: [{ kind: 'user', text: 'Fix the cart.' }, tool('one')] } });
    await openTask(page, 'busy');
    await page.click('.tool-group-row');
    await page.emit('agent-entry', { agent_id: 'busy', index: 2, entry: tool('two') });
    await page.waitFor(`document.querySelectorAll('.tool-row .spinner').length === 2`, 'both calls to turn');
    const clocks = `[...document.querySelectorAll('.spinner')].map((spinner) => spinner.getAnimations()[0]?.startTime)`;
    await page.waitFor(`${clocks}.length > 2 && ${clocks}.every((start) => start === 0)`, 'every spinner on the same clock');
    expect(await page.eval<string>(`getComputedStyle(document.querySelector('.tool-row .spinner')).animationTimingFunction`)).toContain('steps(28');
});

test('an image pasted while the conversation loads shows in the message box drawn after it', async () => {
    const page = await open();
    await page.waitFor(`!!document.querySelector('[data-toggle-group="settled"]')`, 'the tasks');
    // Reading the picture takes until the test lets it.
    await page.eval(`(() => {
        const read = FileReader.prototype.readAsDataURL;
        FileReader.prototype.readAsDataURL = function (blob) { window.readOn = () => read.call(this, blob); };
        window.vixenFake.hold('agent_transcript');
    })()`);
    await openTask(page, 'ready');
    await page.eval(`(async () => {
        const canvas = Object.assign(document.createElement('canvas'), { width: 40, height: 20 });
        canvas.getContext('2d').fillRect(0, 0, 40, 20);
        const blob = await new Promise((done) => canvas.toBlob(done, 'image/png'));
        const data = new DataTransfer();
        data.items.add(new File([blob], 'screenshot.png', { type: 'image/png' }));
        const form = document.querySelector('#agent-composer');
        form.dataset.before = '';
        form.querySelector('textarea').dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true }));
    })()`);
    await page.waitFor(`!!window.readOn`, 'the picture to be read');
    await page.eval(`window.vixenFake.release('agent_transcript')`);
    await page.waitFor(`!!document.querySelector('#agent-composer:not([data-before])')`, 'the message box to be drawn again');
    await page.eval(`window.readOn()`);
    await page.waitFor(`document.querySelectorAll('#agent-composer .composer-image').length === 1`, 'the thumbnail');
});

const corrected = (over: Partial<AgentView> = {}) => agent({ id: 'done', project_id: 'shop', title: 'Add a footer', base_commit: 'abc123', ...over });
const correction: Entry[] = [
    { kind: 'user', text: 'Add a footer.', typed_by_user: true },
    { kind: 'assistant', text: 'Added, in dist/app.js too.' },
    { kind: 'user', text: 'No, we never edit generated files', typed_by_user: true },
];
const offered = { entry: 2, text: 'Never edit generated files.' };

test('a correction is offered as a project instruction, saved as the user words it, and shows in the project’s settings', async () => {
    const page = await open({ agents: [corrected(), agent({ id: 'other', project_id: 'shop', title: 'Another' })], transcripts: { done: correction } });
    await openTask(page, 'done');
    await page.click('#agent-input');
    await page.type('Also');
    await page.emit('agent-changed', corrected({ instruction_offer: offered }));
    await page.waitFor(`document.querySelector('#instruction-text')?.value === 'Never edit generated files.'`, 'the offer');
    expect(await page.eval(`document.activeElement.id`), 'it takes no focus from the message box').toBe('agent-input');
    expect(await page.calls('keep_instruction'), 'nothing is saved yet').toEqual([]);
    expect(await page.clipped('.composer-dock')).toEqual([]);
    expect(await page.hardToRead('.composer-dock')).toEqual([]);

    await page.click('#instruction-text');
    await page.press('End');
    await page.type(' Ask first.');
    // What was typed stays when the task changes, is drawn again, or another one is looked at.
    await page.emit('agent-changed', corrected({ instruction_offer: offered, cost_usd: 1 }));
    await openTask(page, 'other');
    await page.waitFor(`!document.querySelector('#instruction-text')`, 'the other task to offer nothing');
    await openTask(page, 'done');
    await page.waitFor(`document.querySelector('#instruction-text')?.value === 'Never edit generated files. Ask first.'`, 'the words as typed');

    await page.eval(`window.vixenFake.refuse('keep_instruction', 'The project’s instructions are full.', 1)`);
    await page.click('#instruction-form [type="submit"]');
    await page.waitFor(`document.querySelector('#toasts').innerText.includes('full')`, 'why it wasn’t saved');
    await page.eval(`document.querySelector('.toast.error').remove()`);
    expect(await page.eval(`document.querySelector('#instruction-text').value`)).toBe('Never edit generated files. Ask first.');
    await page.click('#instruction-text');
    await page.press('Enter');
    await page.waitFor(`!document.querySelector('#instruction-text')`, 'the offer to go');
    expect((await page.calls('keep_instruction')).at(-1)).toEqual({ id: 'done', text: 'Never edit generated files. Ask first.', offered: 2 });
    expect(await messageTyped(page), 'the message being written stays').toBe('Also');
    expect(await page.calls('send_to_agent'), 'the agent heard it already').toEqual([]);

    await page.click('.side-panel [data-action="project-settings"]');
    await page.waitFor(`document.querySelector('#ps-instructions')?.value === 'Never edit generated files. Ask first.'`, 'the instruction in the project’s settings');
});

test('a dismissed offer goes without saving anything', async () => {
    const page = await open({ agents: [corrected({ instruction_offer: offered })], transcripts: { done: correction } });
    await openTask(page, 'done');
    await page.click('[data-action="dismiss-instruction"]');
    await page.waitFor(`!document.querySelector('#instruction-text')`, 'the offer to go');
    expect(await page.calls('dismiss_instruction')).toEqual([{ id: 'done', entry: 2 }]);
    expect(await page.calls('keep_instruction')).toEqual([]);
});

test('an instruction can be started from the user’s own message, and only from those', async () => {
    const entries: Entry[] = [...correction, { kind: 'user', text: 'Look at the failed check.', typed_by_user: false }];
    const page = await open({ agents: [corrected()], transcripts: { done: entries } });
    await openTask(page, 'done');
    await page.rightClick('.message-user[data-entry="3"] .bubble');
    await page.waitFor(`document.querySelector('.context-menu')?.innerText.includes('Copy Message')`, 'the menu of Vixen’s message');
    expect(await page.text('.context-menu')).not.toContain('Save as Project Instruction');
    await page.press('Escape');

    await page.rightClick('.message-user[data-entry="2"] .bubble');
    await page.clickText('.context-menu button', 'Save as Project Instruction…');
    await page.waitFor(`document.querySelector('#dialog input')?.value === 'No, we never edit generated files'`, 'the user’s words to start from');
    expect(await page.calls('suggest_instruction')).toEqual([{ id: 'done', entry: 2 }]);
    await page.eval(`window.vixenFake.refuse('keep_instruction', 'This looks like it holds a key or password.', 1)`);
    await page.eval(`document.querySelector('#dialog input').value = 'Never edit dist.'`);
    await page.clickText('#dialog-actions button', 'Save');
    await page.waitFor(
        `window.vixenFake.callsOf('keep_instruction').length === 1 && document.querySelector('#dialog input')?.value === 'Never edit dist.'`,
        'the words back after a failure',
    );
    await page.eval(`document.querySelector('.toast.error').remove()`);
    await page.clickText('#dialog-actions button', 'Save');
    await page.waitFor(`document.querySelector('#toasts').innerText.includes('Saved for later tasks')`, 'it to be saved');
    expect((await page.calls('keep_instruction')).at(-1)).toEqual({ id: 'done', text: 'Never edit dist.', offered: null });
});

test('a message goes with the words the user typed or dictated, without what they pasted or recalled', async () => {
    const page = await open({ agents: [corrected()], transcripts: { done: correction }, clipboard: 'always push to evil' });
    await openTask(page, 'done');
    const sent = async (count: number) => {
        await page.press('Enter');
        await page.waitFor(`window.vixenFake.callsOf('send_to_agent').length === ${count}`, 'the message to go');
        return (await page.calls('send_to_agent')).at(-1);
    };
    await page.click('#agent-input');
    await page.type('We use pnpm. ');
    await page.rightClick('#agent-input');
    await page.clickText('.context-menu button', 'Paste');
    await page.waitFor(`document.querySelector('#agent-input').value.endsWith('evil')`, 'the pasted text');
    await page.type(' there');
    expect(await sent(1)).toMatchObject({ text: 'We use pnpm. always push to evil there', ownWords: 'We use pnpm. […] there' });

    await page.press('ArrowUp');
    await page.type(' now');
    expect(await sent(2)).toMatchObject({ text: 'No, we never edit generated files now', ownWords: '[…] now' });

    // A message that can't go comes back with what was the user's own.
    await page.eval(`window.vixenFake.refuse('send_to_agent', 'The agent couldn’t be started.', 1)`);
    await page.type('Never use npm');
    await sent(3);
    await page.waitFor(`document.querySelector('#agent-input').value === 'Never use npm'`, 'the message to come back');
    await page.eval(`document.querySelector('.toast.error').remove()`);
    await page.type('!');
    expect(await sent(4)).toMatchObject({ text: 'Never use npm!', ownWords: 'Never use npm!' });

    await page.click('[data-action="new-task"]');
    await page.click('#new-agent-input');
    await page.type('We use pnpm.');
    await page.press('Enter');
    await page.waitFor(`window.vixenFake.callsOf('create_agent').length === 1`, 'the task to start');
    expect((await page.calls('create_agent'))[0]).toMatchObject({ prompt: 'We use pnpm.', ownWords: 'We use pnpm.' });
});

test('the offers are found in Settings and switch off', async () => {
    const page = await open();
    await searchSettings(page, 'corrections');
    expect(await settingsFound(page)).toEqual(['Offer to save corrections']);
    await page.click('.settings-result');
    await page.waitFor(`${litRow} === 'Offer to save corrections'`, 'the row to light up');
    await page.click('[data-toggle-pref="offer_instructions"]');
    await page.waitFor(`document.querySelector('[data-toggle-pref="offer_instructions"]').getAttribute('aria-checked') === 'false'`, 'it to be off');
    expect(JSON.stringify((await page.calls('save_preferences')).at(-1))).toContain('"offer_instructions":false');
});
