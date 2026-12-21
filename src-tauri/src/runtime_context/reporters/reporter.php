<?php

// Vixen's runtime reporter for PHP apps. Vixen's dev server loads it before every PHP script
// of a task's app (through `auto_prepend_file`), while "Runtime context" is on in Vixen's
// settings. For every request it reports the method, path, status, time taken and PHP's
// warnings and errors. In a Laravel app it also listens to the framework's own events: its
// database queries, log lines, queued jobs, dump() output and outgoing HTTP calls. A Laravel
// queue worker reports each job it runs the same way.
//
// It never changes what the app does: everything it does is wrapped so that a failure here,
// or Vixen not answering, leaves the request as it was. It sends at most once per request,
// to 127.0.0.1, and gives up after a second.

namespace VixenRuntime;

// The class below is declared as soon as this file is read, so a constant tells whether the
// reporter already started.
if (!\defined('VIXEN_RUNTIME_URL') || !\defined('VIXEN_RUNTIME_TOKEN') || \defined('VIXEN_RUNTIME_STARTED')) {
    return;
}
\define('VIXEN_RUNTIME_STARTED', true);

final class Reporter
{
    /** At most this many entries of each kind per request; the rest are only counted. */
    private const MAX_ITEMS = 200;
    /** Longer text is cut to this many bytes. */
    private const MAX_TEXT = 4000;
    /** How long sending to Vixen may take, in seconds. */
    private const SEND_TIMEOUT = 1.0;

    /** @var array<string, mixed> */
    private static $report = [];
    /** @var bool Whether Laravel's application exists in this process, and so was hooked. */
    private static $hooked = false;
    /** @var bool Whether the application answered a web request. */
    private static $handled = false;
    /** @var float */
    private static $started = 0.0;
    /** @var array<int, float> When each outgoing HTTP call started, by request object. */
    private static $sending = [];
    /** @var \Closure|null Reads the container's instance without making one. */
    private static $instance;

    public static function start(): void
    {
        self::$started = isset($_SERVER['REQUEST_TIME_FLOAT']) ? (float) $_SERVER['REQUEST_TIME_FLOAT'] : \microtime(true);
        self::reset();
        // Asked first for every class PHP loads, it never loads one: it only notices when
        // Laravel's application has been made, to hook into it once.
        \spl_autoload_register([self::class, 'watch'], true, true);
        \register_shutdown_function([self::class, 'finish']);
        if (\PHP_SAPI !== 'cli') {
            // Notes warnings and notices, then lets PHP handle them as it would have. An app
            // that sets its own handler replaces this one.
            \set_error_handler(static function (int $type, string $message, string $file = '', int $line = 0): bool {
                try {
                    if ((\error_reporting() & $type) !== 0) {
                        $level = \in_array($type, [\E_WARNING, \E_USER_WARNING, \E_CORE_WARNING, \E_COMPILE_WARNING], true) ? 'warning' : (\in_array($type, [\E_USER_ERROR, \E_RECOVERABLE_ERROR], true) ? 'error' : 'notice');
                        self::add('logs', ['level' => $level, 'message' => self::text(\sprintf('%s at %s:%d', $message, $file, $line)), 'context' => '']);
                    }
                } catch (\Throwable $ignored) {
                }
                return false;
            });
        }
    }

    private static function reset(): void
    {
        self::$report = ['queries' => [], 'logs' => [], 'jobs' => [], 'dumps' => [], 'http' => [], 'left_out' => 0];
        self::$sending = [];
    }

    /** @param string $class */
    public static function watch($class): void
    {
        if (self::$hooked) {
            return;
        }
        try {
            if (!\class_exists('Illuminate\Container\Container', false)) {
                return;
            }
            if (self::$instance === null) {
                // `Container::getInstance()` would make a container when there's none yet.
                self::$instance = \Closure::bind(static function () {
                    return static::$instance;
                }, null, 'Illuminate\Container\Container');
            }
            $app = (self::$instance)();
            if (!\is_object($app) || !\is_a($app, 'Illuminate\Foundation\Application')) {
                return;
            }
            self::$hooked = true;
            $app->booted(static function ($app): void {
                self::listen($app);
            });
        } catch (\Throwable $ignored) {
            self::$hooked = true;
        }
    }

    /** @param object $app */
    private static function listen($app): void
    {
        try {
            $events = $app->make('events');
        } catch (\Throwable $ignored) {
            return;
        }
        $on = static function (string $event, callable $record) use ($events): void {
            try {
                $events->listen($event, static function ($fired) use ($record): void {
                    try {
                        $record($fired);
                    } catch (\Throwable $ignored) {
                    }
                });
            } catch (\Throwable $ignored) {
            }
        };
        $on('Illuminate\Database\Events\QueryExecuted', [self::class, 'query']);
        $on('Illuminate\Log\Events\MessageLogged', [self::class, 'log']);
        $on('Illuminate\Queue\Events\JobQueued', [self::class, 'queued']);
        $on('Illuminate\Queue\Events\JobProcessing', [self::class, 'jobStarting']);
        $on('Illuminate\Queue\Events\JobProcessed', [self::class, 'jobDone']);
        $on('Illuminate\Queue\Events\JobFailed', [self::class, 'jobDone']);
        $on('Illuminate\Http\Client\Events\RequestSending', [self::class, 'httpSending']);
        $on('Illuminate\Http\Client\Events\ResponseReceived', [self::class, 'httpReceived']);
        $on('Illuminate\Http\Client\Events\ConnectionFailed', [self::class, 'httpFailed']);
        $on('Illuminate\Foundation\Http\Events\RequestHandled', [self::class, 'handled']);
        self::watchDumps();
    }

