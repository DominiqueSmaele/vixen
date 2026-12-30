// The .env lines that point an app at Vixen's mail catcher and services, for the stacks
// people use: plain URLs that suit any app, or one framework's own names for them.
// No DOM, no Tauri, so it can be tested without a browser.
const STACKS = [
    { id: 'generic', label: 'Any app (URLs)' },
    { id: 'django', label: 'Django' },
    { id: 'laravel', label: 'Laravel' },
    { id: 'node', label: 'Node.js' },
    { id: 'rails', label: 'Rails' },
    { id: 'spring', label: 'Spring Boot' },
    { id: 'symfony', label: 'Symfony' },
];

/** One of the stacks people pick on the mail and services pages. */
export type Stack = (typeof STACKS)[number];

/** A line of a .env file: its name and value. */
export type EnvLine = [string, string];

const HOST = '127.0.0.1';

function stackOf(id: string | null | undefined): Stack {
    return STACKS.find((stack) => stack.id === id) ?? STACKS[0];
}

/** Lines for Vixen's mail catcher on `port`. */
function mailLines(stack: string, smtpPort?: number | null): EnvLine[] {
    const port = String(smtpPort ?? 2525);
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
function kindOf(serviceId: string | null | undefined): string {
    return String(serviceId ?? '').split('@')[0];
}

function databaseLines(stack: string, kind: string, port: string): EnvLine[] {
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

/** Lines for one of Vixen's services listening on `port`, with its API key if it asks for one. */
function serviceLines(chosen: string, serviceId: string, servicePort: number, apiKey?: string | null): EnvLine[] {
    const stack = stackOf(chosen).id;
    const port = String(servicePort);
    const kind = kindOf(serviceId);
    const key = apiKey ?? '';
    const url = (scheme: string) => `${scheme}://${HOST}:${port}`;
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
                    ['MEILISEARCH_KEY', key],
                ];
            if (stack === 'symfony')
                return [
                    ['MEILISEARCH_URL', url('http')],
                    ['MEILISEARCH_API_KEY', key],
                ];
            return [
                ['MEILISEARCH_HOST', url('http')],
                ['MEILISEARCH_API_KEY', key],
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
                    ['TYPESENSE_API_KEY', key],
                ];
            return [
                ['TYPESENSE_HOST', HOST],
                ['TYPESENSE_PORT', port],
                ['TYPESENSE_PROTOCOL', 'http'],
                ['TYPESENSE_API_KEY', key],
            ];
        case 's3':
            return storageLines(stack, url('http'), key);
        default:
            return [];
    }
}

/** The access key id, first bucket and region of Vixen's S3 storage; it takes any region. */
const S3 = { accessKey: 'vixen', bucket: 'app', region: 'us-east-1' };

/** Lines for S3 storage at `endpoint`. The host is an IP address, for which Amazon's own SDKs put the bucket in the path. */
function storageLines(stack: string, endpoint: string, secret: string): EnvLine[] {
    if (stack === 'spring')
        return [
            ['SPRING_CLOUD_AWS_CREDENTIALS_ACCESSKEY', S3.accessKey],
            ['SPRING_CLOUD_AWS_CREDENTIALS_SECRETKEY', secret],
            ['SPRING_CLOUD_AWS_REGION_STATIC', S3.region],
            ['SPRING_CLOUD_AWS_S3_ENDPOINT', endpoint],
            ['SPRING_CLOUD_AWS_S3_PATHSTYLEACCESSENABLED', 'true'],
        ];
    const credentials: EnvLine[] = [
        ['AWS_ACCESS_KEY_ID', S3.accessKey],
        ['AWS_SECRET_ACCESS_KEY', secret],
    ];
    if (stack === 'laravel')
        return [
            ['FILESYSTEM_DISK', 's3'],
            ...credentials,
            ['AWS_DEFAULT_REGION', S3.region],
            ['AWS_BUCKET', S3.bucket],
            ['AWS_ENDPOINT', endpoint],
            ['AWS_USE_PATH_STYLE_ENDPOINT', 'true'],
        ];
    if (stack === 'django')
        return [...credentials, ['AWS_STORAGE_BUCKET_NAME', S3.bucket], ['AWS_S3_REGION_NAME', S3.region], ['AWS_S3_ENDPOINT_URL', endpoint], ['AWS_S3_ADDRESSING_STYLE', 'path']];
    return [...credentials, ['AWS_REGION', S3.region], ['AWS_ENDPOINT_URL_S3', endpoint], ['S3_BUCKET', S3.bucket]];
}

/** What the project's .env editor says above the text, if anything: a file still to create, or one changed while it was edited. */
function envEditorNote(onDisk: string | null, changedWhileEditing: boolean): { text: string; warning: boolean } | null {
    if (changedWhileEditing) return { text: 'The .env changed while you edited it. Saving replaces that change.', warning: true };
    if (onDisk === null) return { text: 'There’s no .env yet. Saving creates one.', warning: false };
    return null;
}

type EnvPiece = { kind: 'key' | 'value' | 'comment'; text: string };

/** The text of a .env in pieces to colour, which together are exactly that text. */
function envPieces(text: string): EnvPiece[] {
    if (!text) return [];
    return text.split(/(?<=\n)/).flatMap((line): EnvPiece[] => {
        if (/^\s*#/.test(line)) return [{ kind: 'comment', text: line }];
        const key = /^\s*(?:export\s+)?[\w.-]+(?=\s*=)/.exec(line)?.[0];
        if (key === undefined) return [{ kind: 'value', text: line }];
        return [
            { kind: 'key', text: key },
            { kind: 'value', text: line.slice(key.length) },
        ];
    });
}

export { STACKS, stackOf, mailLines, serviceLines, kindOf, envEditorNote, envPieces };
