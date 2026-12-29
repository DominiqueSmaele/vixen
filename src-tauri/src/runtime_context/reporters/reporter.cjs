'use strict';

// Vixen's runtime reporter for Node apps. Vixen's dev server loads it into every Node process
// of a task's app (through `NODE_OPTIONS=--require`), while "Runtime context" is on in Vixen's
// settings. For each request an HTTP server answers, it gathers what the app did (database
// queries through pg, mysql2 or better-sqlite3, console output, BullMQ jobs, outgoing HTTP
// calls with fetch or http) and, once the response is sent, sends that to Vixen.
//
// It never changes what the app does: everything it does is wrapped so that a failure here,
// or Vixen not answering, leaves the request as it was. It sends at most once per request, to
// 127.0.0.1, and gives up after a second.

(() => {
    const address = process.env.VIXEN_RUNTIME_URL;
    const token = process.env.VIXEN_RUNTIME_TOKEN;
    if (!address || !token || globalThis.__vixenRuntimeReporter) {
        return;
    }
    globalThis.__vixenRuntimeReporter = true;

    /** At most this many entries of each kind per request; the rest are only counted. */
    const MAX_ITEMS = 200;
    /** Longer text is cut to this many characters. */
    const MAX_TEXT = 4000;
    /** How long sending to Vixen may take, in milliseconds. */
    const SEND_TIMEOUT = 1000;
    /** Answers that are files a page loads, not the app's own work. */
    const ASSET = /^(text\/css|(application|text)\/javascript|image\/|font\/|audio\/|video\/|application\/(wasm|json\+map|font|octet-stream))/;

    let target;
    try {
        target = new URL(address);
    } catch {
        return;
    }
    const http = require('http');
    const https = require('https');
    const util = require('util');
    const { AsyncLocalStorage } = require('async_hooks');
    const current = new AsyncLocalStorage();
    const sendRequest = http.request;

    const ignore = (run) => {
        try {
            return run();
        } catch {
            return undefined;
        }
    };
    const text = (value) => {
        const string = typeof value === 'string' ? value : String(value);
        return string.length > MAX_TEXT ? `${string.slice(0, MAX_TEXT).replace(/[\uD800-\uDBFF]$/, '')}…` : string;
    };
    const elapsed = (started) => Math.round((performance.now() - started) * 100) / 100;
    const add = (report, kind, entry) => {
        if (!report || report.done) {
            return;
        }
        if (report[kind].length >= MAX_ITEMS) {
            report.left_out++;
            return;
        }
        report[kind].push(entry);
    };

    function send(report) {
        ignore(() => {
            const body = JSON.stringify(report);
            const request = sendRequest({
                host: target.hostname,
                port: target.port,
                path: target.pathname,
                method: 'POST',
                headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json', 'content-length': Buffer.byteLength(body) },
                timeout: SEND_TIMEOUT,
            });
            request.on('error', () => {});
            request.on('timeout', () => request.destroy());
            request.on('response', (response) => response.resume());
            request.end(body);
        });
    }

    // ---- Requests ----------------------------------------------------------------------

    function begin(request) {
        return {
            kind: 'request',
            method: String(request.method || 'GET'),
            url: text(request.url || '/'),
            route: '',
            queries: [],
            logs: [],
            jobs: [],
            dumps: [],
            http: [],
            left_out: 0,
            started: performance.now(),
            done: false,
        };
    }

    function finish(report, request, response) {
        if (report.done) {
            return;
        }
        report.done = true;
        ignore(() => {
            const status = response.statusCode;
            // Headers passed to writeHead aren't in getHeader; the head as sent has them all.
            const sent = /\r\ncontent-type:\s*([^\r\n]*)/i.exec(String(response._header || ''));
            const type = String(response.getHeader('content-type') || (sent ? sent[1] : ''));
            const quiet = ['queries', 'logs', 'jobs', 'dumps', 'http'].every((kind) => report[kind].length === 0);
            // A file the page loads, served fine, says nothing about the app.
            if (quiet && status < 400 && ASSET.test(type)) {
                return;
            }
            const route = request.route && request.route.path ? `${request.baseUrl || ''}${request.route.path}` : '';
            const { started, done, ...fields } = report;
            current.exit(() => send({ ...fields, status, route: text(route), duration_ms: elapsed(started) }));
        });
    }

    function watchServer(Server) {
        const emit = Server.prototype.emit;
        Server.prototype.emit = function (event, request, response) {
            if (event !== 'request' || !response || current.getStore()) {
                return emit.apply(this, arguments);
            }
            const report = ignore(() => begin(request));
            if (!report) {
                return emit.apply(this, arguments);
            }
            ignore(() => {
                response.once('finish', () => finish(report, request, response));
                response.once('close', () => finish(report, request, response));
            });
            return current.run(report, () => emit.apply(this, arguments));
        };
    }
    ignore(() => watchServer(http.Server));
    ignore(() => watchServer(https.Server));

    // ---- Console -----------------------------------------------------------------------

    for (const [method, level, kind] of [
        ['log', 'info', 'logs'],
        ['info', 'info', 'logs'],
        ['debug', 'debug', 'logs'],
        ['warn', 'warning', 'logs'],
        ['error', 'error', 'logs'],
        ['dir', '', 'dumps'],
        ['table', '', 'dumps'],
    ]) {
        const original = console[method];
        if (typeof original !== 'function') {
            continue;
        }
        console[method] = function (...values) {
            const report = current.getStore();
            if (report) {
                ignore(() => {
                    const said = text(method === 'dir' || method === 'table' ? util.inspect(values[0], { depth: 6 }) : util.format(...values));
                    add(report, kind, kind === 'logs' ? { level, message: said, context: '' } : { text: said, source: '' });
                });
            }
            return original.apply(this, values);
        };
    }

    // ---- Outgoing HTTP: fetch (undici) and the http module ----------------------------

    ignore(() => {
        const channels = require('diagnostics_channel');
        const calls = new WeakMap();
        const subscribe = (name, listener) => ignore(() => channels.channel(name).subscribe((message) => ignore(() => listener(message))));

        subscribe('undici:request:create', ({ request }) => {
            const report = current.getStore();
            // Sending to Vixen happens outside any request, so it's never recorded.
            if (!report) {
                return;
            }
            const call = { method: String(request.method), url: text(`${request.origin}${request.path}`), status: null, duration_ms: null, error: '' };
            calls.set(request, { report, call, started: performance.now() });
            add(report, 'http', call);
        });
        subscribe('undici:request:headers', ({ request, response }) => {
            const found = calls.get(request);
            if (found) {
                found.call.status = response.statusCode;
                found.call.duration_ms = elapsed(found.started);
            }
        });
        subscribe('undici:request:error', ({ request, error }) => {
            const found = calls.get(request);
            if (found) {
                found.call.error = text(error && error.message ? error.message : 'The request failed.');
            }
        });
        subscribe('http.client.request.start', ({ request }) => {
            const report = current.getStore();
            if (!report) {
                return;
            }
            const host = ignore(() => request.getHeader('host')) || ignore(() => request.host) || '';
            const call = { method: String(request.method), url: text(`${request.protocol || 'http:'}//${host}${request.path}`), status: null, duration_ms: null, error: '' };
            const started = performance.now();
            add(report, 'http', call);
            request.once('response', (response) => {
                call.status = response.statusCode;
                call.duration_ms = elapsed(started);
            });
            request.once('error', (error) => {
                call.error = text(error && error.message ? error.message : 'The request failed.');
            });
        });
    });

    // ---- Databases and queues, as the app loads them ----------------------------------

    const patched = new WeakSet();

    /** Wrap `owner[name]` so each call records a query, timed until its promise or callback settles. */
    function timeQueries(owner, name, connection, sqlOf) {
        const original = owner && owner[name];
        if (typeof original !== 'function' || patched.has(original)) {
            return;
        }
        const wrapped = function (...args) {
            const report = current.getStore();
            if (!report) {
                return original.apply(this, args);
            }
            const query = ignore(() => ({ sql: text(sqlOf.call(this, args)), duration_ms: null, connection }));
            if (query) {
                add(report, 'queries', query);
            }
            const started = performance.now();
            const settle = () => {
                if (query) {
                    query.duration_ms = elapsed(started);
                }
            };
            const last = args.length - 1;
            if (last >= 0 && typeof args[last] === 'function') {
                const callback = args[last];
                args[last] = function () {
                    settle();
                    return callback.apply(this, arguments);
                };
            }
            const result = original.apply(this, args);
            if (result && typeof result.then === 'function' && typeof result.finally === 'function') {
                ignore(() => result.then(settle, settle));
            } else if (!(last >= 0 && typeof args[last] === 'function')) {
                settle();
            }
            return result;
        };
        patched.add(wrapped);
        owner[name] = wrapped;
    }

    const sqlText = (args) => {
        const first = args[0];
        return typeof first === 'string' ? first : first && (first.text || first.sql) ? first.text || first.sql : util.inspect(first);
    };

    function watchModule(exported) {
        if (!exported || (typeof exported !== 'object' && typeof exported !== 'function')) {
            return;
        }
        // pg
        if (exported.Client && exported.Pool && exported.Client.prototype && typeof exported.Client.prototype.query === 'function') {
            timeQueries(exported.Client.prototype, 'query', 'pg', sqlText);
        }
        // mysql2
        if (exported.Connection && exported.Connection.prototype && typeof exported.Connection.prototype.execute === 'function') {
            timeQueries(exported.Connection.prototype, 'query', 'mysql', sqlText);
            timeQueries(exported.Connection.prototype, 'execute', 'mysql', sqlText);
        }
        // better-sqlite3: statements share one prototype, found on the first one prepared.
        if (typeof exported === 'function' && exported.prototype && typeof exported.prototype.prepare === 'function' && typeof exported.prototype.pragma === 'function') {
            const prepare = exported.prototype.prepare;
            if (!patched.has(prepare)) {
                const wrapped = function () {
                    const statement = prepare.apply(this, arguments);
                    ignore(() => {
                        const prototype = Object.getPrototypeOf(statement);
                        for (const name of ['run', 'get', 'all', 'iterate']) {
                            timeQueries(prototype, name, 'sqlite', function () {
                                return this.source;
                            });
                        }
                    });
                    return statement;
                };
                patched.add(wrapped);
                exported.prototype.prepare = wrapped;
            }
        }
        // BullMQ
        if (exported.Queue && exported.Worker && exported.Queue.prototype && typeof exported.Queue.prototype.add === 'function' && !patched.has(exported.Queue.prototype.add)) {
            const original = exported.Queue.prototype.add;
            const wrapped = function (name) {
                ignore(() => add(current.getStore(), 'jobs', { name: text(String(name)), queue: text(String(this.name || '')), connection: 'redis', status: 'queued', error: '' }));
                return original.apply(this, arguments);
            };
            patched.add(wrapped);
            exported.Queue.prototype.add = wrapped;
        }
    }

    ignore(() => {
        const Module = require('module');
        const load = Module._load;
        Module._load = function () {
            const exported = load.apply(this, arguments);
            ignore(() => watchModule(exported));
            return exported;
        };
    });
})();
