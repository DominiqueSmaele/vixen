// Pure helpers for the Services view: no DOM, no Tauri, so they can be tested without a browser.
import type { ServiceView } from './rust/ServiceView.ts';

/** Whether the service is an older version added beside the usual one, which can be removed. */
function isAddedVersion(service: ServiceView): boolean {
    return service.id !== service.kind;
}

/** The versions that can still be added beside `service`, as their id and a menu label. */
function versionChoices(service: ServiceView): { id: string; label: string }[] {
    return service.addable.map((version) => ({ id: `${service.kind}@${version}`, label: `Add ${service.name} ${version}` }));
}

/** A version as people know it: Homebrew's rebuild suffix dropped, so 9.5.0_1 reads 9.5.0. */
function shownVersion(version: string): string {
    return version.replace(/_\d+$/, '');
}

/** Whether the service runs, or is about to. */
function isOn(service: ServiceView): boolean {
    return ['running', 'starting'].includes(service.status.state);
}

/** Whether Start all starts it. */
function canStart(service: ServiceView): boolean {
    return service.installed && ['stopped', 'error'].includes(service.status.state);
}

/** How many of the installed services run, under the page's title. */
function servicesSummary(services: ServiceView[]): string {
    const installed = services.filter((service) => service.installed);
    if (!installed.length) return 'Install a service to use it in your apps.';
    const running = installed.filter((service) => service.status.state === 'running').length;
    return `${running} of ${installed.length} running`;
}

export { canStart, isAddedVersion, isOn, servicesSummary, shownVersion, versionChoices };
