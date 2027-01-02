// What the UI end-to-end tests put in Rust's place: `window.__TAURI__`, answering each
// command from a scenario of agents, mail and services, and recording every call. The
// tests drive it from outside through `window.vixenFake`. Loaded before main.ts.

import type { AgentFile } from '../rust/AgentFile.ts';
import type { FileSave } from '../rust/FileSave.ts';
import type { ClaudeAccount } from '../rust/ClaudeAccount.ts';
import type { ClaudeSignIn } from '../rust/ClaudeSignIn.ts';
import type { AgentView } from '../rust/AgentView.ts';
import type { ArchivedTask } from '../rust/ArchivedTask.ts';
import type { Branches } from '../rust/Branches.ts';
import type { BrowserStatus } from '../rust/BrowserStatus.ts';
import type { BrowserView } from '../rust/BrowserView.ts';
import type { PickedElement } from '../rust/PickedElement.ts';
import type { ClientStatus } from '../rust/ClientStatus.ts';
import type { CliView } from '../rust/CliView.ts';
import type { Entry } from '../rust/Entry.ts';
import type { AgentDiff } from '../rust/AgentDiff.ts';
import type { FileDiff } from '../rust/FileDiff.ts';
import type { FoundProject } from '../rust/FoundProject.ts';
import type { LanguagesView } from '../rust/LanguagesView.ts';
import type { LanguageJob } from '../rust/LanguageJob.ts';
import type { PhpSettings } from '../rust/PhpSettings.ts';
import type { PhpView } from '../rust/PhpView.ts';
import type { ProjectLanguage } from '../rust/ProjectLanguage.ts';
import type { Kind } from '../rust/Kind.ts';
import type { LocalHttpsStatus } from '../rust/LocalHttpsStatus.ts';
import type { MailDetail } from '../rust/MailDetail.ts';
import type { MailSummary } from '../rust/MailSummary.ts';
import type { Preferences } from '../rust/Preferences.ts';
import type { Project } from '../rust/Project.ts';
import type { Provider } from '../rust/Provider.ts';
import type { ScheduleInput } from '../rust/ScheduleInput.ts';
import type { ScheduleView } from '../rust/ScheduleView.ts';
import type { TriggerInput } from '../rust/TriggerInput.ts';
import type { TriggerView } from '../rust/TriggerView.ts';
import type { ServiceView } from '../rust/ServiceView.ts';
import type { StartSnapshots } from '../rust/StartSnapshots.ts';
import type { SettingsView } from '../rust/SettingsView.ts';
import type { CodingToolView } from '../rust/CodingToolView.ts';
import type { SetupView } from '../rust/SetupView.ts';
import type { UpdateStatus } from '../rust/UpdateStatus.ts';
import type { Usage } from '../rust/Usage.ts';
import type { TaskSize } from '../rust/TaskSize.ts';
import type { Spending } from '../rust/Spending.ts';
import type { ActionOutput } from '../rust/ActionOutput.ts';
import type { ActionRun } from '../rust/ActionRun.ts';
import type { BranchState } from '../rust/BranchState.ts';
import type { ProjectApp } from '../rust/ProjectApp.ts';
import type { RequestDetail } from '../rust/RequestDetail.ts';
import type { RequestSummary } from '../rust/RequestSummary.ts';
import type { WebhookDetail } from '../rust/WebhookDetail.ts';
import type { WebhookStatus } from '../rust/WebhookStatus.ts';
import type { WebhookSummary } from '../rust/WebhookSummary.ts';
import { agent, branch, fileDiff, language, languageVersion, project, provider } from '../tests/fixtures.ts';

type Handler = (event: { payload: unknown }) => void;
type Call = { command: string; args: Record<string, unknown> };

/** What a test can change about the world the UI starts in. */
export type Scenario = {
    agents?: AgentView[];
    /** Tasks in the archive. */
    archived?: ArchivedTask[];
    /** How many older mails and webhooks were caught, besides the first ones. */
    caught?: { mails: number; webhooks: number };
    /** How the app in the shop's own checkout stands. */
    app?: Partial<ProjectApp>;
    /** The tasks' apps answered a few requests, which Vixen recorded. */
    requests?: boolean;
    /** Where the tasks' branches stand, by task; two files to commit by default. */
    branches?: Record<string, BranchState>;
    /** Why Vixen keeps old archived tasks when it cleans up by itself, by id. */
    keeps?: Record<string, string>;
    transcripts?: Record<string, Entry[]>;
    /** What a project's tasks can start with; without it the project has no local database. */
    startSnapshots?: StartSnapshots;
    /** The files marked as viewed before Vixen opened: by task, their fingerprints by path. */
    viewed?: Record<string, Record<string, string>>;
    usage?: Usage | null;
    /** Claude accounts besides the default one. */
    accounts?: ClaudeAccount[];
    /** How each account is signed in; by default the default one is. */
    signIns?: ClaudeSignIn[];
    /** What Settings › Storage measures each task to take. */
    sizes?: TaskSize[];
    /** What agents spent in the last seven days. */
    spending?: Spending;
    /** Commands that fail from the start, with the message Rust gives. */
    refuses?: Record<string, string>;
    /** What Paste in a field's menu puts in. */
    clipboard?: string;
    /** What Continue all says about tasks that couldn't go on. */
    cantContinue?: string;
    /** The caught mail's HTML, instead of the welcome mail's. */
    mailHtml?: string;
    /** MySQL holds the databases shop and blog, and PostgreSQL runs too, holding analytics. */
    databases?: boolean;
    /** S3 storage runs beside the other services. */
    storage?: boolean;
    /** The languages on this pretend Mac; some of each by default. */
    languages?: LanguagesView;
    /** Redis is installed and running, and so is MongoDB, both with data to browse. */
    browsable?: boolean;
    preferences?: Partial<Preferences>;
    /** What Settings holds besides the preferences, such as saved keys’ hints. */
    settings?: Partial<SettingsView>;
    /** What the phone's service answers a test with: null is that it arrived. */
    phoneRefuses?: string | null;
    /** Projects besides the shop, which the scenario's tasks are in. */
    projects?: Project[];
    /** No project is listed after the others, as Vixen lists it. */
    scratch?: boolean;
    /** What the dialog that names a new project answers; null is Cancel. */
    newProjectPath?: string | null;
    /** The providers set up in Settings, and what Vixen knows of their kinds. */
    providers?: Provider[];
    kinds?: Kind[];
    /** The coding CLIs besides Claude Code that the login shell found, or didn't. */
    clis?: CliView[];
    /** A new Vixen: the setup page opens on its own. */
    needsSetup?: boolean;
    /** What the setup page finds on this pretend Mac. */
    setup?: Partial<SetupView>;
    /** The projects Claude Code has worked in. */
    found?: FoundProject[];
    /** What Vixen knows of its own updates when it opens. */
    update?: Partial<UpdateStatus>;
    /** The newer version Check Now finds; none by default. */
    updateFound?: string;
    /** Tasks that start on their own. */
    schedules?: ScheduleView[];
    /** Tasks that start when something happens. */
    triggers?: TriggerView[];
    /** No projects at all, not even shop. */
    noProjects?: boolean;
    /** Why the code map can't be drawn; drawn by default. */
    codeGraphError?: string;
    /** Vixen's browser isn't downloaded yet. */
    noBrowser?: boolean;
    /** Vixen began recording spending this many days ago, with none of it by task; from before any range by default. */
    recordedDays?: number;
    /** The usage history has as many tasks as Vixen lists, and several projects. */
    busyHistory?: boolean;
};

const now = Math.floor(Date.now() / 1000);

const shop: Project = project({ id: 'shop', name: 'shop', path: '/Users/me/shop' });

const ready = agent({
    id: 'ready',
    project_id: 'shop',
    title: 'Add a confirmation page after signing up',
    branch: 'vixen/add-a-confirmation-page-after-signing-up',
    worktree: '/Users/me/.vixen/worktrees/shop/add-a-confirmation-page-after-signing-up',
    base_commit: 'abc123',
    cost_usd: 0.42,
    context: { used: 63_000, limit: 150_000 },
    code_map_saved: { tokens: 120_000, cost_usd: 0.48 },
    env: {
        port: 8101,
        database: { connection: 'mysql', port: 3306, name: 'shop_add_a_confirmation_page' },
        redis_db: null,
        mail_user: 'agent-add-a-confirmation-page',
        changed: [['APP_URL', 'http://127.0.0.1:8101']],
    },
    app_url: 'http://127.0.0.1:8101',
    changed_files: ['server.js', 'views/confirm.html'],
});

const looking = agent({
    id: 'looking',
    project_id: 'shop',
    title: 'Explain how checkout works',
    branch: 'vixen/explain-how-checkout-works',
    worktree: '/Users/me/.vixen/worktrees/shop/explain-how-checkout-works',
    base_commit: '',
    looking: true,
});

/** A picture of a page for the Before and after view: the after is taller, with a green button. */
function comparePicture(after: boolean): string {
    const [height, button, corner] = after ? [1000, '#15913f', 24] : [800, '#b91c1c', 0];
    const rows = [0, 1, 2].map((row) => `<rect x="80" y="${200 + row * 90}" width="700" height="60" rx="${corner / 3}" fill="#e5e5ec"/>`).join('');
    const page = `<rect width="1280" height="${height}" fill="#fff"/><rect width="1280" height="72" fill="${after ? '#1c1c22' : '#d8d8e0'}"/><text x="80" y="150" font-family="sans-serif" font-size="40">Checkout</text>${rows}<rect x="80" y="500" width="260" height="64" rx="${corner}" fill="${button}"/>`;
    return `data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="1280" height="${height}">${page}</svg>`)}`;
}

const transcripts: Record<string, Entry[]> = {
    ready: [
        {
            kind: 'user',
            text: 'Add a confirmation page after signing up.',
            files: [{ path: '/attachments/ready/signup-flow.pdf', name: 'signup-flow.pdf', size: 248_320 }],
        },
        { kind: 'tool', id: 't1', name: 'Edit', summary: 'server.js', input: { file_path: 'server.js' }, output: 'Edited', is_error: false },
        { kind: 'assistant', text: 'I added a **confirmation page** at `/confirm` and linked it from the signup mail. The route is in `server.js`.' },
        { kind: 'turn_ended', is_error: false, cost_usd: 0.42, tokens: { input: 1200, cache_read: 40000, cache_write: 9000, output: 800 }, duration_ms: 42000 },
    ],
    looking: [
        { kind: 'user', text: 'How does checkout work?' },
        { kind: 'assistant', text: 'Checkout totals the cart in `cart.js` and charges in `server.js`.' },
        { kind: 'turn_ended', is_error: false, cost_usd: 0.03, tokens: { input: 300, cache_read: 9000, cache_write: 2000, output: 120 }, duration_ms: 6000 },
    ],
};

const diff: FileDiff[] = [
    fileDiff({
        path: 'server.js',
        additions: 2,
        deletions: 1,
        hunks: [
            {
                header: '@@ -1,2 +1,3 @@',
                lines: [
                    { kind: 'context', old_number: 1, new_number: 1, text: "const express = require('express');" },
                    { kind: 'removed', old_number: 2, new_number: null, text: 'app.listen(3000);' },
                    { kind: 'added', old_number: null, new_number: 2, text: "app.get('/confirm', confirm);" },
                    { kind: 'added', old_number: null, new_number: 3, text: 'app.listen(process.env.PORT);' },
                ],
            },
        ],
    }),
];

/** The worktrees' files, by path. */
const files: Record<string, string> = {
    'server.js': "const express = require('express');\napp.get('/confirm', confirm);\napp.listen(process.env.PORT);\n",
    'src/cart.js': Array.from({ length: 200 }, (_, index) => `// line ${index + 1}`).join('\n'),
};

