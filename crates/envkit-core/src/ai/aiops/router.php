<?php
/**
 * EnvKit AI Ops probe router for PHP's built-in server (`php -S … router.php`).
 *
 * Serves a Laravel or WordPress project WITHOUT touching its files, and — for
 * requests carrying an `X-EnvKit-Probe: <id>` header — records every database
 * query the request ran (SQL, time, the first app-code caller) into
 * `$ENVKIT_PROBE_OUT/<id>.json`. EnvKit uses it to find N+1 / slow queries
 * and to prove a fix lowered them, on the original project and on a sandbox
 * worktree alike.
 *
 * Env: ENVKIT_PROBE_BASE (project root), ENVKIT_PROBE_DOCROOT (served dir),
 *      ENVKIT_PROBE_APP (Laravel app dir; the project root unless index.php
 *      boots it from elsewhere, e.g. public_html/ + core/),
 *      ENVKIT_PROBE_MODE (laravel|wordpress), ENVKIT_PROBE_OUT (capture dir).
 */

$envkitBase = rtrim((string) getenv('ENVKIT_PROBE_BASE'), '/\\');
$envkitBase = str_replace('\\', '/', (string) (realpath($envkitBase) ?: $envkitBase));
$envkitApp = rtrim((string) (getenv('ENVKIT_PROBE_APP') ?: $envkitBase), '/\\');
$envkitDocroot = rtrim((string) getenv('ENVKIT_PROBE_DOCROOT'), '/\\');
$envkitMode = (string) getenv('ENVKIT_PROBE_MODE');
$envkitOut = (string) getenv('ENVKIT_PROBE_OUT');

// The site is normally served over https://<host>.test; make the app agree so
// it doesn't redirect every request to the canonical https URL.
$_SERVER['HTTPS'] = 'on';
$_SERVER['SERVER_PORT'] = '443';
$_SERVER['REQUEST_SCHEME'] = 'https';

$envkitPath = urldecode((string) parse_url($_SERVER['REQUEST_URI'] ?? '/', PHP_URL_PATH));
if (strpos($envkitPath, '..') !== false) {
    http_response_code(400);
    return true;
}
$envkitFile = $envkitDocroot . $envkitPath;
if ($envkitPath !== '/' && is_file($envkitFile) && substr($envkitFile, -4) !== '.php') {
    return false; // static asset: let the built-in server send it
}

$GLOBALS['__envkit_queries'] = [];
$envkitProbe = isset($_SERVER['HTTP_X_ENVKIT_PROBE']) ? preg_replace('/[^A-Za-z0-9_-]/', '', $_SERVER['HTTP_X_ENVKIT_PROBE']) : '';
$envkitStart = microtime(true);

/** First stack frame inside the project but outside vendor/ and core. */
function __envkit_caller(array $trace, string $base): string
{
    foreach ($trace as $frame) {
        $file = isset($frame['file']) ? str_replace('\\', '/', $frame['file']) : '';
        if ($file === '' || strpos($file, '/vendor/') !== false || strpos($file, '/wp-includes/') !== false
            || strpos($file, '/wp-admin/') !== false || strpos($file, 'ai-ops/router.php') !== false) {
            continue;
        }
        $line = $frame['line'] ?? 0;
        // A compiled Blade view names its source in a trailing PATH comment.
        if (strpos($file, '/storage/framework/views/') !== false) {
            $tail = @file_get_contents($file, false, null, max(0, (int) @filesize($file) - 400));
            if ($tail && preg_match('#/\*\*PATH (.+?) ENDPATH\*\*/#', $tail, $m)) {
                $file = str_replace('\\', '/', $m[1]);
                $line = 0;
            }
        }
        $real = str_replace('\\', '/', (string) (realpath($file) ?: $file));
        $rel = strpos($real, $base . '/') === 0 ? substr($real, strlen($base) + 1) : $real;
        return $rel . ($line ? ':' . $line : '');
    }
    return '';
}

if ($envkitProbe !== '' && $envkitOut !== '') {
    register_shutdown_function(function () use ($envkitProbe, $envkitOut, $envkitStart, $envkitMode, $envkitBase) {
        $queries = $GLOBALS['__envkit_queries'];
        if ($envkitMode === 'wordpress' && isset($GLOBALS['wpdb']) && is_array($GLOBALS['wpdb']->queries ?? null)) {
            foreach ($GLOBALS['wpdb']->queries as $q) {
                // [sql, seconds, caller list, start, data]
                $queries[] = [
                    'sql' => (string) ($q[0] ?? ''),
                    'ms' => round(((float) ($q[1] ?? 0)) * 1000, 3),
                    'caller' => (string) ($q[2] ?? ''),
                ];
            }
        }
        $error = error_get_last();
        $payload = [
            'status' => http_response_code(),
            'ms' => round((microtime(true) - $envkitStart) * 1000, 1),
            'queries' => $queries,
            'error' => ($error && in_array($error['type'], [E_ERROR, E_PARSE, E_CORE_ERROR, E_COMPILE_ERROR], true))
                ? $error['message'] . ' in ' . $error['file'] . ':' . $error['line'] : null,
        ];
        @file_put_contents($envkitOut . DIRECTORY_SEPARATOR . $envkitProbe . '.json', json_encode($payload));
    });
}

if ($envkitMode === 'laravel') {
    $_SERVER['SCRIPT_FILENAME'] = $envkitDocroot . '/index.php';
    $_SERVER['SCRIPT_NAME'] = '/index.php';
    chdir($envkitDocroot);
    if (!defined('LARAVEL_START')) {
        define('LARAVEL_START', microtime(true));
    }
    if (file_exists($envkitMaintenance = $envkitApp . '/storage/framework/maintenance.php')) {
        require $envkitMaintenance;
    }
    require $envkitApp . '/vendor/autoload.php';
    $app = require_once $envkitApp . '/bootstrap/app.php';
    if ($envkitProbe !== '') {
        $app->booted(function ($app) use ($envkitBase) {
            $app['db']->listen(function ($query) use ($envkitBase) {
                $GLOBALS['__envkit_queries'][] = [
                    'sql' => (string) $query->sql,
                    'ms' => (float) $query->time,
                    'caller' => __envkit_caller(debug_backtrace(DEBUG_BACKTRACE_IGNORE_ARGS, 60), $envkitBase),
                ];
            });
        });
    }
    if (method_exists($app, 'handleRequest')) {
        // Laravel 11+
        $app->handleRequest(Illuminate\Http\Request::capture());
    } else {
        $kernel = $app->make(Illuminate\Contracts\Http\Kernel::class);
        $response = $kernel->handle($request = Illuminate\Http\Request::capture());
        $response->send();
        $kernel->terminate($request, $response);
    }
    return true;
}

if ($envkitMode === 'wordpress') {
    if (!defined('SAVEQUERIES') && $envkitProbe !== '') {
        define('SAVEQUERIES', true);
    }
    chdir($envkitDocroot);
    $script = '/index.php';
    if (substr($envkitPath, -4) === '.php' && is_file($envkitFile)) {
        $script = $envkitPath;
    } elseif (is_dir($envkitFile) && is_file(rtrim($envkitFile, '/') . '/index.php')) {
        $script = rtrim($envkitPath, '/') . '/index.php';
    }
    $_SERVER['SCRIPT_FILENAME'] = $envkitDocroot . $script;
    $_SERVER['SCRIPT_NAME'] = $script;
    $_SERVER['PHP_SELF'] = $script;
    require $envkitDocroot . $script;
    return true;
}

http_response_code(500);
echo 'EnvKit probe router: unknown mode';
return true;
