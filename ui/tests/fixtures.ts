// Whole objects of the shapes Rust sends, for tests: each test names only the fields it is about.

import type { LanguageView } from '../rust/LanguageView.ts';
import type { VersionView } from '../rust/VersionView.ts';
import type { AgentView } from '../rust/AgentView.ts';
import type { ArchivedTask } from '../rust/ArchivedTask.ts';
import type { CodingToolView } from '../rust/CodingToolView.ts';
import type { Entry } from '../rust/Entry.ts';
import type { FileDiff } from '../rust/FileDiff.ts';
import type { Kind } from '../rust/Kind.ts';
import type { Model } from '../rust/Model.ts';
import type { Project } from '../rust/Project.ts';
import type { Provider } from '../rust/Provider.ts';
import type { BranchState } from '../rust/BranchState.ts';
import type { PullRequestStatus } from '../rust/PullRequestStatus.ts';
import type { SearchService } from '../rust/SearchService.ts';
import type { Watch } from '../rust/Watch.ts';

export function agent(fields: Partial<AgentView> = {}): AgentView {
    return {
        pending_permissions: 0,
        running: false,
        summarizing: false,
        dev_server: false,
        app_url: null,
        app_needs_restart: false,
        waits_to_continue: false,
        runtime: null,
        id: 'agent',
        parent_id: null,
        forked_from: null,
        side_of: null,
        role: 'solo',
        reports: false,
        unreported: false,
        after: null,
        project_id: 'project',
        title: 'A task',
        branch: 'vixen/a-task',
        worktree: '/worktrees/a-task',
        base_branch: 'main',
        start_from: null,
        existing_branch: false,
        base_commit: '',
        looking: false,
        session_id: null,
        status: 'idle',
        error: null,
        cost_usd: 0,
        tokens: { input: 0, cache_read: 0, cache_write: 0, output: 0 },
        context: null,
        code_map_saved: { tokens: 0, cost_usd: 0 },
        unseen: false,
        pinned: false,
        on_hold: null,
        archived: null,
        choice: null,
        model: null,
        session_runtime: null,
        effort: null,
        permission_mode: null,
        pull_request: null,
        env: { port: null, database: null, redis_db: null, mail_user: null, changed: [] },
        changed_files: [],
        behind: 0,
        base_files: [],
        base_conflicts: null,
        newest_base: '',
        conflicts: {},
        checkpoints: [],
        ratings: [],
        instruction_offer: null,
        note: null,
        interrupted: false,
        limit_wait: null,
        claude_account: null,
        budget_usd: null,
        pull_request_watch: { state: '', seen: [], status: null, error: null, fix_sent: false, merge_sent: false, missed: [] },
        merged: false,
        closes: null,
        check: { failures: 0 },
        merge_when_ready: { on: false, review: false, rounds: 0, reviewer: null },
        stacked_on: null,
        created_at: '2026-12-15T09:00:00+01:00',
        updated_at: '2026-12-15T09:00:00+01:00',
        ...fields,
    };
}

export function archivedTask(fields: Partial<ArchivedTask> = {}): ArchivedTask {
    const {
        pending_permissions: _permissions,
        running: _running,
        summarizing: _summarizing,
        dev_server: _devServer,
        app_url: _appUrl,
        app_needs_restart: _appNeedsRestart,
        waits_to_continue: _waits,
        runtime: _runtime,
        ...task
    } = agent();
    return {
        ...task,
        archived: { at: '2026-12-16T09:00:00+01:00', work: null },
        base_commit: 'abc',
        created_at: '2026-01-05T09:00:00+01:00',
        text: '',
        branch_exists: true,
        with_its_task: false,
        ...fields,
    };
}

export function project(fields: Partial<Project> = {}): Project {
    return {
        id: 'project',
        name: 'project',
        path: '/code/project',
        base_branch: 'main',
        settings: {
            copy_files: [],
            copy_folders: [],
            setup_script: '',
            teardown_script: '',
            own_database: false,
            start_snapshot: null,
            dev_command: '',
            auto_start_dev_server: null,
            clone_build_output: true,
            rules: { allow: [], deny: [] },
            check_command: '',
            check_tries: 3,
            merge_method: '',
            languages: {},
            actions: [],
            defaults: { model: null, effort: null, permission_mode: null, agent_budget: null, instructions: '', branch_prefix: null },
        },
        ...fields,
    };
}