const mails: MailSummary[] = [
    {
        id: 'm1',
        from: 'Shop <hello@shop.test>',
        to: ['ada@example.com'],
        envelope_to: ['ada@example.com'],
        subject: 'Confirm your email address',
        preview: 'Welcome to the shop! Confirm your address to start ordering.',
        received_at: new Date(Date.now() - 120_000).toISOString(),
        size: 2048,
        has_attachments: false,
        read: false,
        smtp_user: 'agent-add-a-confirmation-page',
        inbox: 'shop',
    },
];

const mailDetail: MailDetail = {
    summary: mails[0],
    cc: [],
    html: '<style>.welcome{color:rgb(20,20,20)}@media (prefers-color-scheme: dark){.welcome{color:rgb(200,200,200)}}</style><p class="welcome">Welcome to the shop!</p><p><a href="http://127.0.0.1:8101/confirm?token=abc">Confirm your address</a></p>',
    text: 'Welcome to the shop!\nConfirm: http://127.0.0.1:8101/confirm?token=abc',
    headers: [
        ['From', 'Shop <hello@shop.test>'],
        ['Subject', 'Confirm your email address'],
    ],
    attachments: [],
    source: 'From: Shop <hello@shop.test>\r\nSubject: Confirm your email address\r\n\r\nWelcome to the shop!',
    links: ['http://127.0.0.1:8101/confirm?token=abc'],
    issues: [],
};

const webhooks: WebhookSummary[] = [
    {
        id: 'w1',
        received_at: new Date(Date.now() - 60_000).toISOString(),
        target: 'agent:ready',
        target_label: 'Add a confirmation page after signing up',
        project: 'shop',
        method: 'POST',
        path: '/webhooks/mollie',
        content_type: 'application/x-www-form-urlencoded',
        size: 16,
        status: 200,
        error: null,
        duration_ms: 48,
        replay_of: null,
    },
    {
        id: 'w0',
        received_at: new Date(Date.now() - 600_000).toISOString(),
        target: 'project:shop',
        target_label: 'shop',
        project: 'shop',
        method: 'POST',
        path: '/stripe/webhook',
        content_type: 'application/json',
        size: 60,
        status: null,
        error: 'Nothing answers at https://shop.test. Start the app, then replay the webhook.',
        duration_ms: 3,
        replay_of: null,
    },
];

const webhookDetail: WebhookDetail = {
    summary: webhooks[0],
    headers: [
        ['content-type', 'application/x-www-form-urlencoded'],
        ['user-agent', 'Mollie HTTP client'],
    ],
    body: 'id=tr_WDqYK6vllg',
    response_headers: [['content-type', 'text/plain']],
    response_body: 'Payment tr_WDqYK6vllg is paid.',
};

const requestSummary = (fields: Partial<RequestSummary>): RequestSummary => ({
    id: 'r1',
    agent_id: 'ready',
    received_at: new Date(Date.now() - 60_000).toISOString(),
    kind: 'request',
    method: 'GET',
    url: '/orders',
    status: 200,
    duration_ms: 182.4,
    failed: false,
    queries: 0,
    most_repeated: 0,
    slow_queries: 0,
    ...fields,
});

/** What the tasks' apps did, newest first: a failed checkout, a page with a query per row, and a plain one. */
const recorded: RequestDetail[] = [
    {
        summary: requestSummary({ id: 'r3', method: 'POST', url: '/checkout', status: 500, duration_ms: 87.4, failed: true, queries: 1 }),
        route: '/checkout (checkout.pay)',
        queries: [{ sql: "insert into orders (email) values ('ann@shop.test')", duration_ms: 1.5, connection: 'mysql' }],
        logs: [
            { level: 'error', message: 'The payment failed', context: '{"order":42}' },
            { level: 'info', message: 'Told the customer', context: '' },
        ],
        jobs: [{ name: 'SendReceipt', queue: 'mails', connection: 'redis', status: 'failed', error: 'Connection refused' }],
        dumps: [{ text: 'array:1 [\n  "total" => 1250\n]', source: 'src/Checkout.php:31' }],
        http: [{ method: 'POST', url: 'https://api.pay.test/v2/payments', status: null, duration_ms: 3000, error: 'Timed out' }],
        left_out: 2,
        repeated: [],
        slow: [],
    },
    {
        summary: requestSummary({ id: 'r2', queries: 5, most_repeated: 4, slow_queries: 1 }),
        route: '/orders (orders.index)',
        queries: [
            { sql: 'select * from orders order by created_at desc', duration_ms: 140, connection: 'mysql' },
            ...[1, 2, 3, 4].map((id) => ({ sql: `select * from users where users.id = ${id} limit 1`, duration_ms: 1.25, connection: 'mysql' })),
        ],
        logs: [],
        jobs: [],
        dumps: [],
        http: [],
        left_out: 0,
        repeated: [{ sql: 'select * from users where users.id = ? limit ?', duration_ms: 5, queries: [1, 2, 3, 4] }],
        slow: [0],
    },
    {
        summary: requestSummary({ id: 'r1', agent_id: 'looking', url: '/about', duration_ms: 4.2 }),
        route: '',
        queries: [],
        logs: [],
        jobs: [],
        dumps: [],
        http: [],
        left_out: 0,
        repeated: [],
        slow: [],
    },
];

/** HTTPS addresses for tasks' apps, off until a test switches them on. */
let localHttps: LocalHttpsStatus = {
    on: false,
    port: 8443,
    state: 'off',
    problem: null,
    trusted: false,
    test_names: false,
    test_problem: null,
    replaces_names: false,
    names_left: false,
};

/** Give tasks' apps the addresses that go with `localHttps`, as Rust does. */
function setLocalHttps(status: LocalHttpsStatus): LocalHttpsStatus {
    localHttps = status;
    emit('local-https-changed', status);
    state.agents = state.agents.map((view) => {
        if (!view.env.port) return view;
        const app_url =
            status.state === 'in_use'
                ? `https://${view.branch.split('/').at(-1)}${status.test_names ? '.test' : `.localhost:${status.port}`}`
                : `http://127.0.0.1:${view.env.port}`;
        return { ...view, app_url, app_needs_restart: view.dev_server && app_url !== view.app_url };
    });
    for (const view of state.agents) emit('agent-changed', view);
    return status;
}

/** The tunnel, off until a test switches it on. */
const tunnel = { on: false, settings: { provider: 'cloudflared', ngrok_domain: '', expose_subdomain: '', expose_domain: '' } as WebhookStatus['settings'] };

function webhookStatus(): WebhookStatus {
    const url = tunnel.on ? 'https://dense-quiet-river-fox.trycloudflare.com' : null;
    return {
        state: tunnel.on ? 'on' : 'off',
        provider: tunnel.settings.provider,
        url,
        error: null,
        port: 2590,
        targets: [
            {
                id: 'project:shop',
                label: 'shop',
                project: 'shop',
                is_agent: false,
                url: url && `${url}/5b2f0c1e9a7d4e3f8c6b1a2d3e4f5a6b`,
                local_url: 'http://127.0.0.1:2590/5b2f0c1e9a7d4e3f8c6b1a2d3e4f5a6b',
                app_url: 'https://shop.test',
                problem: null,
            },
            {
                id: 'agent:ready',
                label: 'Add a confirmation page after signing up',
                project: 'shop',
                is_agent: true,
                url: url && `${url}/0e1d2c3b4a5968778695a4b3c2d1e0f1`,
                local_url: 'http://127.0.0.1:2590/0e1d2c3b4a5968778695a4b3c2d1e0f1',
                app_url: 'http://127.0.0.1:8101',
                problem: null,
            },
        ],
        providers: [
            {
                id: 'cloudflared',
                name: 'Cloudflare Tunnel',
                path: '/opt/homebrew/bin/cloudflared',
                install_help: 'Install it with `brew install cloudflared`.',
                installable: true,
                has_key: false,
                needs_key: false,
            },
            { id: 'ngrok', name: 'ngrok', path: null, install_help: 'Install it with `brew install ngrok`.', installable: true, has_key: false, needs_key: true },
            {
                id: 'expose',
                name: 'Expose',
                path: '/Users/me/Library/Application Support/Herd/bin/expose',
                install_help: 'Herd comes with it.',
                installable: false,
                has_key: false,
                needs_key: false,
            },
        ],
        settings: tunnel.settings,
    };
}

/** What each service is, as src-tauri/src/services.rs says it. */
const descriptions: Record<string, string> = {
    mysql: 'Relational database · user root, no password',
    postgres: 'Relational database · user root, no password',
    redis: 'Cache, sessions and queues',
    mongodb: 'Document database · no password',
    s3: 'File storage that works like Amazon S3',
};

function service(fields: Partial<ServiceView> & Pick<ServiceView, 'id' | 'name' | 'port'>): ServiceView {
    return {
        kind: fields.id,
        description: descriptions[fields.id] ?? '',
        formula: fields.id,
        install: fields.id,
        autostart: false,
        installed: true,
        version: '8.4.3',
        status: { state: 'stopped' },
        data_dir: `/opt/homebrew/var/${fields.id}`,
        url: `${fields.id}://127.0.0.1:${fields.port}`,
        key: null,
        can_create_database: false,
        addable: [],
        ...fields,
    };
}

const services: ServiceView[] = [
    service({ id: 'mysql', name: 'MySQL', port: 3306, status: { state: 'running' }, can_create_database: true }),
    service({ id: 'redis', name: 'Redis', port: 6379, installed: false, version: null, status: { state: 'not_installed' } }),
];

/** The scenario's services as they stand, once something asked for them. */
let runningServices: ServiceView[] | null = null;

function servicesNow(): ServiceView[] {
    if (runningServices) return runningServices;
    const running = { status: { state: 'running' } } as const;
    if (scenario.storage) runningServices = [...services, service({ id: 's3', name: 'S3 Storage', port: 7070, key: 's3cret', ...running })];
    else if (scenario.browsable) {
        runningServices = [
            services[0],
            service({ id: 'redis', name: 'Redis', port: 6379, version: '8.0.2', ...running }),
            service({ id: 'mongodb', name: 'MongoDB', port: 27017, version: '8.0.4', ...running }),
        ];
    } else if (scenario.databases) runningServices = [...services, service({ id: 'postgres', name: 'PostgreSQL', port: 5432, can_create_database: true, ...running })];
    else runningServices = services;
    return runningServices;
}

