// The .env lines that point an app at Vixen's mail catcher and services, for the stacks
// people use: Laravel, Symfony, Rails, Django, Node.js, Spring Boot, or plain URLs.
// No DOM, no Tauri, so Node can test it.
((root, factory) => {
    const api = factory();
    if (typeof module === 'object' && module.exports) {
        module.exports = api;
    } else {
        root.EnvLogic = api;
    }
})(typeof self !== 'undefined' ? self : this, () => {
    const STACKS = [
        { id: 'laravel', label: 'Laravel' },
        { id: 'symfony', label: 'Symfony' },
        { id: 'rails', label: 'Rails' },
        { id: 'django', label: 'Django' },
        { id: 'node', label: 'Node.js' },
        { id: 'spring', label: 'Spring Boot' },
        { id: 'generic', label: 'URLs' },
    ];

    const HOST = '127.0.0.1';

    function stackOf(id) {
        return STACKS.find((stack) => stack.id === id) ?? STACKS[0];
    }

    /** Lines for Vixen's mail catcher on `port`. */
    function mailLines(stack, port) {
        port = String(port ?? 2525);
        switch (stackOf(stack).id) {
            case 'laravel':
                return [
                    ['MAIL_MAILER', 'smtp'],
                    ['MAIL_HOST', HOST],
                    ['MAIL_PORT', port],
                    ['MAIL_USERNAME', 'null'],
                    ['MAIL_PASSWORD', 'null'],
                    ['MAIL_ENCRYPTION', 'null'],
                ];
            case 'symfony':
                return [['MAILER_DSN', `smtp://${HOST}:${port}`]];
            case 'rails':
                return [
                    ['SMTP_ADDRESS', HOST],
                    ['SMTP_PORT', port],
                    ['SMTP_ENABLE_STARTTLS', 'false'],
                ];
            case 'django':
                return [
                    ['EMAIL_BACKEND', 'django.core.mail.backends.smtp.EmailBackend'],
                    ['EMAIL_HOST', HOST],
                    ['EMAIL_PORT', port],
                    ['EMAIL_USE_TLS', 'False'],
                ];
            case 'node':
                return [
                    ['SMTP_HOST', HOST],
                    ['SMTP_PORT', port],
                    ['SMTP_SECURE', 'false'],
                ];
            case 'spring':
                return [
                    ['SPRING_MAIL_HOST', HOST],
                    ['SPRING_MAIL_PORT', port],
                ];
            default:
                return [['SMTP_URL', `smtp://${HOST}:${port}`]];
        }
    }

    /** The database kind of a service id such as `mysql`, `mysql@8.4` or `postgres@16`. */
    function kindOf(serviceId) {
        return String(serviceId ?? '').split('@')[0];
    }

    function databaseLines(stack, kind, port) {
        const pg = kind === 'postgres';
        const scheme = pg ? 'postgresql' : 'mysql';
        switch (stack) {
            case 'laravel':
                return [
                    ['DB_CONNECTION', pg ? 'pgsql' : 'mysql'],
                    ['DB_HOST', HOST],
                    ['DB_PORT', port],
                    ['DB_DATABASE', 'app'],
                    ['DB_USERNAME', 'root'],
                    ['DB_PASSWORD', ''],
                ];
            case 'symfony':
                return [['DATABASE_URL', `${scheme}://root@${HOST}:${port}/app?serverVersion=${pg ? '16' : '8.0'}&charset=utf8${pg ? '' : 'mb4'}`]];
            case 'rails':
                return [['DATABASE_URL', `${pg ? 'postgresql' : 'mysql2'}://root@${HOST}:${port}/app_development`]];
            case 'django':
                return [
                    ['DB_ENGINE', `django.db.backends.${pg ? 'postgresql' : 'mysql'}`],
                    ['DB_NAME', 'app'],
                    ['DB_USER', 'root'],
                    ['DB_PASSWORD', ''],
                    ['DB_HOST', HOST],
                    ['DB_PORT', port],
                ];
            case 'spring':
                return [
                    ['SPRING_DATASOURCE_URL', `jdbc:${scheme}://${HOST}:${port}/app`],
                    ['SPRING_DATASOURCE_USERNAME', 'root'],
                    ['SPRING_DATASOURCE_PASSWORD', ''],
                ];
            default:
                return [['DATABASE_URL', `${scheme}://root@${HOST}:${port}/app`]];
        }
    }

    /** Lines for one of Vixen's services listening on `port`. */
    function serviceLines(stack, serviceId, port) {
        stack = stackOf(stack).id;
        port = String(port);
        const kind = kindOf(serviceId);
        const url = (scheme) => `${scheme}://${HOST}:${port}`;
        switch (kind) {
            case 'mysql':
            case 'postgres':
                return databaseLines(stack, kind, port);
            case 'redis':
                if (stack === 'laravel')
                    return [
                        ['REDIS_CLIENT', 'phpredis'],
                        ['REDIS_HOST', HOST],
                        ['REDIS_PASSWORD', 'null'],
                        ['REDIS_PORT', port],
                    ];
                if (stack === 'spring')
                    return [
                        ['SPRING_DATA_REDIS_HOST', HOST],
                        ['SPRING_DATA_REDIS_PORT', port],
                    ];
                if (stack === 'django')
                    return [
                        ['REDIS_URL', `${url('redis')}/0`],
                        ['CACHE_URL', `${url('redis')}/1`],
                    ];
                return [['REDIS_URL', url('redis')]];
            case 'meilisearch':
                if (stack === 'laravel')
                    return [
                        ['SCOUT_DRIVER', 'meilisearch'],
                        ['MEILISEARCH_HOST', url('http')],
                        ['MEILISEARCH_KEY', ''],
                    ];
                if (stack === 'symfony')
                    return [
                        ['MEILISEARCH_URL', url('http')],
                        ['MEILISEARCH_API_KEY', ''],
                    ];
                return [
                    ['MEILISEARCH_HOST', url('http')],
                    ['MEILISEARCH_API_KEY', ''],
                ];
            case 'memcached':
                if (stack === 'laravel')
                    return [
                        ['CACHE_STORE', 'memcached'],
                        ['MEMCACHED_HOST', HOST],
                        ['MEMCACHED_PORT', port],
                    ];
                if (stack === 'symfony') return [['MEMCACHED_DSN', `memcached://${HOST}:${port}`]];
                if (stack === 'rails') return [['MEMCACHE_SERVERS', `${HOST}:${port}`]];
                return [['MEMCACHED_URL', `${HOST}:${port}`]];
            case 'mongodb':
                if (stack === 'laravel')
                    return [
                        ['DB_CONNECTION', 'mongodb'],
                        ['MONGODB_URI', `${url('mongodb')}/app`],
                    ];
                if (stack === 'spring') return [['SPRING_DATA_MONGODB_URI', `${url('mongodb')}/app`]];
                return [['MONGODB_URI', `${url('mongodb')}/app`]];
            case 'typesense':
                if (stack === 'laravel')
                    return [
                        ['SCOUT_DRIVER', 'typesense'],
                        ['TYPESENSE_HOST', HOST],
                        ['TYPESENSE_PORT', port],
                        ['TYPESENSE_PROTOCOL', 'http'],
                        ['TYPESENSE_API_KEY', 'vixen'],
                    ];
                return [
                    ['TYPESENSE_HOST', HOST],
                    ['TYPESENSE_PORT', port],
                    ['TYPESENSE_PROTOCOL', 'http'],
                    ['TYPESENSE_API_KEY', 'vixen'],
                ];
            case 'soketi': {
                const pusher = [
                    ['PUSHER_APP_ID', 'app-id'],
                    ['PUSHER_APP_KEY', 'app-key'],
                    ['PUSHER_APP_SECRET', 'app-secret'],
                    ['PUSHER_HOST', HOST],
                    ['PUSHER_PORT', port],
                    ['PUSHER_SCHEME', 'http'],
                ];
                // biome-ignore lint/suspicious/noTemplateCurlyInString: .env interpolation, written as is
                if (stack === 'laravel')
                    return [
                        ['BROADCAST_CONNECTION', 'pusher'],
                        ...pusher,
                        ['VITE_PUSHER_APP_KEY', '"${PUSHER_APP_KEY}"'],
                        ['VITE_PUSHER_HOST', '"${PUSHER_HOST}"'],
                        ['VITE_PUSHER_PORT', '"${PUSHER_PORT}"'],
                        ['VITE_PUSHER_SCHEME', '"${PUSHER_SCHEME}"'],
                    ];
                return pusher;
            }
            default:
                return [];
        }
    }

    return { STACKS, stackOf, mailLines, serviceLines, kindOf };
});