    /** Copy each dump() and dd() as text, then let the app's own dumper show it as before. */
    private static function watchDumps(): void
    {
        $dumper = 'Symfony\Component\VarDumper\VarDumper';
        if (!\class_exists($dumper)) {
            return;
        }
        $previous = null;
        $previous = $dumper::setHandler(static function ($value, $label = null) use (&$previous, $dumper) {
            try {
                self::dump($value, $label);
            } catch (\Throwable $ignored) {
            }
            if ($previous !== null) {
                return $previous($value, $label);
            }
            // No dumper before ours: Symfony's default shows it, then ours comes back.
            $ours = $dumper::setHandler(null);
            try {
                return $dumper::dump($value, $label);
            } finally {
                $dumper::setHandler($ours);
            }
        });
    }

    /** @param mixed $value */
    private static function dump($value, $label): void
    {
        $cloner = new \Symfony\Component\VarDumper\Cloner\VarCloner();
        $text = new \Symfony\Component\VarDumper\Dumper\CliDumper();
        $text->setColors(false);
        $dumped = (string) $text->dump($cloner->cloneVar($value), true);
        $source = '';
        foreach (\debug_backtrace(\DEBUG_BACKTRACE_IGNORE_ARGS, 12) as $frame) {
            $file = $frame['file'] ?? '';
            if ($file !== '' && $file !== __FILE__ && \strpos($file, \DIRECTORY_SEPARATOR . 'vendor' . \DIRECTORY_SEPARATOR) === false) {
                $source = $file . ':' . ($frame['line'] ?? 0);
                break;
            }
        }
        self::add('dumps', ['text' => self::text(($label !== null ? $label . ': ' : '') . \rtrim($dumped)), 'source' => self::text($source)]);
    }

    public static function query($event): void
    {
        $sql = $event->sql;
        if (\method_exists($event, 'toRawSql')) {
            try {
                $sql = $event->toRawSql();
            } catch (\Throwable $ignored) {
            }
        }
        self::add('queries', ['sql' => self::text((string) $sql), 'duration_ms' => (float) $event->time, 'connection' => (string) $event->connectionName]);
    }

    public static function log($event): void
    {
        $context = \is_array($event->context) ? $event->context : [];
        $message = (string) $event->message;
        $exception = $context['exception'] ?? null;
        if ($exception instanceof \Throwable) {
            $message .= \sprintf(' (%s at %s:%d)', \get_class($exception), $exception->getFile(), $exception->getLine());
            unset($context['exception']);
        }
        $context = $context === [] ? '' : (string) \json_encode($context, \JSON_PARTIAL_OUTPUT_ON_ERROR | \JSON_UNESCAPED_SLASHES | \JSON_UNESCAPED_UNICODE | \JSON_INVALID_UTF8_SUBSTITUTE);
        self::add('logs', ['level' => (string) $event->level, 'message' => self::text($message), 'context' => self::text($context)]);
    }

    public static function queued($event): void
    {
        $job = $event->job ?? null;
        $name = \is_object($job) ? ($job instanceof \Closure ? 'Closure' : \get_class($job)) : (string) $job;
        self::add('jobs', [
            'name' => self::text($name),
            'queue' => self::text((string) ($event->queue ?? '')),
            'connection' => (string) ($event->connectionName ?? ''),
            'status' => 'queued',
        ]);
    }

    public static function jobStarting($event): void
    {
        // A worker starts each job afresh; a request running a job on the sync queue keeps
        // what it gathered.
        if (\PHP_SAPI === 'cli') {
            self::reset();
            self::$started = \microtime(true);
        }
    }

    public static function jobDone($event): void
    {
        $failed = isset($event->exception) && $event->exception instanceof \Throwable;
        $name = (string) $event->job->resolveName();
        $entry = [
            'name' => self::text($name),
            'queue' => self::text((string) $event->job->getQueue()),
            'connection' => (string) $event->connectionName,
            'status' => $failed ? 'failed' : 'ran',
            'error' => $failed ? self::text(\get_class($event->exception) . ': ' . $event->exception->getMessage()) : '',
        ];
        if (\PHP_SAPI !== 'cli') {
            self::add('jobs', $entry);
            return;
        }
        self::add('jobs', $entry);
        self::send(['kind' => 'job', 'method' => 'JOB', 'url' => $name, 'status' => $failed ? 500 : 200]);
        self::reset();
    }

    public static function httpSending($event): void
    {
        self::$sending[\spl_object_id($event->request)] = \microtime(true);
    }