/** Change a service and tell the page, as Rust does. */
function changeService(id: string, change: Partial<ServiceView>): null {
    const found = servicesNow().find((candidate) => candidate.id === id);
    if (!found) throw 'That service no longer exists.';
    const changed = { ...found, ...change };
    runningServices = servicesNow().map((candidate) => (candidate.id === id ? changed : candidate));
    emit('service-changed', changed);
    return null;
}

/** The languages as they stand: Homebrew's list comes once something asked for it. */
let languages: LanguagesView = {
    homebrew: true,
    listed: true,
    languages: [
        language('php', 'PHP', {
            versions: [
                languageVersion({ id: 'homebrew:8.4', version: '8.4.12', path: '/opt/homebrew/opt/php@8.4/bin', used_by: ['Your login shell', 'shop'], update: '8.4.14' }),
                languageVersion({ id: 'herd:8.3', version: '8.3.20', source: 'Herd', path: '/Users/me/Library/Application Support/Herd/bin/php83', managed: false }),
            ],
            available: [
                { line: '8.5', version: '8.5.1', drops_on: null, job: null },
                { line: '8.2', version: '8.2.30', drops_on: '2027-12-31', job: null },
            ],
        }),
        language('node', 'Node', {
            versions: [
                languageVersion({ id: 'homebrew:20', version: '20.20.2', path: '/opt/homebrew/opt/node@20/bin', dropped: true }),
                ...[24, 22, 18].map((major) =>
                    languageVersion({ id: `nvm:${major}.1.0`, version: `${major}.1.0`, source: 'nvm', path: `/Users/me/.nvm/versions/node/v${major}.1.0/bin`, managed: false }),
                ),
            ],
            available: [{ line: '22', version: '22.21.0', drops_on: null, job: null }],
        }),
        language('python', 'Python', { versions: [languageVersion({ id: 'system:3.9.6', version: '3.9.6', source: 'macOS', path: '/usr/bin', managed: false })] }),
        language('ruby', 'Ruby'),
        language('go', 'Go'),
    ],
};

/** Change a language and tell the page, as Rust does. */
function changeLanguage(id: unknown, change: (found: LanguagesView['languages'][number]) => LanguagesView['languages'][number]): void {
    languages = { ...languages, languages: languages.languages.map((one) => (one.id === id ? change(one) : one)) };
    emit('languages-changed', null);
}

/** Install a version as Homebrew does: it takes a moment, and then it's on this Mac. */
function installLanguage(id: unknown, line: unknown): Promise<null> {
    const job: LanguageJob = { state: 'installing', message: `Pouring ${String(id)}@${String(line)}` };
    changeLanguage(id, (found) => ({ ...found, available: found.available.map((one) => (one.line === line ? { ...one, job } : one)) }));
    return new Promise((done) => {
        setTimeout(() => {
            changeLanguage(id, (found) => ({
                ...found,
                versions: [
                    ...found.available.filter((one) => one.line === line).map((one) => languageVersion({ id: `homebrew:${one.line}`, version: one.version })),
                    ...found.versions,
                ],
                available: found.available.filter((one) => one.line !== line),
            }));
            done(null);
        }, 400);
    });
}

/** PHP 8.4's settings and extensions. */
let php: PhpView = {
    version: '8.4.12',
    settings: { limits: {}, xdebug: null },
    own: { memory_limit: '128M', upload_max_filesize: '2M', post_max_size: '8M' },
    extensions: [
        { id: 'redis', name: 'Redis', state: 'own', job: null },
        { id: 'xdebug', name: 'Xdebug', state: 'missing', job: null },
        { id: 'imagick', name: 'Imagick', state: 'missing', job: null },
        { id: 'pcov', name: 'PCOV', state: 'missing', job: null },
    ],
    loaded: ['Core', 'curl', 'intl', 'redis'],
};

/** Change one of PHP's extensions and tell the page, as Rust does. */
function changeExtension(id: unknown, change: Partial<PhpView['extensions'][number]>): null {
    php = { ...php, extensions: php.extensions.map((one) => (one.id === id ? { ...one, ...change } : one)) };
    emit('languages-changed', null);
    return null;
}

/** What shop runs with: it asks for PHP 8.3, which Herd has, and for Node 22, which isn't here until it's installed. */
function projectLanguages(picks: Record<string, string>): ProjectLanguage[] {
    return languages.languages.map((one) => {
        const options = one.versions.map((version) => ({ id: version.id, label: `${version.version} from ${version.source}` }));
        const pick = picks[one.id] ?? null;
        const shown = { id: one.id, name: one.name, pick, options, asked: null, version: null, install: null };
        if (pick === 'shell') return { ...shown, state: 'shell' };
        if (pick) return { ...shown, state: 'own', version: options.find((option) => option.id === pick)?.label ?? null };
        if (one.id === 'php') return { ...shown, asked: { file: 'composer.json', text: '~8.3.0', understood: true }, state: 'own', version: '8.3.20 from Herd' };
        if (one.id !== 'node') return { ...shown, state: 'shell' };
        const asked = { file: '.nvmrc', text: '22.21', understood: true };
        const here = options.find((option) => option.id === 'homebrew:22');
        return here ? { ...shown, asked, state: 'own', version: here.label } : { ...shown, asked, state: 'none_fits', install: '22' };
    });
}

/** What the Browse drawer finds in Redis: database 3 is a task's, database 0 the project's own. */
const redisData: Record<number, { name: string; kind: string; ttl: number; value: { text: string | null; rows: string[][]; length: number } }[]> = {
    0: [{ name: 'greeting', kind: 'string', ttl: -1, value: { text: 'hello', rows: [], length: 5 } }],
    3: [
        {
            name: 'jobs',
            kind: 'list',
            ttl: -1,
            value: {
                text: null,
                rows: [
                    ['0', 'send-welcome'],
                    ['1', 'resize-avatar'],
                ],
                length: 2,
            },
        },
        { name: 'session:abc', kind: 'string', ttl: 600, value: { text: '{"user":1,"cart":[42]}', rows: [], length: 22 } },
        {
            name: 'user:1',
            kind: 'hash',
            ttl: -1,
            value: {
                text: null,
                rows: [
                    ['name', 'Ada'],
                    ['plan', 'pro'],
                ],
                length: 2,
            },
        },
    ],
};

/** The shop's orders in MongoDB: enough for three pages. */
const orders = Array.from({ length: 120 }, (_, index) => JSON.stringify({ _id: { $oid: index.toString(16).padStart(24, '0') }, number: index + 1, total: 9.5 }, null, 2));

const preferences: Preferences = {
    appearance: 'dark',
    provider: 'claude_code',
    model: '',
    permission_mode: 'auto',
    claude_code_tools: 'vixen',
    sandbox: true,
    worktree_when_needed: true,
    effort: '',
    web_search: '',
    instructions: '',
    max_agents: '',
    agent_budget: '',
    daily_limit: '',
    weekly_limit: '',
    compact_at: '400000',
    watch_pull_requests: true,
    archive_merged: true,
    archive_merged_on_github: false,
    delete_archived_after: '',
    keep_awake: true,
    continue_after_limit: true,
    review_rounds: '3',
    checks_at_once: '2',
    script_timeout: '15',
    mails_kept: '1000',
    webhooks_kept: '1000',
    subagent_model: '',
    reviewer: null,
    clear_leftover_folders: true,
    usage_in_menu_bar: true,
    code_map: true,
    pull_base_branch: true,
    split_requests: true,
    tell_conflicts: true,
    offer_instructions: true,
    auto_start_dev_servers: false,
    runtime_context: false,
    editor: 'Visual Studio Code',
    terminal: 'Terminal',
    terminal_position: 'side',
    shortcuts: {},
    send_with: 'enter',
    interface_size: 13,
    code_size: 12,
    terminal_size: 12.5,
    code_font: '',
    diff_layout: 'stacked',
    diff_hide_whitespace: false,
    diff_colors: 'red_green',
    tool_calls: 'all',
    sound: '',
    needs_you_sound: '',
    banners: true,
    mail_notifications: true,
    phone: '',
    phone_when: '',
    error_reports: true,
    check_for_updates: true,
    coding_agents_mcp: false,
    update_coding_tools: true,
    writing_style: 'repository',
    writing_instructions: '',
    follow_pull_request_template: true,
    merge_method: 'automatic',
    branch_prefix: 'vixen/',
    dictation: true,
    dictation_language: '',
    mac_events: { finished: true, needs_permission: true, plan_ready: true, stopped: true },
    phone_events: { finished: true, needs_permission: true, plan_ready: true, stopped: true },
    quiet_hours: false,
    quiet_from: '22:00',
    quiet_to: '08:00',
    phone_away_after: '5',
};

function settingsView(): SettingsView {
    return {
        preferences: state.preferences,
        open_at_login: false,
        editors: ['Visual Studio Code'],
        terminals: ['Terminal', 'kitty', 'WezTerm', 'Alacritty'],
        sounds: [{ value: 'Glass', label: 'Ding', group: 'macOS' }],
        providers: state.providers,
        provider_kinds: scenario.kinds ?? [],
        search_services: [],
        claude_path: '/usr/local/bin/claude',
        clis: scenario.clis ?? [],
        coding_tools: state.codingTools,
        worktree_root: '/Users/me/.vixen/worktrees',
        data_dir: '/Users/me/Library/Application Support/be.vulpo.vixen',
        version: '0.0.0-test',
        schedules: state.schedules,
        triggers: state.triggers,
        linear_key_hint: '',
        sentry_token_hint: '',
        phone: state.phone,
        browser: { version: null, downloading: null, error: null },
        mail_api: 'http://127.0.0.1:2580/api/mails',
        relay: { host: '', port: 587, security: 'starttls', username: '', from: '', last_to: '' },
        relay_password: false,
        coding_agents: state.codingAgents,
        ...scenario.settings,
        templates: state.templates,
    };
}

/** The coding CLIs under Settings › General › Updates. */
const codingTools: CodingToolView[] = [
    { name: 'Claude Code', program: 'claude', standing: 'ready', version: '2.1.351', status: 'Updates with its own updater.', checked_at: null },
    {
        name: 'Codex',
        program: 'codex',
        standing: 'manual',
        version: '0.46.0',
        status: 'Installed in a way Vixen can’t update.',
        checked_at: null,
    },
    { name: 'Gemini', program: 'gemini', standing: 'missing', version: null, status: 'Not installed.', checked_at: null },
];

const scenario: Scenario = (window as unknown as { vixenScenario?: Scenario }).vixenScenario ?? {};
if (scenario.languages) languages = scenario.languages;
/** Changes as Rust sends them: each file's fingerprint follows from its contents. */
const withFingerprints = (files: FileDiff[]): FileDiff[] => files.map((file) => ({ ...file, fingerprint: JSON.stringify({ ...file, fingerprint: '' }) }));

