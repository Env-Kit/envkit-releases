<?php

/**
 * EnvKit Dumps — php.ini auto_prepend_file that sends dump()/dd() output to the
 * EnvKit "Dumps" page instead of the response, with no code in the project.
 *
 * It is loaded for EVERY request of every site served by a PHP version once the
 * Dumps page is on anywhere, so it must never break a request:
 *   - PHP 7.0 syntax floor (no typed properties, arrow functions, match, ?->,
 *     nullable types, str_contains), because a parse error here would take down
 *     every site on that PHP version;
 *   - everything runs inside one closure wrapped in try/catch, and nothing is
 *     declared in the global scope;
 *   - it does nothing unless the web server passed ENVKIT_DUMPS=1 for this
 *     site (a FastCGI param EnvKit renders only for sites with dumps on).
 *
 * Console (#130): the CLI reads the same php.ini (EnvKit's shims, `envkit php`
 * and the site workers set PHPRC to it), so artisan commands, queue workers and
 * `php script.php` load this file too — but no web server hands them the gate.
 * For PHP_SAPI 'cli' the site comes from `dumps-sites.json` next to this file
 * (the sites with dumps on, written by EnvKit) matched against the running
 * script's path, and the ingest address from `debug.json` (the ingest server's
 * own {port, token}). A CLI dump is still PRINTED to the terminal as usual and
 * is sent at once (a queue worker never reaches shutdown). A long-running
 * process re-checks both files before every send (a stat, re-read only when
 * they changed), so turning Dumps off — or EnvKit moving its ingest port —
 * reaches a queue worker that is already running. After a failed send (EnvKit
 * not running or restarting) sends pause for 30 s and are then tried again, so
 * a console run waits on a dead endpoint at most once per pause.
 *
 * FrankenPHP worker mode: this file runs once, when the app boots, and the script
 * ends only with the worker. So a dump is sent at once there too, and the request
 * it belongs to is read from $_SERVER (the current request's) at the dump.
 *
 * How the handler gets in: the project's own symfony/var-dumper is used for the
 * rendering. Setting $_SERVER['VAR_DUMPER_FORMAT'] makes Laravel skip installing
 * its own dumper, and var-dumper (5.4+) refuses VarDumper::setHandler() while
 * that key is set, so the handler installed here (with the key briefly unset)
 * is the one that stays.
 */

