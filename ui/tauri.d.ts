// What Tauri puts on `window` (withGlobalTauri in tauri.conf.json), as much of it as the UI uses.
interface Window {
    __TAURI__: {
        core: {
            invoke: <T = unknown>(command: string, args?: Record<string, unknown> | Uint8Array, options?: { headers: Record<string, string> }) => Promise<T>;
        };
        event: {
            listen: <T>(event: string, handler: (event: { payload: T }) => void) => Promise<() => void>;
        };
    };
}