/** The mails and webhooks caught, newest first, with as many older ones as the scenario asks for. */
const older = <T extends { id: string }>(item: T, count = 0): T[] => Array.from({ length: count }, (_, index) => ({ ...item, id: `older-${index}` }));
const allMails = [...mails, ...older(mails[0], scenario.caught?.mails)];
const allWebhooks = [...webhooks, ...older(webhooks[0], scenario.caught?.webhooks)];

const state = {
    requests: scenario.requests ? recorded : [],
    app: {
        project_id: 'shop',
        name: 'shop',
        state: 'stopped',
        command: 'npm run dev',
        port: 6100,
        url: 'https://shop.test',
        on: false,
        error: null,
        ...scenario.app,
    } as ProjectApp,
    agents: scenario.agents ?? [ready, looking],
    archived: scenario.archived ?? [],
    branches: { ...scenario.branches } as Record<string, BranchState>,
    transcripts: scenario.transcripts ?? transcripts,
    files: { ...files },
    /** The changes of every task's worktree. */
    diff: withFingerprints(diff),
    /** The files marked as viewed, by task. */
    viewed: { ...scenario.viewed } as Record<string, Record<string, string>>,
    usage:
        scenario.usage === undefined
            ? { session: { utilization: 0.12, resets_at: now + 2580, status: 'allowed' }, weekly: { utilization: 0.4, resets_at: now + 4 * 86400, status: 'allowed' } }
            : scenario.usage,
    accounts: [{ id: '', name: 'Default', usage: null, limited_until: null }, ...(scenario.accounts ?? [])] as ClaudeAccount[],
    signIns: scenario.signIns ?? [{ id: '', signed_in: true, plan: 'Claude Team plan', email: 'ann@example.com', same_as: null }],
    preferences: { ...preferences, ...scenario.preferences },
    templates: scenario.settings?.templates ?? [],
    projects: [
        ...(scenario.noProjects ? [] : [shop]),
        ...(scenario.projects ?? []),
        ...(scenario.scratch ? [project({ id: 'scratch', name: 'No project', path: '/Users/me/Library/Application Support/be.vulpo.vixen/scratch', scratch: true })] : []),
    ],
    providers: scenario.providers ?? [],
    /** What each agent's pretend shell has been typed since its last Enter. */
    lines: {} as Record<string, string>,
    /** Leftover folders deleted from Settings › Storage. */
    deletedFolders: [] as string[],
    schedules: scenario.schedules ?? [],
    triggers: scenario.triggers ?? [],
    phone: { ntfy: { hint: '', error: '' }, pushover: { hint: '', error: '' } },
    /** How Vixen's entry stands in each coding agent outside Vixen. */
    codingAgents: [
        { client: 'Claude Code', file: '~/.claude.json', state: 'not_added', problem: null },
        { client: 'Codex', file: '~/.codex/config.toml', state: 'not_installed', problem: null },
        { client: 'Cursor', file: '~/.cursor/mcp.json', state: 'not_added', problem: null },
    ] as ClientStatus[],
    /** What each project's own .env holds; null when it has none. */
    envs: { shop: 'APP_ENV=local\nAPP_KEY=base64:abc\n' } as Record<string, string | null>,
    /** Each task's action runs, by task and action. */
    runs: {} as Record<string, Record<string, ActionOutput>>,
    /** The update Check Now started downloading, as Rust does. */
    updateDownloading: null as string | null,
    /** The coding CLIs, as Update Now leaves them. */
    codingTools,
};

function setupView(): SetupView {
    return {
        claude: { installed: true, path: '/Users/me/.local/bin/claude', version: '2.1.351', signed_in: true, plan: 'Claude Team plan' },
        keys: [],
        tools: [
            { id: 'git', found: true, detail: '2.39.5' },
            { id: 'brew', found: true, detail: '7.0.2' },
            { id: 'gh', found: true, detail: '2.80.0' },
        ],
        browser: { version: null, downloading: null, error: null },
        mail: { port: 2525, running: true, error: null },
        ...scenario.setup,
    };
}

const calls: Call[] = [];
/** Commands a test holds back, as slow ones are in Rust, with the calls waiting on each. */
const held = new Map<string, (() => void)[]>();
const unhandled: string[] = [];
/** Commands a test makes fail, with the message Rust would give, and how many calls more fail (Infinity: all). */
const refused = new Map<string, { message: string; left: number }>(Object.entries(scenario.refuses ?? {}).map(([command, message]) => [command, { message, left: Infinity }]));
const handlers = new Map<string, Set<Handler>>();

function emit(event: string, payload: unknown): void {
    for (const handler of handlers.get(event) ?? []) handler({ payload });
}

/** A shell that echoes what's typed and, on Enter, says what it ran. */
function typeInShell(id: string, data: string): void {
    for (const char of data) {
        if (char === '\r') {
            emit('terminal-output', { agent_id: id, data: `\r\nran: ${state.lines[id] ?? ''}\r\n$ ` });
            state.lines[id] = '';
        } else {
            state.lines[id] = (state.lines[id] ?? '') + char;
            emit('terminal-output', { agent_id: id, data: char });
        }
    }
}

/** Print a line of an action's run, or end it, as its command does in Rust. */
function actionPrints(id: string, actionId: string, line: string, ended?: { state: ActionRun['state']; exit_code: number | null }): void {
    const output = state.runs[id]?.[actionId];
    if (!output) return;
    emit('action-printed', { agent_id: id, action_id: actionId, from: output.printed, lines: [line] });
    output.lines = [...output.lines, line];
    output.printed += 1;
    if (!ended) return;
    output.run = { ...output.run, ...ended };
    emit('action-changed', { agent_id: id, run: output.run });
}

/** An agent as the archive lists it: what was said in its conversation, and its branch kept. */
function toArchive(view: AgentView): ArchivedTask {
    const {
        pending_permissions: _permissions,
        running: _running,
        summarizing: _summarizing,
        dev_server: _devServer,
        app_url: _appUrl,
        app_needs_restart: _needsRestart,
        runtime: _runtime,
        ...task
    } = view;
    const text = (state.transcripts[view.id] ?? []).map((entry) => (entry.kind === 'user' || entry.kind === 'assistant' ? entry.text : '')).join('\n');
    return {
        ...task,
        archived: { at: new Date().toISOString(), work: null },
        env: { port: null, database: null, redis_db: null, mail_user: null, changed: [] },
        text,
        branch_exists: true,
        with_its_task: false,
    };
}

/** The page in the browser pane, as Rust tells of it. */
const pane = {
    view: { version: 0, frame: 0, image: null, width: 0, height: 0, zoom: 1, url: '', loading: false, dialog: null } as BrowserView,
    image: '',
    /** Looks that wait for something newer. */
    looks: [] as (() => void)[],
};

function changePage(change: Partial<BrowserView>): void {
    pane.view = { ...pane.view, ...change, version: pane.view.version + 1 };
    for (const look of pane.looks.splice(0)) look();
}

/** Draw a small shop page of this size, as Chrome's picture of it. */
function drawPage(width: number, height: number): void {
    const canvas = document.createElement('canvas');
    canvas.width = width * 2;
    canvas.height = height * 2;
    const context = canvas.getContext('2d');
    if (!context) return;
    context.scale(2, 2);
    context.fillStyle = '#ffffff';
    context.fillRect(0, 0, width, height);
    context.fillStyle = '#1c1c22';
    context.font = '600 24px sans-serif';
    context.fillText('Your cart', 24, 48);
    context.font = '14px sans-serif';
    context.fillText('Three items, 42 euros', 24, 78);
    context.fillStyle = '#15913f';
    context.fillRect(24, 100, 120, 36);
    context.fillStyle = '#ffffff';
    context.fillText('Pay now', 56, 123);
    pane.image = canvas.toDataURL('image/jpeg').split(',')[1] ?? '';
    changePage({ width, height, frame: pane.view.frame + 1 });
}

/**
 * Open an address in a new tab when a person tries the sample data in a browser; tests only see
 * that it was asked. Nothing runs at the sample app's address, so its picture opens instead.
 */
function openOutside(url: string): void {
    if (page.vixenScenario) return;
    if (!url.startsWith('http://127.0.0.1:8001')) {
        window.open(url, '_blank', 'noopener');
        return;
    }
    const picture = Uint8Array.from(atob(pane.image), (letter) => letter.codePointAt(0) ?? 0);
    window.open(URL.createObjectURL(new Blob([picture], { type: 'image/jpeg' })), '_blank');
}

const payButton: PickedElement = {
    label: 'button.pay',
    selector: 'form > button.pay',
    text: 'Pay now',
    html: '<button class="pay">',
    url: 'http://127.0.0.1:8001/cart',
    title: 'Your cart',
    x: 24,
    y: 100,
    width: 120,
    height: 36,
    request: null,
};

const browserStatus = (): BrowserStatus => ({ version: scenario.noBrowser ? null : '131.0.0', downloading: null, error: null });

/** Commands that change something and send nothing back. */
const quiet = new Set([
    'answer_permission',
    'approve_plan',
    'answer_question',
    'revise_plan',
    'report_window_error',
    'finish_setup',
    'sign_in_to_claude',
    'mark_agent_seen',
    'agent_opened',
    'resize_terminal',
    'close_terminal',
    'set_agent_permission_mode',
    'set_agent_effort',
    'set_agent_model',
    'play_sound',
    'stop_agent',
    'send_to_agent',
    'discard_attachment',
    'continue_agent',
    'redo_reply',
    'cancel_limit_wait',
    'raise_budget',
    'go_on_over_limit',
    'sign_in_to_claude_account',
    'take_snapshot',
    'open_data_folder',
    'open_database',
    'clear_service_logs',
    'save_relay',
    'mark_all_read',
    'delete_mail',
    'clear_mails',
    'install_update',
    'reveal_folder',
    'open_agent_in',
    'open_agent_file',
    'use_browser_pane',
    'step_browser_pane',
    'close_browser_pane',
    'set_merge_when_ready',
    'stop_dictation',
    'refresh_pull_request',
    'fix_pull_request',
]);

/** How much came in of each file being attached, by its id. */
const attaching = new Map<string, { size: number; written: number }>();