(static function () {
    try {
        if (PHP_SAPI === 'phpdbg') {
            return;
        }
        $cli = PHP_SAPI === 'cli';
        $worker = !$cli && !empty($_SERVER['FRANKENPHP_WORKER']);
        $dropDumps = false;
        $request = '';
        // CLI: re-checks dumps-sites.json / debug.json before a send. A FrankenPHP worker:
        // the request that runs now. Unused elsewhere.
        $refresh = null;
        $sitesStamp = '';
        $ingestStamp = '';
        // Seconds sends pause after a failed one (ENVKIT_DUMPS_RETRY_SECONDS: tests).
        $retryWindow = 30.0;
        $retryOverride = getenv('ENVKIT_DUMPS_RETRY_SECONDS');
        if (is_string($retryOverride) && is_numeric($retryOverride) && (float) $retryOverride > 0) {
            $retryWindow = (float) $retryOverride;
        }

        if ($cli) {
            // No web server, so no gate params: find the site in EnvKit's list.
            $readJson = static function ($file) {
                if (!is_file($file) || !function_exists('json_decode')) {
                    return null;
                }
                $raw = @file_get_contents($file);
                $data = is_string($raw) ? json_decode($raw, true) : null;

                return is_array($data) ? $data : null;
            };
            // Cheap change detector: '' when the file is gone.
            $stamp = static function ($file) {
                clearstatcache(true, $file);
                $st = @stat($file);

                return is_array($st) ? $st['mtime'] . ':' . $st['size'] . ':' . $st['ino'] : '';
            };
            $sitesFile = __DIR__ . '/dumps-sites.json';
            $ingestFile = __DIR__ . '/debug.json';
            $sitesStamp = $stamp($sitesFile);
            $map = $readJson($sitesFile);
            if ($map === null || !isset($map['sites']) || !is_array($map['sites'])) {
                return;
            }
            // Only a script that lives inside the site counts (artisan,
            // vendor/bin/*, a project script): a phar started from the project
            // folder (composer, phpstan) must not get the project's VarDumper
            // declared into it. A relative script name resolves against the cwd.
            $script = isset($_SERVER['SCRIPT_FILENAME']) ? (string) $_SERVER['SCRIPT_FILENAME'] : '';
            $scriptPath = $script !== '' ? realpath($script) : false;
            if (!is_string($scriptPath) || $scriptPath === '') {
                return;
            }
            // Forward slashes; lower-cased on Windows (case-insensitive paths).
            $pathKey = static function ($path) {
                $path = rtrim(str_replace('\\', '/', (string) $path), '/');

                return DIRECTORY_SEPARATOR === '\\' ? strtolower($path) : $path;
            };
            $scriptKey = $pathKey($scriptPath);
            // The site this script belongs to: array(name, root), or null.
            $findSite = static function ($map) use ($scriptKey, $pathKey) {
                if (!is_array($map) || !isset($map['sites']) || !is_array($map['sites'])) {
                    return null;
                }
                $found = null;
                $best = -1;
                foreach ($map['sites'] as $entry) {
                    if (!is_array($entry) || !isset($entry['name'], $entry['root'])
                        || !is_string($entry['name']) || !is_string($entry['root'])) {
                        continue;
                    }
                    // `paths`: the root as registered plus its realpath (symlinks).
                    $paths = isset($entry['paths']) && is_array($entry['paths']) ? $entry['paths'] : array();
                    $paths[] = $entry['root'];
                    foreach ($paths as $candidate) {
                        $rootKey = is_string($candidate) ? $pathKey($candidate) : '';
                        if ($rootKey === '' || strlen($rootKey) <= $best) {
                            continue;
                        }
                        // Longest root wins (a site nested inside another).
                        if ($scriptKey === $rootKey || strpos($scriptKey, $rootKey . '/') === 0) {
                            $found = array($entry['name'], $entry['root']);
                            $best = strlen($rootKey);
                        }
                    }
                }

                return $found;
            };
            // debug.json's array(url, token), or null.
            $readIngest = static function ($ingest) {
                $url = isset($ingest['url']) && is_string($ingest['url']) ? $ingest['url'] : '';
                $token = isset($ingest['token']) && is_string($ingest['token']) ? $ingest['token'] : '';

                return $url === '' || $token === '' ? null : array($url, $token);
            };
            $found = $findSite($map);
            if ($found === null) {
                return;
            }
            $site = $found[0];
            $root = $found[1];
            $ingestStamp = $stamp($ingestFile);
            $ingest = $readIngest($readJson($ingestFile));
            if ($ingest === null) {
                return;
            }
            $url = $ingest[0];
            $token = $ingest[1];

            // Before every CLI send: is this site still capturing, and where does
            // the ingest live now? A stat per file; re-read only on a change (or
            // debug.json after a failed send — EnvKit may have restarted on a new
            // port). False: do not forward this dump (it was printed already).
            $refresh = static function () use (
                &$state, $stamp, $readJson, $findSite, $readIngest, $sitesFile, $ingestFile
            ) {
                $now = $stamp($sitesFile);
                if ($now === '') {
                    $state['sitesStamp'] = '';

                    return false;
                }
                if ($now !== $state['sitesStamp']) {
                    $state['sitesStamp'] = $now;
                    $found = $findSite($readJson($sitesFile));
                    $state['listed'] = $found !== null && $found[0] === $state['site'];
                }
                if (!$state['listed']) {
                    return false;
                }
                $now = $stamp($ingestFile);
                if ($now === '') {
                    $state['ingestStamp'] = '';

                    return false;
                }
                if ($now !== $state['ingestStamp'] || $state['reloadIngest']) {
                    $state['ingestStamp'] = $now;
                    $state['reloadIngest'] = false;
                    $ingest = $readIngest($readJson($ingestFile));
                    $state['url'] = $ingest === null ? '' : $ingest[0];
                    $state['token'] = $ingest === null ? '' : $ingest[1];
                }

                return $state['url'] !== '';
            };
            // The Dumps page's request column: the command that ran.
            if (isset($_SERVER['argv']) && is_array($_SERVER['argv']) && $_SERVER['argv'] !== array()) {
                $argv = array_map('strval', $_SERVER['argv']);
                $argv[0] = basename($argv[0]);
                $request = 'php ' . implode(' ', $argv);
                if (strlen($request) > 200) {
                    $request = substr($request, 0, 197) . '...';
                }
            }
        } else {
            $env = static function ($name) {
                if (isset($_SERVER[$name]) && is_string($_SERVER[$name])) {
                    return $_SERVER[$name];
                }
                $value = getenv($name);

                return is_string($value) ? $value : '';
            };

            // A visitor of a share: dumps are dropped, see $install below.
            $dropDumps = $env('ENVKIT_DUMPS') === 'drop';
            if (!$dropDumps && $env('ENVKIT_DUMPS') !== '1') {
                return;
            }
            $site = $env('ENVKIT_SITE');
            $root = $env('ENVKIT_SITE_ROOT');
            $url = $env('ENVKIT_DEBUG_INGEST');
            $token = $env('ENVKIT_DEBUG_TOKEN');
            if (!$dropDumps && ($site === '' || $url === '')) {
                return;
            }
            $currentRequest = static function () {
                $method = isset($_SERVER['REQUEST_METHOD']) ? (string) $_SERVER['REQUEST_METHOD'] : '';
                $uri = isset($_SERVER['REQUEST_URI']) ? (string) $_SERVER['REQUEST_URI'] : '';

                return trim($method . ' ' . $uri);
            };
            $request = $currentRequest();
        }
        // The project runs its own dump server or format: leave it alone.
        if (isset($_SERVER['VAR_DUMPER_FORMAT'])) {
            return;
        }
        $_SERVER['VAR_DUMPER_FORMAT'] = 'server';

        $varDumper = 'Symfony\\Component\\VarDumper\\VarDumper';
        $selfFile = str_replace('\\', '/', __FILE__);
        $newId = static function () {
            return function_exists('random_bytes') ? bin2hex(random_bytes(8)) : uniqid('', true);
        };
        $requestId = $newId();
        if ($worker) {
            // Which request a dump belongs to: array(id, "GET /page"), or null for
            // one whose dumps are dropped (a visitor of a share).
            $refresh = static function () use ($newId, $currentRequest) {
                static $seen = null;
                static $id = '';
                if (isset($_SERVER['ENVKIT_DUMPS']) && $_SERVER['ENVKIT_DUMPS'] === 'drop') {
                    return null;
                }
                $now = array($currentRequest());
                foreach (array('REQUEST_TIME_FLOAT', 'REMOTE_ADDR', 'REMOTE_PORT') as $key) {
                    $now[] = isset($_SERVER[$key]) ? (string) $_SERVER[$key] : '';
                }
                if ($now !== $seen) {
                    $seen = $now;
                    $id = $newId();
                }

                return array($id, $now[0]);
            };
        }

        // 'retryAt': a CLI or worker send failed (EnvKit not running or restarting) — no
        // sends until then. The ingest address and the gate stamps live here so
        // the CLI refresh can move them under a running worker.
        $state = array(
            'events' => array(),
            'flushing' => false,
            'retryAt' => 0.0,
            'site' => $site,
            'root' => $root,
            'url' => $url,
            'token' => $token,
            'listed' => true,
            'reloadIngest' => false,
            'sitesStamp' => $sitesStamp,
            'ingestStamp' => $ingestStamp,
        );

        // True when the ingest accepted the batch.
        $post = static function ($body) use (&$state) {
            $url = $state['url'];
            $token = $state['token'];
            if (function_exists('curl_init')) {
                $ch = curl_init($url);
                curl_setopt_array($ch, array(
                    CURLOPT_POST => true,
                    CURLOPT_POSTFIELDS => $body,
                    CURLOPT_HTTPHEADER => array(
                        'Content-Type: application/json',
                        'X-EnvKit-Token: ' . $token,
                    ),
                    CURLOPT_RETURNTRANSFER => true,
                    CURLOPT_TIMEOUT => 2,
                    CURLOPT_CONNECTTIMEOUT => 1,
                ));
                $ok = @curl_exec($ch) !== false;
                // A no-op since PHP 8.0 and Deprecated since 8.5, which an app
                // running with E_ALL would print into its own response.
                if (PHP_VERSION_ID < 80000) {
                    curl_close($ch);
                }

                return $ok;
            }
            $ctx = stream_context_create(array('http' => array(
                'method' => 'POST',
                'header' => "Content-Type: application/json\r\nX-EnvKit-Token: " . $token . "\r\n",
                'content' => $body,
                'timeout' => 2,
            )));

            return @file_get_contents($url, false, $ctx) !== false;
        };

        $flush = static function () use (&$state, $post, $cli, $worker, $retryWindow) {
            try {
                if ($state['events'] === array()) {
                    $state['events'] = array();

                    return;
                }
                // (In a worker the page isn't finished yet at a dump.)
                if (!$cli && !$worker && function_exists('fastcgi_finish_request')) {
                    @fastcgi_finish_request();
                }
                $events = $state['events'];
                $state['events'] = array();
                $flags = defined('JSON_INVALID_UTF8_SUBSTITUTE') ? JSON_INVALID_UTF8_SUBSTITUTE : 0;
                $body = json_encode(array('site' => $state['site'], 'root' => $state['root'], 'events' => $events), $flags);
                if (is_string($body) && !$post($body) && ($cli || $worker)) {
                    // Pause, then try again: at most one failed connect per
                    // window, and a worker outlives an EnvKit restart.
                    $state['retryAt'] = microtime(true) + $retryWindow;
                    $state['reloadIngest'] = true;
                }
            } catch (\Throwable $e) {
                // Best-effort: a failed send never affects the response.
            }
        };

        // CLI: print the dump the way the console shows it without EnvKit —
        // Laravel's own console dumper (with its source line) inside a Laravel
        // app, else var-dumper's stock CliDumper. Built on the first dump, when
        // the app is up; if Laravel's dumper cannot be built, the stock one is used.
        $printer = static function ($data, $label) {
            static $print = null;
            if ($print === null) {
                $print = false;
                try {
                    $laravel = 'Illuminate\\Foundation\\Console\\CliDumper';
                    $output = 'Symfony\\Component\\Console\\Output\\ConsoleOutput';
                    if (class_exists($laravel) && class_exists($output)
                        && method_exists($laravel, 'dumpWithSource')
                        && function_exists('base_path')) {
                        $compiled = function_exists('config') ? config('view.compiled') : null;
                        $dumper = new $laravel(new $output(), base_path(), $compiled);
                        $print = static function ($data, $label) use ($dumper) {
                            $dumper->dumpWithSource($data);
                        };
                    }
                } catch (\Throwable $e) {
                    $print = false;
                }
                if ($print === false) {
                    $dumper = new \Symfony\Component\VarDumper\Dumper\CliDumper();
                    $contextual = 'Symfony\\Component\\VarDumper\\Dumper\\ContextualizedDumper';
                    $source = 'Symfony\\Component\\VarDumper\\Dumper\\ContextProvider\\SourceContextProvider';
                    if (class_exists($contextual) && class_exists($source)) {
                        $dumper = new $contextual($dumper, array(new $source()));
                    }
                    $print = static function ($data, $label) use ($dumper) {
                        if ($label !== null && $label !== '' && method_exists($data, 'withContext')) {
                            $data = $data->withContext(array('label' => (string) $label));
                        }
                        $dumper->dump($data);
                    };
                }
            }
            $print($data, $label);
        };

        // First user-code frame: skip this file, the vendor tree and var-dumper.
        $callerFrame = static function () use ($selfFile) {
            foreach (debug_backtrace(DEBUG_BACKTRACE_IGNORE_ARGS, 30) as $frame) {
                $file = isset($frame['file']) ? str_replace('\\', '/', (string) $frame['file']) : '';
                if ($file === '' || $file === $selfFile
                    || strpos($file, '/vendor/') !== false || strpos($file, 'var-dumper') !== false) {
                    continue;
                }

                return array('file' => $file, 'line' => isset($frame['line']) ? (int) $frame['line'] : 0);
            }

            return array('file' => '', 'line' => 0);
        };

        $stripScripts = static function ($html) {
            $out = '';
            $offset = 0;
            while (($start = stripos($html, '<script', $offset)) !== false) {
                $end = stripos($html, '</script>', $start);
                if ($end === false) {
                    return $out . substr($html, $offset, $start - $offset);
                }
                $out .= substr($html, $offset, $start - $offset);
                $offset = $end + 9;
            }

            return $out . substr($html, $offset);
        };

        $handler = static function ($var, $label = null) use (
            &$state, $flush, $callerFrame, $stripScripts, $request, $requestId, $cli, $worker, $printer, $refresh
        ) {
            if ($cli) {
                // The console keeps its output. A print failure (a closed pipe)
                // still lets the dump reach the Dumps page.
                try {
                    $printer((new \Symfony\Component\VarDumper\Cloner\VarCloner())->cloneVar($var), $label);
                } catch (\Throwable $e) {
                    // fall through to the capture
                }
                // Paused after a failed send, or Dumps turned off since start.
                if (microtime(true) < $state['retryAt'] || !$refresh()) {
                    return null;
                }
            }
            if ($worker) {
                $now = $refresh();
                if ($now === null || microtime(true) < $state['retryAt']) {
                    return null;
                }
                list($requestId, $request) = $now;
            }
            try {
                static $cloner = null;
                static $cliDumper = null;
                if ($cloner === null) {
                    $cloner = new \Symfony\Component\VarDumper\Cloner\VarCloner();
                    $cliDumper = new \Symfony\Component\VarDumper\Dumper\CliDumper(null, null, 0);
                    $cliDumper->setColors(false);
                }
                $data = $cloner->cloneVar($var);
                // A fresh HtmlDumper per dump so every row carries its own <style>
                // header; the <script> half is dropped (the page never runs it),
                // and depth is uncapped because nothing can expand a node later.
                $htmlDumper = new \Symfony\Component\VarDumper\Dumper\HtmlDumper();
                $htmlDumper->setDisplayOptions(array('maxDepth' => 64));
                $html = $htmlDumper->dump($data, true);
                $text = $cliDumper->dump($data, true);
                $event = array(
                    'type' => 'dump',
                    'label' => $label !== null && $label !== '' ? (string) $label : 'dump',
                    'html' => is_string($html) ? $stripScripts($html) : '',
                    'data' => array('text' => is_string($text) ? rtrim($text) : ''),
                    'source' => $callerFrame(),
                    'requestId' => $requestId,
                );
                if ($request !== '') {
                    $event['request'] = $request;
                }
                $state['events'][] = $event;
                if ($cli || $worker) {
                    // A queue worker, a long command or an app that stays in memory
                    // may never reach shutdown: send now (dd() exits right after
                    // this returns).
                    $flush();
                } elseif (!$state['flushing']) {
                    $state['flushing'] = true;
                    // Runs on normal end AND after dd()/exit, which is what
                    // lets dd() output reach the Dumps page.
                    register_shutdown_function($flush);
                }
            } catch (\Throwable $e) {
                // Never let a dump break the request.
            }

            return null;
        };

        if ($dropDumps) {
            $handler = static function () { return null; }; // a visitor sees no dump and nothing is recorded
        }

        $install = static function () use ($varDumper, $handler) {
            if (!class_exists($varDumper, false)) {
                return false;
            }
            unset($_SERVER['VAR_DUMPER_FORMAT']);
            try {
                call_user_func(array($varDumper, 'setHandler'), $handler);
            } finally {
                $_SERVER['VAR_DUMPER_FORMAT'] = 'server';
            }

            return true;
        };

        // opcache.preload may already have declared the class.
        if ($install()) {
            return;
        }

        // Composer registers its autoloader PREPENDED, ahead of anything this
        // file could register, so the reliable hook is to declare the project's
        // own VarDumper class now. The class has no parent or interfaces, so this
        // loads nothing else; Composer later finds it declared and skips it.
        if ($root !== '') {
            $file = rtrim($root, '/\\') . '/vendor/symfony/var-dumper/VarDumper.php';
            if (is_file($file)) {
                require_once $file;
                if ($install()) {
                    return;
                }
            }
        }

        // Fallback for a custom vendor dir with a non-prepended autoloader: catch
        // the VarDumper class on its way in through spl autoload.
        $hook = null;
        $hook = static function ($class) use (&$hook, $varDumper, $install) {
            static $done = false;
            if ($done || $class !== $varDumper) {
                return;
            }
            $done = true;
            try {
                foreach (spl_autoload_functions() as $loader) {
                    if ($loader === $hook) {
                        continue;
                    }
                    try {
                        call_user_func($loader, $class);
                    } catch (\Throwable $e) {
                        // try the next loader
                    }
                    if (class_exists($class, false)) {
                        break;
                    }
                }
                $install();
            } catch (\Throwable $e) {
                // var-dumper not installed: nothing to capture
            }
        };
        spl_autoload_register($hook, true, true);
    } catch (\Throwable $e) {
        // The prepend must never break a request.
    }
})();