export function codingTool(fields: Partial<CodingToolView> = {}): CodingToolView {
    return { name: 'Codex', program: 'codex', standing: 'ready', version: '0.46.0', status: 'Updates with npm.', checked_at: null, ...fields };
}

export function fileDiff(fields: Partial<FileDiff> = {}): FileDiff {
    return { path: 'file.txt', old_path: null, status: 'modified', binary: false, additions: 0, deletions: 0, hunks: [], fingerprint: '', ...fields };
}

export function tool(name: string, image?: string): Entry {
    return { kind: 'tool', id: name, name, summary: name, input: null, output: null, is_error: false, ...(image ? { image } : {}) };
}

/** A task with the open pull request #7, as `status` says GitHub described it a moment ago. */
export function withPullRequest(fields: Partial<AgentView> = {}, status: Partial<PullRequestStatus> = {}, watch: Partial<Watch> = {}): AgentView {
    const url = 'https://github.com/acme/shop/pull/7';
    const read = { url, head: 'abc', base: 'main', draft: false, checks: [], review: null, conflicts: null, settled: true, read_at: new Date().toISOString(), ...status };
    return agent({
        base_commit: 'abc',
        pull_request: url,
        pull_request_watch: { state: 'OPEN', seen: [], status: read, error: null, fix_sent: false, merge_sent: false, missed: [], ...watch },
        ...fields,
    });
}

/** Where a task's branch stands: all of it pushed, at the commit `withPullRequest` was read for. */
export function branch(fields: Partial<BranchState> = {}): BranchState {
    return { head: 'abc', to_commit: 0, to_push: 0, ahead: 1, pull_requests: true, busy: false, merge_method: 'automatic', ...fields };
}

/** A tool call with what the conversation shows of it; `output` null while it runs. */
export function call(name: string, summary: string, output: string | null = null): Entry {
    return { kind: 'tool', id: `${name}:${summary}`, name, summary, input: null, output, is_error: false };
}

/** A thought: empty text when the provider kept it hidden. */
export function thought(text = '', fields: { duration_ms?: number; live?: boolean } = {}): Entry {
    return { kind: 'thinking', text, duration_ms: 0, live: false, ...fields };
}

export function permission(): Entry {
    return { kind: 'permission', request_id: 'request', tool_name: 'Bash', summary: 'ls', input: null, decision: null };
}

export function model(id: string, name = ''): Model {
    return { id, name, custom: false };
}

export function kind(fields: Partial<Kind> & Pick<Kind, 'id' | 'name' | 'auth' | 'api'>): Kind {
    return {
        default_base_url: '',
        models_path: '',
        listing: 'data',
        key_url: '',
        chat_path: '',
        needs_base_url: false,
        builtin: false,
        seeds: [],
        ...fields,
    };
}

export function provider(fields: Partial<Provider> = {}): Provider {
    return {
        id: 'p',
        kind: 'openrouter',
        name: 'OpenRouter',
        base_url: '',
        enabled: true,
        available: [],
        models: [],
        key_hint: 'abcd',
        refreshed_at: null,
        ...fields,
    };
}

/** A version of a language on this Mac, which Homebrew installed unless told otherwise. */
export function languageVersion(change: Partial<VersionView> = {}): VersionView {
    return {
        id: 'homebrew:22',
        version: '22.14.0',
        source: 'Homebrew',
        path: '/opt/homebrew/opt/node@22/bin',
        managed: true,
        update: null,
        moves_to: null,
        dropped: false,
        drops_on: null,
        used_by: [],
        job: null,
        ...change,
    };
}

/** A language in the Services view, with nothing on this Mac and nothing to install. */
export function language(id: string, name: string, change: Partial<LanguageView> = {}): LanguageView {
    return { id, name, versions: [], available: [], ...change };
}

export function searchService(id: string, name: string, keyHint = ''): SearchService {
    return { id, name, key_url: '', key_hint: keyHint };
}