async function invoke(command: string, args: Record<string, unknown> = {}, options?: { headers: Record<string, string> }): Promise<unknown> {
    // Bytes are noted by how many there are.
    calls.push({ command, args: args instanceof Uint8Array ? { bytes: args.length, ...options?.headers } : args });
    // Decided as the call comes, so a call held back fails or not in the order it was made.
    const refusal = refused.get(command);
    if (refusal && --refusal.left <= 0) refused.delete(command);
    const waiting = held.get(command);
    if (waiting) await new Promise<void>((done) => waiting.push(done));
    if (refusal) throw refusal.message;
    const id = typeof args.id === 'string' ? args.id : '';
    switch (command) {
        case 'save_preferences':
            if (/\s/.test((args.preferences as Preferences).branch_prefix)) throw 'Use only letters, digits and slashes in the branch prefix.';
            state.preferences = args.preferences as Preferences;
            return null;
        case 'start_dictation':
            return true;
        case 'code_fonts':
            return ['Courier New', 'Menlo'];
        case 'dictation_languages':
            return [
                { id: 'nl-BE', name: 'Dutch (Belgium)' },
                { id: 'en-US', name: 'English (United States)' },
            ];
        case 'list_projects':
            return state.projects;
        case 'list_agents':
            return state.agents;
        case 'list_archived':
            return state.archived;
        case 'search_conversations': {
            const words = String(args.query).toLowerCase().split(/\s+/).filter(Boolean);
            return Object.entries(state.transcripts).flatMap(([task, entries]) =>
                entries.flatMap((entry, index) => {
                    const said = entry.kind === 'user' || entry.kind === 'assistant' ? entry.text : entry.kind === 'tool' ? entry.summary : null;
                    if (said === null || !words.every((word) => said.toLowerCase().includes(word))) return [];
                    return [{ id: task, entry: index, who: entry.kind === 'tool' ? entry.name : entry.kind, snippet: said }];
                }),
            );
        }
        case 'chat_commands': {
            const skill = { name: 'fix-issue', description: 'Fix an issue with a test', argument_hint: '[issue]', kind: 'skill' };
            const tidy = { name: 'tidy', description: 'Tidy up the code', argument_hint: '', kind: 'skill' };
            const compact = { name: 'compact', description: 'Free up context by summarizing the conversation', argument_hint: '', kind: 'command' };
            const context = { name: 'context', description: 'Show current context usage', argument_hint: '', kind: 'command' };
            return args.id ? [skill, tidy, compact, context] : [skill, tidy];
        }
        case 'take_screenshot':
            return true;
        case 'start_attachment': {
            const file = `file-${attaching.size}`;
            attaching.set(file, { size: Number(args.size), written: 0 });
            return file;
        }
        case 'add_to_attachment': {
            const file = attaching.get(options?.headers.attachment ?? '');
            if (!file || !(args instanceof Uint8Array)) throw 'That file is no longer being attached. Attach it again.';
            file.written += args.length;
            return null;
        }
        case 'attachment_data':
            if (String(args.path).includes('compare-')) return comparePicture(String(args.path).includes('after'));
            // A red picture of 1200 by 600, as large as a screenshot, for any image in a conversation.
            return 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAABLAAAAJYCAIAAAD9hIhNAAALjElEQVR42u3XMQ0AAAzDsAIrfw3WYOyYJSPIl0wLAADAQ5EAAADAEAIAAGAIAQAAMIQAAAAYQgAAAAwhAAAAhhAAAABDCAAAgCEEAADAEAIAAGAIAQAAMIQAAAAYQgAAAAwhAAAAhhAAAABDCAAAgCEEAADAEAIAAGAIAQAAMIQAAAAYQgAAAAwhAAAAhhAAAABDCAAAYAgBAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAADCEKgAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAAMAQAgAAYAgBAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAhlAFAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAgCEEAADAEAIAAGAIAQAAMIQAAAAYQgAAAAwhAAAAhhAAAABDCAAAgCEEAADAEAIAAGAIAQAAMIQAAAAYQgAAAAwhAAAAhhAAAABDCAAAgCEEAADAEAIAAGAIAQAAMIQAAAAYQgAAAAwhAAAAhhAAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAADCEAAAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAAAYQgAAAAwhAAAAhhAAAABDCAAAgCEEAADAEAIAAGAIAQAAMIQAAAAYQgAAAAwhAAAAhhAAAABDCAAAgCEEAADAEAIAAGAIAQAAMIQAAAAYQgAAAAwhAAAAhhAAAABDCAAAgCEEAADAEAIAAGAIAQAAMIQAAACGEAAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAABhCAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAgCGUAAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAAIYQAAAAQwgAAGAIAQAAMIQAAAAYQgAAAAwhAAAAhhAAAABDCAAAgCEEAADAEAIAAGAIAQAAMIQAAAAYQgAAAAwhAAAAhhAAAABDCAAAgCEEAADAEAIAAGAIAQAAMIQAAAAYQgAAAAwhAAAAhhAAAABDCAAAgCEEAAAwhCoAAAAYQgAAAAwhAAAAhhAAAABDCAAAgCEEAADAEAIAAGAIAQAAMIQAAAAYQgAAAAwhAAAAhhAAAABDCAAAgCEEAADAEAIAAGAIAQAAMIQAAAAYQgAAAAwhAAAAhhAAAABDCAAAgCEEAADAEAIAAGAIAQAADCEAAACGEAAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAAIZQBQAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAIAhBAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAAIYQAADAEAIAAGAIAQAAMIQAAAAYQgAAAAwhAAAAhhAAAABDCAAAgCEEAADAEAIAAGAIAQAAMIQAAAAYQgAAAAwhAAAAhhAAAABDCAAAgCEEAADAEAIAAGAIAQAAMIQAAAAYQgAAAAwhAAAAhhAAAABDCAAAgCEEAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAAMAQAgAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAhhAAAABDCAAAgCEEAADAEAIAAGAIAQAAMIQAAAAYQgAAAAwhAAAAhhAAAABDCAAAgCEEAADAEAIAAGAIAQAAMIQAAAAYQgAAAAwhAAAAhhAAAABDCAAAgCEEAADAEAIAAGAIAQAAMIQAAAAYQgAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAIAhlAAAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAACAIQQAAMAQAgAAYAgBAAAwhAAAABhCAAAADCEAAACGEAAAAEMIAABgCAEAADCEAAAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAMIQqAAAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAABgCAEAADCEAAAAGEIAAAAMIQAAAIYQAAAAQwgAAIAhBAAAwBACAABgCAEAAAwhAAAAhhAAAABDCAAAgCEEAADAEAIAAGAIAQAAMIQAAAAYQgAAAAwhAAAAhhAAAABDCAAAgCEEAADgxgIKaW4F7y24YwAAAABJRU5ErkJggg==';
        case 'archive_agent': {
            const view = state.agents.find((candidate) => candidate.id === id);
            if (!view) throw 'That agent no longer exists.';
            const task = toArchive(view);
            state.agents = state.agents.filter((candidate) => candidate.id !== id);
            state.archived = [...state.archived, task];
            emit('agent-archived', task);
            return null;
        }
        case 'rename_agent':
        case 'regenerate_agent_title':
        case 'pin_agent':
        case 'mark_agent_unseen': {
            const task = state.agents.find((candidate) => candidate.id === id);
            if (!task) throw 'That agent no longer exists.';
            const changed = { ...task };
            if (command === 'rename_agent') changed.title = String(args.title);
            else if (command === 'regenerate_agent_title') changed.title = 'A title the model wrote';
            else if (command === 'pin_agent') changed.pinned = args.pinned === true;
            else changed.unseen = true;
            state.agents = state.agents.map((candidate) => (candidate.id === id ? changed : candidate));
            emit('agent-changed', changed);
            return null;
        }
        case 'continue_all_agents': {
            // Room for one: the others wait for their turn.
            let room = 1;
            for (const task of state.agents.filter((candidate) => candidate.interrupted && !candidate.on_hold)) {
                const changed: AgentView = room-- > 0 ? { ...task, interrupted: false, status: 'working' } : { ...task, waits_to_continue: true };
                state.agents = state.agents.map((candidate) => (candidate.id === task.id ? changed : candidate));
                emit('agent-changed', changed);
            }
            return scenario.cantContinue ?? null;
        }
        case 'hold_agent':
        case 'bring_back_agent': {
            const task = state.agents.find((candidate) => candidate.id === id);
            if (!task) throw 'That agent no longer exists.';
            const until = typeof args.until === 'string' ? args.until : null;
            const changed: AgentView = { ...task, unseen: false, on_hold: command === 'hold_agent' ? { at: new Date().toISOString(), until } : null };
            state.agents = state.agents.map((candidate) => (candidate.id === id ? changed : candidate));
            emit('agent-changed', changed);
            return null;
        }
        case 'rate_reply': {
            const task = state.agents.find((candidate) => candidate.id === id);
            if (!task) throw 'That agent no longer exists.';
            const entry = Number(args.entry);
            const others = task.ratings.filter((rated) => rated.entry !== entry);
            const rated = { ...task, ratings: typeof args.good === 'boolean' ? [...others, { entry, good: args.good }] : others };
            state.agents = state.agents.map((candidate) => (candidate.id === id ? rated : candidate));
            emit('agent-changed', rated);
            return null;
        }
        case 'read_clipboard':
            return scenario.clipboard ?? null;
        case 'suggest_instruction': {
            const entry = state.transcripts[id]?.[Number(args.entry)];
            return entry?.kind === 'user' ? entry.text : '';
        }
        case 'keep_instruction':
        case 'dismiss_instruction': {
            const task = state.agents.find((candidate) => candidate.id === id);
            const project = state.projects.find((candidate) => candidate.id === task?.project_id);
            if (!task || !project) throw 'That agent no longer exists.';
            if (command === 'dismiss_instruction' || args.offered !== null) {
                const answered = { ...task, instruction_offer: null };
                state.agents = state.agents.map((candidate) => (candidate.id === id ? answered : candidate));
                emit('agent-changed', answered);
            }
            if (command === 'dismiss_instruction') return null;
            // As Rust does, on a line of its own after the others, once.
            const defaults = project.settings.defaults;
            const lines = defaults.instructions.split('\n').filter(Boolean);
            const added = !lines.includes(String(args.text));
            if (added) project.settings = { ...project.settings, defaults: { ...defaults, instructions: [...lines, String(args.text)].join('\n') } };
            return { project, added };
        }
        case 'restore_agent': {
            const task = state.archived.find((candidate) => candidate.id === id);
            if (!task) throw "This task isn't archived.";
            const { text: _text, branch_exists: _branchExists, with_its_task: _withItsTask, ...fields } = task;
            const restored = agent({ ...fields, archived: null, status: 'preparing' });
            state.archived = state.archived.filter((candidate) => candidate.id !== id);
            state.agents = [...state.agents, restored];
            emit('agent-changed', restored);
            return restored;
        }
        case 'task_sizes':
            return (
                scenario.sizes ?? [
                    {
                        id: 'ready',
                        title: 'Add a confirmation page after signing up',
                        project_id: 'shop',
                        path: '/Users/me/.vixen/worktrees/shop/add-a-confirmation-page',
                        archived: false,
                        bytes: 1_610_612_736,
                        kept_by: null,
                    },
                    ...(state.deletedFolders.includes('/Users/me/.vixen/worktrees/shop/old-checkout')
                        ? []
                        : [
                              {
                                  id: null,
                                  title: 'old-checkout',
                                  project_id: null,
                                  path: '/Users/me/.vixen/worktrees/shop/old-checkout',
                                  archived: false,
                                  bytes: 52_428_800,
                                  kept_by: null,
                              },
                          ]),
                    {
                        id: null,
                        title: 'Try the new header',
                        project_id: null,
                        path: '/Users/me/.vixen/worktrees/shop/try-the-new-header',
                        archived: false,
                        bytes: 1_048_576,
                        kept_by: "Vixen's debug build",
                    },
                ]
            );
        case 'delete_leftover_folder':
            state.deletedFolders.push(String(args.path));
            return null;
        case 'clean_up_preview': {
            const before = Date.now() - Number(args.days) * 86_400_000;
            const old = state.archived.filter((task) => task.archived && Date.parse(task.archived.at) < before);
            const kept = old.flatMap((task) => (scenario.keeps?.[task.id] ? [{ id: task.id, title: task.title, why: scenario.keeps[task.id] }] : []));
            return { deletes: old.length - kept.length, kept };
        }
        case 'clean_up_archived': {
            const before = Date.now() - Number(args.days) * 86_400_000;
            const old = state.archived.filter((task) => task.archived && Date.parse(task.archived.at) < before);
            state.archived = state.archived.filter((task) => !old.includes(task));
            for (const task of old) emit('agent-removed', { id: task.id });
            return { removed: old.length, warning: null };
        }
        case 'discard_agent':
            state.agents = state.agents.filter((candidate) => candidate.id !== id);
            state.archived = state.archived.filter((candidate) => candidate.id !== id);
            emit('agent-removed', { id });
            return null;
        case 'write_commit_message':
            return args.wholeBranch ? 'Add a confirmation page\n\nIt links from the signup mail.' : 'Add the confirmation page';
        case 'commit_agent':
            return 'Committed “Add the confirmation page” on vixen/add-a-confirmation-page-after-signing-up.';
        case 'push_agent':
            return 'Committed “Add the confirmation page” and pushed vixen/add-a-confirmation-page-after-signing-up to origin.';
        case 'branch_state':
            return state.branches[id] ?? branch({ to_commit: 2, to_push: 0, ahead: 0 });
        case 'merge_pull_request':
            return 'Merged the pull request into main.';
        case 'merge_agent':
            return 'Merged into main and pushed.';
        case 'open_pull_request':
            return 'https://github.com/acme/shop/pull/7';
        case 'list_templates':
            return state.templates;
        case 'edit_template': {
            const template = { name: String(args.name).trim(), text: String(args.text).trim() };
            const others = state.templates.filter((saved) => saved.name !== args.original);
            const taken = others.find((saved) => saved.name.toLowerCase() === template.name.toLowerCase());
            if (taken) throw `There is already a template called “${taken.name}”. Pick another name.`;
            state.templates = [...others, template].toSorted((a, b) => a.name.localeCompare(b.name));
            return state.templates;
        }
        case 'delete_template':
            state.templates = state.templates.filter((saved) => saved.name !== args.name);
            return state.templates;
        case 'caught_past_limit':
            return Math.max(0, (args.what === 'mails' ? allMails : allWebhooks).length - Number(args.keep));
        case 'list_mails':
            return allMails;
        case 'search_mail_bodies':
            // Only the first mail's text is known here.
            return mailDetail.text?.toLowerCase().includes(String(args.query).trim().toLowerCase()) ? ['m1'] : [];
        case 'get_mail':
            return scenario.mailHtml ? { ...mailDetail, html: scenario.mailHtml } : mailDetail;
        case 'create_database':
            return `Bucket “${String(args.name)}” is ready.`;
        case 'list_services':
            return servicesNow();
        case 'list_languages':
            return languages;
        case 'project_languages':
            return projectLanguages(args.picks as Record<string, string>);
        case 'php_settings':
            return php;
        case 'save_php_settings':
            php = { ...php, settings: args.settings as PhpSettings };
            return null;
        case 'add_php_extension':
            changeExtension(args.extension, { job: { state: 'installing', message: 'Building' } });
            return new Promise((done) => setTimeout(() => done(changeExtension(args.extension, { state: 'added', job: null })), 400));
        case 'remove_php_extension':
            return changeExtension(args.extension, { state: 'missing' });
        case 'refresh_languages':
            languages = { ...languages, listed: true };
            return null;
        case 'install_language':
            return installLanguage(args.language, args.line);
        case 'update_language':
            return changeLanguage(args.language, (found) => ({
                ...found,
                versions: found.versions.map((one) => (one.id === id ? { ...one, version: one.update ?? one.version, update: null } : one)),
            }));
        case 'remove_language':
            return changeLanguage(args.language, (found) => ({ ...found, versions: found.versions.filter((one) => one.id !== id) }));
        case 'start_service':
            return changeService(id, { status: { state: 'running' } });
        case 'stop_service':
            return changeService(id, { status: { state: 'stopped' } });
        case 'install_service':
            return changeService(id, { installed: true, version: '8.0.2', status: { state: 'stopped' } });
        case 'set_service_port':
            return changeService(id, { port: Number(args.port) });
        case 'set_service_autostart':
            return changeService(id, { autostart: args.autostart === true });
        case 'redis_databases':
            return Array.from({ length: 16 }, (_, index) => ({ index, keys: redisData[index]?.length ?? 0 }));
        case 'redis_keys': {
            const glob = new RegExp(
                `^${(typeof args.pattern === 'string' && args.pattern ? args.pattern : '*')
                    .replace(/[.+^${}()|[\]\\]/g, '\\$&')
                    .replace(/\*/g, '.*')
                    .replace(/\?/g, '.')}$`,
            );
            const keys = (redisData[Number(args.db)] ?? []).filter((key) => glob.test(key.name)).map(({ name, kind, ttl }) => ({ name, key: btoa(name), kind, ttl }));
            return { keys, more: false };
        }
        case 'redis_value': {
            const key = (redisData[Number(args.db)] ?? []).find((candidate) => btoa(candidate.name) === args.key);
            if (!key) throw 'That key is gone: it may have expired. Refresh the list.';
            return { kind: key.kind, ttl: key.ttl, cut: false, ...key.value };
        }
        case 'mongo_databases':
            return [{ name: 'shop', size: 81_920 }];
        case 'mongo_collections':
            return [
                { name: 'orders', count: orders.length },
                { name: 'users', count: 0 },
            ];
        case 'mongo_documents': {
            const skip = Number(args.skip);
            const documents = args.collection === 'orders' ? orders.slice(skip, skip + 50) : [];
            return { documents, total: args.collection === 'orders' ? orders.length : 0, skip };
        }
        case 'mail_server_status':
            return { port: 2525, running: true, error: null };
        case 'code_graph': {
            if (scenario.codeGraphError) throw scenario.codeGraphError;
            // A small shop: its entry point imports the rest, which share the money helpers.
            const paths = [
                'src/main.ts',
                'src/cart/cart.ts',
                'src/cart/items.ts',
                'src/checkout/pay.ts',
                'src/checkout/receipt.ts',
                'src/money.ts',
                'tests/cart.test.ts',
                'docs/build.ts',
            ];
            const at = (path: string) => paths.indexOf(path);
            const imports = [
                ['src/main.ts', 'src/cart/cart.ts'],
                ['src/main.ts', 'src/checkout/pay.ts'],
                ['src/cart/cart.ts', 'src/cart/items.ts'],
                ['src/cart/cart.ts', 'src/money.ts'],
                ['src/checkout/pay.ts', 'src/money.ts'],
                ['src/checkout/pay.ts', 'src/checkout/receipt.ts'],
                ['tests/cart.test.ts', 'src/cart/cart.ts'],
            ];
            return {
                files: paths.map((path) => ({
                    path,
                    lang: 'TypeScript',
                    lines: 40,
                    about: path === 'src/cart/cart.ts' ? 'What a customer is about to buy.' : null,
                    definitions:
                        path === 'src/cart/cart.ts'
                            ? [
                                  { name: 'Cart', kind: 'class', line: 3 },
                                  { name: 'emptyCart', kind: 'function', line: 20 },
                              ]
                            : [],
                })),
                imports: imports.map(([from, to]) => ({ from: at(from ?? ''), to: at(to ?? ''), names: [to?.split('/').at(-1)?.replace('.ts', '') ?? ''] })),
                left_out: 0,
            };
        }
        case 'set_phone_address': {
            const address = String(args.address).trim();
            if (address.includes(' ')) throw 'A topic’s name is letters, digits, - and _, up to 64 of them.';
            const hint = !address ? '' : args.service === 'ntfy' ? `ntfy.sh/…${address.slice(-3)}` : `Pushover …${address.slice(-3)}`;
            state.phone = { ...state.phone, [String(args.service)]: { hint, error: '' } };
            return state.phone;
        }
        case 'test_phone':
            state.phone = { ...state.phone, ntfy: { ...state.phone.ntfy, error: scenario.phoneRefuses ?? '' } };
            if (scenario.phoneRefuses) throw scenario.phoneRefuses;
            return state.phone;
        case 'usage_history': {
            // Each day costs a dollar more than the one before, ending today.
            const count = Number(args.days);
            const all = Array.from({ length: count }, (_, index) => ({
                day: `2026-${String(1 + Math.floor(index / 28)).padStart(2, '0')}-${String(1 + (index % 28)).padStart(2, '0')}`,
                cost_usd: index + 1,
            }));
            // As Vixen does: the days start where it began recording.
            const days = scenario.recordedDays ? all.slice(-scenario.recordedDays) : all;
            const total = days.reduce((sum, day) => sum + day.cost_usd, 0);
            if (scenario.recordedDays) {
                return {
                    since: all[0]?.day ?? '',
                    days,
                    total_usd: total,
                    projects: [{ id: 'shop', cost_usd: total }],
                    providers: [{ id: 'claude_code', cost_usd: total }],
                    models: [{ id: 'claude_code/', cost_usd: total }],
                    tasks: [],
                    before_tasks_usd: total,
                    merged: 0,
                    discarded: 0,
                    code_map: { tokens: 0, cost_usd: 0 },
                    ratings: [],
                };
            }
            return {
                since: all[0]?.day ?? '',
                days,
                total_usd: total,
                projects: scenario.busyHistory
                    ? ['shop', 'blog', 'docs', 'api'].map((id, index) => ({ id, cost_usd: total / 2 ** (index + 1) }))
                    : [{ id: 'shop', cost_usd: total }],
                providers: [{ id: 'claude_code', cost_usd: total }],
                models: [
                    { id: 'claude_code/claude-opus-5-5', cost_usd: total - 1 },
                    { id: 'claude_code/', cost_usd: 1 },
                ],
                tasks: scenario.busyHistory
                    ? Array.from({ length: 10 }, (_, index) => ({ id: `task-${index}`, title: `Task ${index + 1}`, project_id: 'shop', cost_usd: 20 - index, outcome: 'merged' }))
                    : [
                          { id: 'ready', title: 'Add a confirmation page', project_id: 'shop', cost_usd: 3, outcome: 'merged' },
                          { id: 'gone', title: 'Try a new font', project_id: 'shop', cost_usd: 1, outcome: 'discarded' },
                      ],
                before_tasks_usd: 0,
                merged: 3,
                discarded: 1,
                code_map: { tokens: 2_500_000, cost_usd: 6.25 },
                ratings: [{ id: 'claude_code/claude-opus-5-5', good: 3, bad: 1 }],
            };
        }
        case 'spending':
            return (
                scenario.spending ?? {
                    since: '2026-12-12',
                    total_usd: 0.45,
                    projects: [{ id: 'shop', cost_usd: 0.45 }],
                    providers: [{ id: 'claude_code', cost_usd: 0.45 }],
                    code_map: { tokens: 1_234_000, cost_usd: 3.4 },
                }
            );
        case 'claude_accounts':
            return state.accounts;
        case 'claude_sign_ins':
            return state.accounts.map(
                (account) => state.signIns.find((signIn) => signIn.id === account.id) ?? { id: account.id, signed_in: false, plan: '', email: '', same_as: null },
            );
        case 'add_claude_account':
            state.accounts = [...state.accounts, { id: `account-${state.accounts.length}`, name: String(args.name), usage: null, limited_until: null }];
            emit('claude-accounts-changed', state.accounts);
            return null;
        case 'rename_claude_account':
            state.accounts = state.accounts.map((account) => (account.id === id ? { ...account, name: String(args.name) } : account));
            emit('claude-accounts-changed', state.accounts);
            return null;
        case 'remove_claude_account':
            state.accounts = state.accounts.filter((account) => account.id !== id);
            emit('claude-accounts-changed', state.accounts);
            return `/Users/me/Library/Application Support/be.vulpo.vixen/claude-accounts/${id}`;
        case 'continue_on_account': {
            const moved = state.agents.find((candidate) => candidate.id === id);
            if (moved) {
                const now: AgentView = { ...moved, status: 'working', limit_wait: null, claude_account: String(args.account) || null };
                state.agents = state.agents.map((candidate) => (candidate.id === id ? now : candidate));
                emit('agent-changed', now);
            }
            return null;
        }
        case 'claude_usage':
            return state.usage;
        case 'project_apps':
            return [state.app];
        case 'start_project_app':
        case 'stop_project_app': {
            const on = command === 'start_project_app';
            state.app = { ...state.app, state: on ? 'running' : 'stopped', on, error: null };
            emit('project-apps-changed', null);
            return null;
        }
        case 'set_project_app_port':
            state.app = { ...state.app, port: Number(args.port) };
            emit('project-apps-changed', null);
            return null;
        case 'project_app_logs':
            return ['$ npm run dev', 'ready on 6100'];
        case 'list_requests':
            return state.requests.map((request) => request.summary);
        case 'get_request': {
            const request = state.requests.find((candidate) => candidate.summary.id === id);
            if (!request) throw new Error('This request is gone. Vixen keeps the newest 100 of each task.');
            return request;
        }
        case 'clear_requests':
            state.requests = [];
            emit('requests-changed', null);
            return null;
        case 'local_https_status':
            return localHttps;
        case 'set_local_https': {
            const port = Number(args.port);
            if (!args.on) return setLocalHttps({ ...localHttps, on: false, port, state: 'off', problem: null, trusted: false, test_names: false });
            // As when another program listens there.
            if (port === 9000)
                return setLocalHttps({
                    ...localHttps,
                    on: true,
                    port,
                    state: 'failed',
                    problem: 'Another program already uses port 9000, so apps keep their plain addresses. Choose another port.',
                });
            return setLocalHttps({
                ...localHttps,
                on: true,
                port,
                state: localHttps.trusted ? 'in_use' : 'needs_trust',
                problem: null,
                test_names: Boolean(args.testNames),
                replaces_names: false,
            });
        }
        case 'remove_test_names':
            return setLocalHttps({ ...localHttps, names_left: false });
        case 'trust_local_https':
            return setLocalHttps({ ...localHttps, state: args.trust ? 'in_use' : 'needs_trust', trusted: Boolean(args.trust) });
        case 'webhook_status':
            return webhookStatus();
        case 'list_webhooks':
            return allWebhooks;
        case 'get_webhook':
            return { ...webhookDetail, summary: webhooks.find((webhook) => webhook.id === args.id) ?? webhooks[0] };
        case 'switch_webhooks':
            tunnel.on = Boolean(args.on);
            emit('webhooks-changed', webhookStatus());
            return webhookStatus();
        case 'save_webhook_settings':
            tunnel.settings = args.settings as WebhookStatus['settings'];
            return webhookStatus();
        case 'install_tunnel':
            return webhookStatus();
        case 'replay_webhook':
            return { ...webhooks[0], id: 'w2', replay_of: String(args.id) };
        case 'renew_webhook_address':
            return webhookStatus();
        case 'delete_webhook':
        case 'clear_webhooks':
            return null;
        case 'get_settings':
            return settingsView();
        case 'set_provider_key':
            state.providers = state.providers.map((candidate) => (candidate.id === id ? { ...candidate, key_hint: String(args.key).slice(-4) } : candidate));
            return { providers: state.providers, preferences: state.preferences };
        case 'save_provider': {
            const saved = args.provider as Provider;
            state.providers = state.providers.map((candidate) => (candidate.id === saved.id ? saved : candidate));
            return { providers: state.providers, preferences: state.preferences };
        }
        case 'create_agent': {
            // As Rust does: a stacked task starts from the branch of the task below.
            const below = state.agents.find((candidate) => candidate.id === args.stackedOn);
            const created = agent({
                id: `new-${state.agents.length}`,
                project_id: String(args.projectId),
                title: String(args.prompt),
                status: args.after ? 'queued' : 'preparing',
                stacked_on: below?.id ?? null,
                existing_branch: !!(args.pullRequest || args.onBranch),
                ...(below ? { base_branch: below.branch } : {}),
            });
            state.agents = [...state.agents, created];
            return created;
        }
        case 'fork_agent': {
            // As Rust does: a new task after its source, with the conversation up to the message.
            const source = state.agents.find((candidate) => candidate.id === id);
            if (!source) throw 'That agent no longer exists.';
            const entry = typeof args.entry === 'number' ? args.entry : null;
            const now = new Date().toISOString();
            const created = agent({
                ...source,
                id: `fork-${state.agents.length}`,
                title: `${source.title} (fork)`,
                branch: `${source.branch}-fork`,
                status: 'idle',
                forked_from: { agent_id: source.id, title: source.title, entry },
                checkpoints: source.checkpoints.filter((checkpoint) => entry === null || checkpoint.entry < entry),
                created_at: now,
                updated_at: now,
            });
            const copied = (state.transcripts[id] ?? []).slice(0, entry ?? undefined);
            state.transcripts = { ...state.transcripts, [created.id]: [...copied, { kind: 'notice', text: `Forked from “${source.title}”.`, is_error: false }] };
            state.agents = [...state.agents, created];
            return created;
        }
        case 'review_agent': {
            // As Rust does: a reviewer in its author's worktree. Tests tell the page when one is
            // done, which the fake doesn't hear, so it leaves refusing a second one to Rust.
            const author = state.agents.find((candidate) => candidate.id === id);
            if (!author) throw 'That agent no longer exists.';
            const now = new Date().toISOString();
            const created = agent({
                ...author,
                id: `review-${state.agents.length}`,
                title: `Review: ${author.title}`,
                role: 'reviewer',
                parent_id: author.id,
                status: 'working',
                running: true,
                created_at: now,
                updated_at: now,
            });
            state.transcripts = { ...state.transcripts, [created.id]: [{ kind: 'user', text: 'Review the changes on this branch.', images: [] }] };
            state.agents = [...state.agents, created];
            return created;
        }
        case 'ask_side': {
            // As Rust does: one conversation beside a task, by an agent of its own.
            const task = state.agents.find((candidate) => candidate.id === id);
            if (!task) throw 'That agent no longer exists.';
            const beside = state.agents.find((candidate) => candidate.side_of === id);
            const side = agent({
                ...(beside ?? { id: `side-${id}`, project_id: task.project_id, title: String(args.question), side_of: id, looking: true }),
                status: 'working',
                running: true,
            });
            state.agents = [...state.agents.filter((candidate) => candidate.id !== side.id), side];
            const entries = state.transcripts[side.id] ?? [];
            const asked = { kind: 'user' as const, text: String(args.question), images: [] };
            state.transcripts = { ...state.transcripts, [side.id]: [...entries, asked] };
            emit('agent-changed', side);
            emit('agent-entry', { agent_id: side.id, index: entries.length, entry: asked });
            return side;
        }
        case 'keep_side': {
            const side = state.agents.find((candidate) => candidate.id === id);
            if (!side?.side_of) throw 'This conversation is a task already.';
            const kept = { ...side, side_of: null };
            state.agents = state.agents.map((candidate) => (candidate.id === id ? kept : candidate));
            emit('agent-changed', kept);
            return kept;
        }
        case 'agent_transcript':
            return state.transcripts[id] ?? [];
        case 'find_agent_files':
            return (args.names as string[]).map((name) => Object.keys(state.files).find((path) => path === name || path.endsWith(`/${name}`)) ?? null);
        case 'read_agent_file': {
            const path = String(args.path);
            const text = state.files[path] ?? null;
            return { path, text, problem: text === null ? `“${path}” isn't in this task's files any more.` : null } satisfies AgentFile;
        }
        case 'save_agent_file': {
            const path = String(args.path);
            const text = state.files[path] ?? null;
            const problem = text === null ? `“${path}” isn't in this task's files any more.` : null;
            if (text !== args.expected) return { saved: false, file: { path, text, problem } } satisfies FileSave;
            state.files[path] = String(args.text);
            return { saved: true, file: { path, text: state.files[path], problem: null } } satisfies FileSave;
        }
        case 'agent_diff':
            return { files: state.diff, fingerprint: 'reviewed-files', viewed: { ...state.viewed[id] } } satisfies AgentDiff;
        case 'set_file_viewed': {
            const { [String(args.path)]: _, ...others } = state.viewed[id] ?? {};
            state.viewed[id] = typeof args.fingerprint === 'string' ? { ...others, [String(args.path)]: args.fingerprint } : others;
            return null;
        }
        case 'agent_dev_server':
            return { running: false, url: null, needs_restart: false, command: null, logs: [] };
        case 'action_runs':
            return Object.values(state.runs[id] ?? {}).map((output) => output.run);
        case 'action_output':
            return { ...state.runs[id]?.[String(args.actionId)] };
        case 'run_action': {
            const view = state.agents.find((candidate) => candidate.id === id);
            if (!view?.base_commit) throw "This task has no worktree yet, so there's nowhere to run this. It gets one once its agent changes something.";
            const action = state.projects.find((candidate) => candidate.id === view.project_id)?.settings.actions.find((candidate) => candidate.id === args.actionId);
            if (!action) throw "That action is no longer in the project's settings.";
            const run: ActionRun = { action_id: action.id, name: action.name, command: action.command, state: 'running', exit_code: null };
            state.runs[id] = { ...state.runs[id], [action.id]: { run, lines: [], printed: 0 } };
            emit('action-changed', { agent_id: id, run });
            actionPrints(id, action.id, `running ${action.command}`);
            return run;
        }
        case 'stop_action':
            actionPrints(id, String(args.actionId), '■ Stopped.', { state: 'stopped', exit_code: null });
            return null;
        case 'project_branches':
            return {
                default: 'origin/main',
                current: 'main',
                branches: ['main', 'develop'],
                remote: ['origin/release-2', 'origin/main', 'upstream/main'],
                repositories: ['acme/shop'],
            } satisfies Branches;
        case 'browser_status':
            return browserStatus();
        case 'install_browser':
            scenario.noBrowser = false;
            return browserStatus();
        case 'open_url':
            openOutside(String(args.url));
            return null;
        case 'open_browser_pane':
            changePage({ url: `http://127.0.0.1:8001${typeof args.url === 'string' ? args.url : '/'}` });
            drawPage(Number(args.width), Number(args.height));
            return null;
        case 'resize_browser_pane':
            drawPage(Number(args.width), Number(args.height));
            return null;
        case 'look_at_browser_pane':
            if (args.seen === pane.view.version) await new Promise<void>((done) => pane.looks.push(done));
            return { ...pane.view, image: args.frame === pane.view.frame ? null : pane.image };
        case 'inspect_browser_pane':
            return Number(args.y) > 90 ? payButton : null;
        case 'copy_from_browser_pane':
            return true;
        case 'answer_page_dialog':
            changePage({ dialog: null });
            return null;
        case 'open_terminal':
            emit('terminal-output', { agent_id: id, data: '$ ' });
            return '';
        case 'write_terminal':
            typeInShell(id, String(args.data));
            return null;
        case 'service_logs':
            return [];
        case 'list_databases':
            if (!scenario.databases) return [];
            return (args.id === 'postgres' ? ['analytics'] : ['shop', 'blog']).map((name) => ({ name, size: 4_194_304, snapshots: [] }));
        case 'check_mail_links':
            return [];
        case 'list_folders': {
            // A pretend disk: ~/code holds a repository and a folder with one inside.
            const disk: Record<string, { name: string; repository: boolean }[]> = {
                '~/code/': [
                    { name: 'shopfront', repository: true },
                    { name: 'side-projects', repository: false },
                ],
                '~/code/side-projects/': [{ name: 'game', repository: true }],
            };
            const dir = String(args.path);
            const listing = disk[dir];
            if (!listing) throw `Couldn't open ${dir}: No such file or directory`;
            const prefix = String(args.prefix).toLowerCase();
            return listing
                .filter((folder) => folder.name.toLowerCase().startsWith(prefix))
                .map((folder) => ({ ...folder, path: `/Users/me/code/${dir.slice('~/code/'.length)}${folder.name}` }));
        }
        case 'needs_setup':
            return scenario.needsSetup ?? false;
        case 'setup_status':
            return setupView();
        case 'find_projects':
            return (scenario.found ?? []).filter((found) => !state.projects.some((known) => known.path === found.path));
        case 'add_project': {
            const path = String(args.path);
            const added = project({ id: `p-${state.projects.length}`, name: path.split('/').at(-1) ?? path, path });
            state.projects = [...state.projects, added];
            return added;
        }
        case 'is_git_repository':
            // A pretend disk: folders called plain aren't repositories yet.
            return !String(args.path).includes('/plain');
        case 'choose_new_project_folder':
            return scenario.newProjectPath ?? null;
        case 'create_project': {
            const path = String(args.path).replace(/^~(?=\/|$)/, '/Users/me');
            const created = project({ id: `p-${state.projects.length}`, name: path.split('/').at(-1) ?? path, path });
            state.projects = [...state.projects, created];
            return created;
        }
        case 'add_provider_from_shell': {
            const kind = String(args.kind);
            const name = (scenario.kinds ?? []).find((candidate) => candidate.id === kind)?.name ?? kind;
            state.providers = [...state.providers, provider({ id: `from-shell-${kind}`, kind, name, key_hint: 'w0rd' })];
            return { providers: state.providers, preferences: state.preferences };
        }
        case 'add_provider': {
            // A coding CLI goes back after Claude Code, any other provider at the end.
            const added = (scenario.kinds ?? []).find((candidate) => candidate.id === args.kind);
            const fresh = provider({ id: added?.builtin ? added.id : `added-${String(args.kind)}`, kind: String(args.kind), name: added?.name ?? String(args.kind), key_hint: '' });
            state.providers = added?.builtin ? [...state.providers.slice(0, 1), fresh, ...state.providers.slice(1)] : [...state.providers, fresh];
            return { providers: state.providers, preferences: state.preferences };
        }
        case 'remove_provider':
            state.providers = state.providers.filter((known) => known.id !== args.id);
            return { providers: state.providers, preferences: state.preferences };
        case 'update_status':
            return { supported: true, current: '0.0.0-test', ready: null, downloading: state.updateDownloading, ...scenario.update } satisfies UpdateStatus;
        case 'set_coding_agents_mcp': {
            const on = Boolean(args.enabled);
            state.preferences = { ...state.preferences, coding_agents_mcp: on };
            state.codingAgents = state.codingAgents.map((client) => (client.state === 'not_installed' ? client : { ...client, state: on ? 'added' : 'not_added' }));
            return state.codingAgents;
        }
        case 'update_coding_tool':
            state.codingTools = state.codingTools.map((tool) => (tool.program === args.program ? { ...tool, version: '2.1.400', status: 'Updated to 2.1.400.' } : tool));
            return state.codingTools;
        case 'check_for_updates':
            state.updateDownloading = scenario.updateFound ?? null;
            return scenario.updateFound ?? null;
        case 'refresh_provider_models':
            return { providers: state.providers, preferences: state.preferences };
        case 'list_schedules':
            return state.schedules;
        case 'save_schedule': {
            const input = args.schedule as ScheduleInput;
            const id = input.id || `schedule-${state.schedules.length + 1}`;
            const kept = state.schedules.find((schedule) => schedule.id === id);
            const saved: ScheduleView = {
                created_at: '2026-12-18T10:00:00+01:00',
                last_run: null,
                last_error: null,
                last_agent: null,
                last_skipped: null,
                ...kept,
                ...input,
                id,
                next_run: input.on ? '2026-12-19T09:00:00+01:00' : null,
            };
            state.schedules = [...state.schedules.filter((schedule) => schedule.id !== id), saved];
            return state.schedules;
        }
        case 'delete_schedule':
            state.schedules = state.schedules.filter((schedule) => schedule.id !== args.id);
            return state.schedules;
        case 'list_triggers':
            return state.triggers;
        case 'save_trigger': {
            const input = args.trigger as TriggerInput;
            const id = input.id || `trigger-${state.triggers.length + 1}`;
            const kept = state.triggers.find((trigger) => trigger.id === id);
            const saved: TriggerView = { last_run: null, last_error: null, waiting: 0, left_alone: 0, ...kept, ...input, id };
            state.triggers = [...state.triggers.filter((trigger) => trigger.id !== id), saved];
            return state.triggers;
        }
        case 'delete_trigger':
            state.triggers = state.triggers.filter((trigger) => trigger.id !== args.id);
            return state.triggers;
        case 'set_sentry_token':
            return String(args.token).slice(-4);
        case 'run_schedule_now': {
            const schedule = state.schedules.find((candidate) => candidate.id === args.id);
            return agent({ id: 'scheduled', project_id: schedule?.project_id ?? 'shop', title: schedule?.name ?? 'Scheduled' });
        }
        case 'project_settings': {
            const project = state.projects.find((candidate) => candidate.id === args.projectId);
            return {
                settings: project?.settings,
                repo_script: false,
                repo_teardown: false,
                suggested_check: 'npm test -- --run --maxWorkers=$VIXEN_TEST_PROCESSES',
                start_snapshots: scenario.startSnapshots ?? null,
            };
        }
        case 'rename_project': {
            const project = state.projects.find((candidate) => candidate.id === args.id);
            if (project) project.name = String(args.name).trim();
            return project;
        }
        case 'project_env': {
            const project = state.projects.find((candidate) => candidate.id === args.projectId);
            return { path: `${project?.path ?? ''}/.env`, text: state.envs[String(args.projectId)] ?? null };
        }
        case 'save_project_env': {
            const key = String(args.projectId);
            if ((state.envs[key] ?? null) !== args.expected)
                throw "The .env changed since you opened it, so Vixen didn't save over it. Close the editor and open it again to see what it holds now.";
            state.envs[key] = String(args.text);
            return null;
        }
        case 'save_project_settings': {
            const project = state.projects.find((candidate) => candidate.id === args.projectId);
            if (project) project.settings = args.settings as Project['settings'];
            return project;
        }
        default:
            if (quiet.has(command)) return null;
            unhandled.push(command);
            throw new Error(`The test backend has no answer for ${command}.`);
    }
}

