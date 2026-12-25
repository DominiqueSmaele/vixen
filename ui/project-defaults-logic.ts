// What a project picks for its own agents instead of the Settings page: the menus its settings
// offer, and what a new agent of it starts with. `agents/project_defaults.rs` holds the same rules.

import type { ModelChoice } from './rust/ModelChoice';
import type { ProjectDefaults } from './rust/ProjectDefaults';
import * as Settings from './settings-logic.ts';

/** The menu value that follows the Settings page. Empty can't be it: that's a pick, such as no limit. */
export const FOLLOW = 'settings';

const followed = { value: FOLLOW, label: 'As in Settings' };

/** What agents start with when nothing is picked for them; the model as a choice value. */
export type AgentDefaults = { model: string; effort: string; permission: string; budget: string };

type Groups = ReturnType<typeof Settings.modelChoices>;

/** The menu value for a saved pick. */
export function menuValue(saved: string | null | undefined): string {
    return saved ?? FOLLOW;
}

/** The pick to save for a menu value. */
export function pickOf(value: string): string | null {
    return value === FOLLOW ? null : value;
}

export function modelMenuValue(saved: ModelChoice | null | undefined): string {
    return saved ? Settings.choiceValue(saved) : FOLLOW;
}

export function modelPickOf(value: string): ModelChoice | null {
    return value === FOLLOW ? null : Settings.parseChoice(value);
}

/** The label of a model agents start on by default; one that isn't offered now says so. */
export function defaultLabel(value: string, groups: Groups): string {
    const { provider, model } = Settings.parseChoice(value);
    const known = Settings.choiceLabel(value, groups);
    if (known) return known;
    return provider === Settings.CLAUDE_CODE && !model ? 'Claude Code default' : `${model || 'Default'} (unavailable)`;
}

/** The models a project can pick. Its saved one stays in the list, so saving the rest keeps it. */
export function modelOptions(groups: Groups, saved: ModelChoice | null | undefined): { value: string; label: string }[] {
    const offered = groups.flatMap((group) => group.options.map(({ value }) => ({ value, label: defaultLabel(value, groups) })));
    const own = modelMenuValue(saved);
    const missing = saved && !offered.some((option) => option.value === own) ? [{ value: own, label: defaultLabel(own, groups) }] : [];
    return [followed, ...missing, ...offered];
}

export const effortOptions = [followed, ...Settings.efforts.map(({ value, label }) => ({ value, label: value ? label : 'The model decides' }))];
export const permissionOptions = [followed, ...Settings.permissionModes.map(({ value, label }) => ({ value, label }))];
export const budgetOptions = [followed, ...Settings.projectBudgets];
/** Whether branches start as Settings says, or with a prefix of the project's own, which may be empty. */
export const prefixOptions = [followed, { value: 'own', label: 'Its own' }];

/** What agents of a project start with: its own picks, else what `settings` says. */
export function defaultsIn(settings: AgentDefaults, own: ProjectDefaults | null | undefined, groups: Groups): AgentDefaults {
    // Rust runs a pick whose provider is gone on the Settings default.
    const runs = (choice: ModelChoice) => groups.some((group) => group.provider === choice.provider) || Settings.isCodingCli(choice.provider);
    return {
        model: own?.model && runs(own.model) ? Settings.choiceValue(own.model) : settings.model,
        effort: own?.effort ?? settings.effort,
        permission: own?.permission_mode ?? settings.permission,
        budget: own?.agent_budget ?? settings.budget,
    };
}