    public static function httpReceived($event): void
    {
        $started = self::$sending[\spl_object_id($event->request)] ?? null;
        self::add('http', [
            'method' => (string) $event->request->method(),
            'url' => self::text((string) $event->request->url()),
            'status' => (int) $event->response->status(),
            'duration_ms' => $started === null ? null : \round((\microtime(true) - $started) * 1000, 2),
        ]);
    }

    public static function httpFailed($event): void
    {
        $exception = $event->exception ?? null;
        self::add('http', [
            'method' => (string) $event->request->method(),
            'url' => self::text((string) $event->request->url()),
            'error' => $exception instanceof \Throwable ? self::text($exception->getMessage()) : 'The connection failed.',
        ]);
    }

    public static function handled($event): void
    {
        self::$handled = true;
        $request = $event->request;
        self::$report['method'] = (string) $request->getMethod();
        self::$report['url'] = self::text((string) $request->getRequestUri());
        self::$report['status'] = (int) $event->response->getStatusCode();
        $route = \method_exists($request, 'route') ? $request->route() : null;
        if (\is_object($route) && \method_exists($route, 'uri')) {
            $name = \method_exists($route, 'getName') ? $route->getName() : null;
            self::$report['route'] = self::text('/' . \ltrim((string) $route->uri(), '/') . ($name ? " ($name)" : ''));
        }
    }

    public static function finish(): void
    {
        try {
            if (\PHP_SAPI === 'cli' || self::isFile()) {
                return;
            }
            $error = \error_get_last();
            if ($error !== null && \in_array($error['type'], [\E_ERROR, \E_PARSE, \E_CORE_ERROR, \E_COMPILE_ERROR], true)) {
                self::add('logs', ['level' => 'critical', 'message' => self::text(\sprintf('%s at %s:%d', $error['message'], $error['file'], $error['line'])), 'context' => '']);
            }
            if (!self::$handled) {
                self::$report['method'] = (string) ($_SERVER['REQUEST_METHOD'] ?? 'GET');
                self::$report['url'] = self::text((string) ($_SERVER['REQUEST_URI'] ?? '/'));
                $status = \http_response_code();
                self::$report['status'] = \is_int($status) ? $status : 500;
            }
            // The browser gets its answer first; Vixen hears after.
            \flush();
            self::send(['kind' => 'request']);
        } catch (\Throwable $ignored) {
        }
    }

    /** Whether the request is for a file the server sends as it is, such as a stylesheet: that says nothing about the app. */
    private static function isFile(): bool
    {
        $path = (string) \parse_url((string) ($_SERVER['REQUEST_URI'] ?? '/'), \PHP_URL_PATH);
        $root = (string) ($_SERVER['DOCUMENT_ROOT'] ?? '');
        if ($root === '' || $path === '' || \substr($path, -1) === '/' || \strtolower((string) \pathinfo($path, \PATHINFO_EXTENSION)) === 'php') {
            return false;
        }
        $file = \realpath($root . \rawurldecode($path));
        return $file !== false && \is_file($file) && \strpos($file, (string) \realpath($root)) === 0;
    }

    /** @param array<string, mixed> $entry */
    private static function add(string $kind, array $entry): void
    {
        if (\count(self::$report[$kind]) >= self::MAX_ITEMS) {
            self::$report['left_out']++;
            return;
        }
        self::$report[$kind][] = $entry;
    }

    private static function text(string $text): string
    {
        return \strlen($text) > self::MAX_TEXT ? \substr($text, 0, self::MAX_TEXT) . '…' : $text;
    }

    /** @param array<string, mixed> $fields */
    private static function send(array $fields): void
    {
        try {
            $report = \array_merge(self::$report, $fields, ['duration_ms' => \round((\microtime(true) - self::$started) * 1000, 2)]);
            $body = \json_encode($report, \JSON_PARTIAL_OUTPUT_ON_ERROR | \JSON_UNESCAPED_SLASHES | \JSON_UNESCAPED_UNICODE | \JSON_INVALID_UTF8_SUBSTITUTE);
            $address = \parse_url(VIXEN_RUNTIME_URL);
            if ($body === false || !\is_array($address) || !isset($address['host'], $address['port'])) {
                return;
            }
            $socket = @\stream_socket_client('tcp://' . $address['host'] . ':' . $address['port'], $code, $message, self::SEND_TIMEOUT);
            if ($socket === false) {
                return;
            }
            \stream_set_timeout($socket, 1);
            $head = 'POST ' . ($address['path'] ?? '/') . " HTTP/1.1\r\n"
                . 'Host: ' . $address['host'] . ':' . $address['port'] . "\r\n"
                . 'Authorization: Bearer ' . VIXEN_RUNTIME_TOKEN . "\r\n"
                . "Content-Type: application/json\r\n"
                . 'Content-Length: ' . \strlen($body) . "\r\n"
                . "Connection: close\r\n\r\n";
            @\fwrite($socket, $head . $body);
            // Read the answer's first line, so Vixen has the whole report before the socket closes.
            @\fgets($socket, 64);
            @\fclose($socket);
        } catch (\Throwable $ignored) {
        }
    }
}

Reporter::start();
