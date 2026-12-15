// Pure helpers for the sidebar's footer and the Settings page: no DOM, no Tauri, so Node can test them.
((root, factory) => {
    const api = factory();
    if (typeof module === 'object' && module.exports) {
        module.exports = api;
    } else {
        root.SettingsLogic = api;
    }
})(typeof self !== 'undefined' ? self : this, () => {
    const appearances = [
        { value: 'system', label: 'System' },
        { value: 'light', label: 'Light' },
        { value: 'dark', label: 'Dark' },
    ];

    /** The built-in provider: agents run with however Claude Code is signed in. */
    const CLAUDE_CODE = 'claude_code';

    const permissionModes = [
        { value: 'auto', label: 'Auto', help: 'The agent decides what is safe to run and only asks for risky actions.' },
        { value: 'acceptEdits', label: 'Accept edits', help: 'File edits go through. Commands and other tools ask you first.' },
        { value: 'default', label: 'Ask first', help: 'Every edit and command waits for your approval.' },
    ];

    const claudeCodeTools = [
        { value: 'own', label: 'Its own', help: 'Claude Code agents use Claude Code’s own tools and permission rules.' },
        {
            value: 'vixen',
            label: 'Vixen’s',
            help: 'Claude Code agents use Vixen’s tools, the same ones agents on other providers use, and Vixen decides what asks you first.',
        },
    ];

    /** The help line under the Claude Code tools choice. */
    function claudeCodeToolsHelp(value) {
        return claudeCodeTools.find((option) => option.value === value)?.help ?? claudeCodeTools[0].help;
    }

    const efforts = [
        { value: '', label: 'Default', help: 'The model decides how much to think.' },
        { value: 'low', label: 'Low', help: 'Quick answers, the least thinking. Fastest and cheapest.' },
        { value: 'medium', label: 'Medium', help: 'Some thinking: a balance for everyday tasks.' },
        { value: 'high', label: 'High', help: 'Thinks things through before acting.' },
        { value: 'xhigh', label: 'Extra high', help: 'Thinks harder for tricky changes. Uses more of your limits.' },
        { value: 'max', label: 'Max', help: 'As much thinking as the model allows. Slowest, and uses the most of your limits.' },
    ];

    const maxAgents = [{ value: '', label: 'No limit' }, ...['1', '2', '3', '4', '5', '6', '8', '10'].map((value) => ({ value, label: value }))];

    /** A template's prompt in one short line. */
    function templatePreview(text) {
        const line = text.replace(/\s+/g, ' ').trim();
        return line.length > 90 ? `${line.slice(0, 89).trimEnd()}…` : line;
    }

    const agentBudgets = [{ value: '', label: 'No limit' }, ...['1', '5', '20', '50'].map((value) => ({ value, label: `$${value}` }))];

    function agentBudgetHelp(value) {
        return value
            ? `An agent stops once it has spent $${value} in all, and asks before it goes on. Raise it for one agent from its status line.`
            : 'Agents spend what their work takes.';
    }

    function maxAgentsHelp(value) {
        return value
            ? `At most ${value} ${value === '1' ? 'agent works' : 'agents work'} at a time. New tasks wait in the queue and start, oldest first, when one finishes.`
            : 'Every task starts right away. Set a limit to queue tasks instead, so they start when one finishes.';
    }

    /** The web search menu: off, then each service. */
    function webSearchOptions(services) {
        return [{ value: '', label: 'Off' }, ...services.map((service) => ({ value: service.id, label: service.name }))];
    }

    /** What the web search row says, for the chosen service and whether it has a key. */
    function webSearchHelp(chosen, services) {
        const native = 'Agents on Anthropic’s API use Anthropic’s own search.';
        const service = services.find((candidate) => candidate.id === chosen);
        if (!service) return `Agents can read web pages. Pick a service to let them search too. ${native}`;
        if (!service.key_hint) return `Paste your ${service.name} key to turn search on.`;
        return `Agents search with ${service.name}. ${native}`;
    }

    function effortHelp(value) {
        const help = efforts.find((effort) => effort.value === value)?.help ?? '';
        return help;
    }

    // ---- Claude plan usage -------------------------------------------------------

    /** "2 h 14 min", "3 d 4 h", "12 min": how long until a window resets. */
    function formatResetIn(seconds) {
        const minutes = Math.max(1, Math.round(seconds / 60));
        if (minutes < 60) return `${minutes} min`;
        const hours = Math.floor(minutes / 60);
        if (hours < 24) return minutes % 60 ? `${hours} h ${minutes % 60} min` : `${hours} h`;
        const days = Math.floor(hours / 24);
        return hours % 24 ? `${days} d ${hours % 24} h` : `${days} d`;
    }

    /**
     * The session and weekly meters for the sidebar's footer. A window whose reset time has passed
     * starts again from zero. Returns [] until Claude Code has reported usage.
     */
    function usageMeters(usage, nowSeconds) {
        const windows = [
            ['session', 'Session', usage?.session],
            ['weekly', 'Week', usage?.weekly],
        ];
        return windows
            .filter(([, , window]) => window)
            .map(([id, label, window]) => {
                const reset = window.resets_at <= nowSeconds;
                const percent = reset ? 0 : Math.round(window.utilization * 100);
                const tone = reset ? 'ok' : window.status === 'rejected' || percent >= 90 ? 'error' : window.status === 'allowed_warning' || percent >= 75 ? 'warning' : 'ok';
                const resetText = reset ? 'Reset since the last report' : `Resets in ${formatResetIn(window.resets_at - nowSeconds)}`;
                return { id, label, percent, tone, resetText };
            });
    }

    /**
     * What the footer's usage ring shows: how full the session is (or the only window
     * reported), in the most worrying tone of either window. Null without a report.
     */
    function usageRing(meters) {
        if (!meters.length) return null;
        const rank = { ok: 0, warning: 1, error: 2 };
        const tone = meters.map((item) => item.tone).reduce((worst, tone) => (rank[tone] > rank[worst] ? tone : worst), 'ok');
        const shown = meters.find((item) => item.id === 'session') ?? meters[0];
        return { percent: shown.percent, tone };
    }

    /** The text for a count badge: nothing for zero, and 99+ when it gets silly. */
    function badgeText(count) {
        if (!count || count < 0) return '';
        return count > 99 ? '99+' : String(count);
    }

    /** How the mail catcher is doing, for the sidebar and the Settings page. */
    function smtpStatus(smtp) {
        if (smtp?.running) return { tone: 'ok', label: `Catching mail on 127.0.0.1:${smtp.port}`, detail: '' };
        if (smtp?.error) return { tone: 'error', label: `Port ${smtp.port} isn't available`, detail: smtp.error };
        return { tone: 'pending', label: 'Starting the mail catcher…', detail: '' };
    }

    function soundLabel(sound) {
        return sound ? sound : 'None';
    }

    function permissionHelp(mode) {
        return permissionModes.find((option) => option.value === mode)?.help ?? '';
    }

    /** A copy of the preferences with one value changed. */
    function withPreference(preferences, key, value) {
        if (!(key in preferences)) throw new Error(`Unknown preference: ${key}`);
        return { ...preferences, [key]: value };
    }

    /** A valid SMTP port, or null. Ports below 1024 need root on macOS. */
    function parsePort(value) {
        const text = String(value ?? '').trim();
        if (!/^\d+$/.test(text)) return null;
        const port = Number(text);
        return port >= 1024 && port <= 65535 ? port : null;
    }

    // ---- Settings sub-navigation ------------------------------------------------

    const sections = [
        { id: 'general', label: 'General' },
        { id: 'agents', label: 'Agents' },
        { id: 'providers', label: 'AI providers' },
        { id: 'notifications', label: 'Notifications' },
        { id: 'mail', label: 'Mail' },
        { id: 'storage', label: 'Storage' },
    ];

    /** A known section, or the first one. */
    function sectionOrDefault(id) {
        return sections.some((section) => section.id === id) ? id : sections[0].id;
    }

    // ---- Models and versions ----------------------------------------------------

    // Trailing parts that mark a dated snapshot or a tag rather than a different model.
    const versionSuffixes = [
        /^([^:]+):[^:/]+$/, // Ollama and OpenRouter tags: llama3.2:1b, deepseek-r1:free (not ft:gpt-4o:org:id)
        /-latest$/,
        /-(?:preview|exp|experimental)$/,
        /-\d{4}-\d{2}-\d{2}$/, // gpt-4o-2024-08-06
        /-\d{8}$/, // claude-opus-4-5-20251101
        /-\d{2}-\d{2}$/, // gemini-2.5-pro-preview-05-06
        /-\d{3,4}$/, // gemini-1.5-pro-002, gpt-4-0613, mistral-large-2411
    ];

    /** The model a version belongs to: claude-opus-4-5-20251101 → claude-opus-4-5. */
    function baseModelId(id) {
        let base = String(id);
        for (let changed = true; changed; ) {
            changed = false;
            for (const suffix of versionSuffixes) {
                const next = base.replace(suffix, (_match, kept) => (typeof kept === 'string' ? kept : ''));
                if (next !== base && next.length > 1) {
                    base = next;
                    changed = true;
                }
            }
        }
        return base;
    }

    /**
     * Models grouped by the model they're a version of, in order. Each group has its
     * `base` id, a `label`, and `versions`, the plain alias first, then newest first.
     */
    function modelGroups(models) {
        const groups = new Map();
        for (const model of models) {
            const base = baseModelId(model.id);
            if (!groups.has(base)) groups.set(base, []);
            groups.get(base).push(model);
        }
        return [...groups.entries()]
            .map(([base, versions]) => {
                versions.sort((a, b) => (a.id === base ? -1 : b.id === base ? 1 : b.id.localeCompare(a.id)));
                const head = versions.find((model) => model.id === base) ?? versions[0];
                return { base, label: head.name || base, versions };
            })
            .sort((a, b) => a.base.localeCompare(b.base));
    }

    /** Models whose id or name contains every word of the query. */
    function filterModels(models, query) {
        const words = String(query ?? '')
            .toLowerCase()
            .split(/\s+/)
            .filter(Boolean);
        if (!words.length) return models;
        return models.filter((model) => {
            const text = `${model.id} ${model.name ?? ''}`.toLowerCase();
            return words.every((word) => text.includes(word));
        });
    }

    /** On, off or mixed: how a checkbox for a group of versions should look. */
    function groupState(group, enabled) {
        const on = group.versions.filter((model) => enabled.includes(model.id)).length;
        return on === 0 ? 'off' : on === group.versions.length ? 'on' : 'mixed';
    }

    /** The enabled list with a group's versions all switched on or all off, keeping the order. */
    function withGroup(enabled, group, on) {
        const ids = group.versions.map((model) => model.id);
        const rest = enabled.filter((id) => !ids.includes(id));
        return on ? [...rest, ...ids] : rest;
    }

    function withModel(enabled, id, on) {
        const rest = enabled.filter((other) => other !== id);
        return on ? [...rest, id] : rest;
    }

    // ---- Providers --------------------------------------------------------------

    function kindOf(provider, kinds) {
        return kinds.find((kind) => kind.id === provider.kind) ?? { id: provider.kind, name: provider.kind, auth: 'bearer', api: null };
    }

    /** The provider can't be used without a key. */
    function needsKey(kind) {
        return kind.auth !== 'none' && kind.auth !== 'optional_bearer';
    }

    /** The provider can be given a key (Ollama's is optional: only its cloud needs one). */
    function takesKey(kind) {
        return kind.auth !== 'none';
    }

    /** Every known provider runs agents: Claude Code itself, Vixen's engine for the rest. */
    function agentsCanUse(kind) {
        return Boolean(kind.api);
    }

    /** What the provider card's status says. */
    function providerStatus(provider, kind) {
        if (!provider.enabled) return { tone: 'off', label: 'Off' };
        if (needsKey(kind) && !provider.key_hint) return { tone: 'warning', label: 'Needs an API key' };
        const count = provider.models.length;
        return { tone: 'ok', label: count === 1 ? '1 model on' : `${count} models on` };
    }

    const choiceSeparator = '|';

    /** Older settings and agents saved Claude Code's sign-in as an empty provider. */
    function choiceValue(choice) {
        return `${choice?.provider || CLAUDE_CODE}${choiceSeparator}${choice?.model ?? ''}`;
    }

    function parseChoice(value) {
        const text = String(value ?? '');
        const at = text.indexOf(choiceSeparator);
        return at < 0 ? { provider: '', model: text } : { provider: text.slice(0, at), model: text.slice(at + 1) };
    }

    /**
     * Everything an agent can run on, grouped by provider in the order of the Settings page
     * (Claude Code first): every switched-on provider that has its key.
     * Claude Code also offers "Default": whatever Claude Code itself is set to.
     */
    function modelChoices(providers, kinds) {
        const groups = [];
        for (const provider of providers ?? []) {
            const kind = kindOf(provider, kinds);
            const builtin = provider.id === CLAUDE_CODE;
            if (!provider.enabled || !agentsCanUse(kind) || (needsKey(kind) && !provider.key_hint) || (!builtin && !provider.models.length)) continue;
            const names = new Map(provider.available.map((model) => [model.id, model.name]));
            // Claude Code keeps its Settings order (Opus, Sonnet, Haiku); long lists read better sorted.
            const ids = builtin ? provider.models : [...provider.models].sort((a, b) => a.localeCompare(b));
            const options = ids.map((id) => ({ value: choiceValue({ provider: provider.id, model: id }), label: names.get(id) || id, model: id }));
            if (builtin) options.unshift({ value: choiceValue({ provider: CLAUDE_CODE, model: '' }), label: 'Default', model: '' });
            groups.push({ provider: provider.id, label: provider.name, options });
        }
        return groups;
    }

    /**
     * The choices that can continue a conversation: Claude Code's models for one in
     * Claude Code ('claude_code'), every other provider's for one in Vixen's engine
     * ('engine'), and everything before the agent's first reply (null).
     */
    function choicesForRuntime(groups, runtime) {
        if (runtime === 'claude_code') return groups.filter((group) => group.provider === CLAUDE_CODE);
        if (runtime === 'engine') return groups.filter((group) => group.provider !== CLAUDE_CODE);
        return groups;
    }

    /** The label for a choice, such as "GPT-5 · OpenRouter", or null if it isn't offered. */
    function choiceLabel(value, groups) {
        for (const group of groups) {
            const option = group.options.find((candidate) => candidate.value === value);
            if (option) return group.provider === CLAUDE_CODE && !option.model ? `${group.label} default` : `${option.label} · ${group.label}`;
        }
        return null;
    }

    return {
        appearances,
        efforts,
        webSearchOptions,
        webSearchHelp,
        effortHelp,
        formatResetIn,
        usageMeters,
        usageRing,
        CLAUDE_CODE,
        permissionModes,
        claudeCodeTools,
        claudeCodeToolsHelp,
        maxAgents,
        maxAgentsHelp,
        agentBudgets,
        agentBudgetHelp,
        templatePreview,
        badgeText,
        smtpStatus,
        soundLabel,
        permissionHelp,
        withPreference,
        parsePort,
        sections,
        sectionOrDefault,
        baseModelId,
        modelGroups,
        filterModels,
        groupState,
        withGroup,
        withModel,
        kindOf,
        needsKey,
        takesKey,
        agentsCanUse,
        providerStatus,
        choiceValue,
        parseChoice,
        modelChoices,
        choicesForRuntime,
        choiceLabel,
    };
});