async function listen(event: string, handler: Handler): Promise<() => void> {
    const set = handlers.get(event) ?? new Set<Handler>();
    set.add(handler);
    handlers.set(event, set);
    return () => set.delete(handler);
}

// Inside Vixen's own window, the real backend is already there: the dev server loads this
// file for previews in a plain browser too.
const page = window as unknown as { __TAURI__?: unknown; vixenFake?: unknown; vixenScenario?: Scenario };
if (!page.__TAURI__) {
    page.__TAURI__ = { core: { invoke }, event: { listen } };
    page.vixenFake = {
        calls,
        unhandled,
        emit,
        /** Print a line of an action's run, or end it. */
        actionPrints,
        /** Change what the worktrees hold, as an agent's edits do. */
        diff: (files: FileDiff[]) => {
            state.diff = withFingerprints(files);
        },
        /** Change where a task's branch stands. */
        branch: (id: string, now: BranchState) => {
            state.branches[id] = now;
        },
        /** Write a file in the worktrees, as an agent does; null deletes it. */
        file: (path: string, text: string | null) => {
            if (text === null) delete state.files[path];
            else state.files[path] = text;
        },
        /** Change the page in the browser pane, as the page itself does. */
        page: changePage,
        /** Change what setup finds on this Mac, as signing in elsewhere does. */
        setup: (now: Partial<SetupView>) => {
            scenario.setup = { ...scenario.setup, ...now };
        },
        /** What a project's own .env holds now, or change it as another editor would. */
        env: (projectId: string, text?: string | null) => {
            if (text !== undefined) state.envs[projectId] = text;
            return state.envs[projectId] ?? null;
        },
        /** The calls of one command, oldest first. */
        callsOf: (command: string) => calls.filter((call) => call.command === command),
        /** Keep calls of `command` from finishing until `release`, as a slow one in Rust. */
        hold: (command: string) => {
            held.set(command, held.get(command) ?? []);
        },
        /** Make the next `times` calls of `command` fail with `message`, as Rust refusing them; all of them until called again with null by default. */
        /** Chrome draws the page in the browser pane this much smaller than its own points. */
        zoomPage: (zoom: number) => changePage({ zoom }),
        refuse: (command: string, message: string | null, times = Infinity) => {
            if (message) refused.set(command, { message, left: times });
            else refused.delete(command);
        },
        /** Let the oldest held call of `command` finish, holding back the rest. */
        releaseOldest: (command: string) => held.get(command)?.shift()?.(),
        /** Let held calls of `command` finish, oldest first unless `newestFirst`, as answers that cross. */
        release: (command: string, newestFirst = false) => {
            const waiting = held.get(command) ?? [];
            for (const done of newestFirst ? waiting.toReversed() : waiting) done();
            held.delete(command);
        },
    };
}
