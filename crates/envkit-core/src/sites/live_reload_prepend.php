<?php
// EnvKit browser auto-refresh — generated on every apply, do not edit.
if (PHP_SAPI === 'cli' || PHP_SAPI === 'phpdbg') {
    return;
}
if (isset($_SERVER['ENVKIT_VISITOR']) && $_SERVER['ENVKIT_VISITOR'] === 'share') {
    return; // a visitor of a share: no script, and a visitor's save reloads nobody
}
$__envkitLiveSites = @include __DIR__ . '/sites.php';
if (!is_array($__envkitLiveSites) || !$__envkitLiveSites) {
    unset($__envkitLiveSites);
    return;
}
$__envkitLiveFile = isset($_SERVER['SCRIPT_FILENAME']) ? str_replace('\\', '/', (string) $_SERVER['SCRIPT_FILENAME']) : '';
$__envkitLiveSite = null;
$__envkitLivePath = '';
$__envkitLiveLength = -1;
foreach ($__envkitLiveSites as $__envkitLiveRoot => $__envkitLiveName) {
    $__envkitLiveRoot = rtrim((string) $__envkitLiveRoot, '/');
    // The longest one: a site's folder can be inside another site's.
    if ($__envkitLiveFile !== '' && strlen($__envkitLiveRoot) > $__envkitLiveLength && stripos($__envkitLiveFile, $__envkitLiveRoot . '/') === 0) {
        $__envkitLiveLength = strlen($__envkitLiveRoot);
        $__envkitLiveSite = (string) $__envkitLiveName;
        $__envkitLivePath = substr($__envkitLiveFile, $__envkitLiveLength);
    }
}
unset($__envkitLiveSites, $__envkitLiveFile, $__envkitLiveRoot, $__envkitLiveName, $__envkitLiveLength);
if ($__envkitLiveSite === null) {
    unset($__envkitLiveSite, $__envkitLivePath);
    return;
}
// "Reload on database changes": a write request (any response type — a
// Gutenberg save is a JSON REST call) reports itself once it has finished;
// EnvKit filters out the background noise and reloads the site's other tabs.
// db.php is only read for writes, so a GET costs nothing extra.
$__envkitLiveMethod = isset($_SERVER['REQUEST_METHOD']) ? strtoupper((string) $_SERVER['REQUEST_METHOD']) : '';
if (in_array($__envkitLiveMethod, ['POST', 'PUT', 'PATCH', 'DELETE'], true) && function_exists('fsockopen')) {
    $__envkitLiveDb = @include __DIR__ . '/db.php';
    if (is_array($__envkitLiveDb) && !empty($__envkitLiveDb['sites'][$__envkitLiveSite])) {
        register_shutdown_function(static function ($site, $method, $port, $token) {
            try {
                $uri = isset($_SERVER['REQUEST_URI']) ? (string) $_SERVER['REQUEST_URI'] : '';
                $status = http_response_code();
                $action = isset($_REQUEST['action']) && is_string($_REQUEST['action']) ? substr($_REQUEST['action'], 0, 100) : '';
                $livewire = null;
                if (stripos($uri, '/livewire') !== false) {
                    $raw = @file_get_contents('php://input', false, null, 0, 1048576);
                    $data = is_string($raw) && $raw !== '' ? @json_decode($raw, true) : null;
                    if (is_array($data) && isset($data['components']) && is_array($data['components'])) {
                        $livewire = [];
                        foreach ($data['components'] as $component) {
                            if (!is_array($component) || !isset($component['calls']) || !is_array($component['calls'])) {
                                continue;
                            }
                            foreach ($component['calls'] as $call) {
                                $livewire[] = is_array($call) && isset($call['method']) && is_string($call['method']) ? $call['method'] : '?';
                            }
                        }
                    } elseif (is_array($data) && isset($data['fingerprint'], $data['updates']) && is_array($data['updates'])) {
                        $livewire = [];
                        foreach ($data['updates'] as $update) {
                            $type = is_array($update) && isset($update['type']) ? $update['type'] : '';
                            if ($type === 'callMethod') {
                                $livewire[] = isset($update['payload']['method']) && is_string($update['payload']['method']) ? $update['payload']['method'] : '?';
                            } elseif ($type !== 'syncInput') {
                                $livewire[] = '$' . (is_string($type) ? $type : '?');
                            }
                        }
                    }
                }
                $body = json_encode([
                    'site' => $site,
                    'method' => $method,
                    'uri' => $uri,
                    'status' => is_int($status) ? $status : 0,
                    'action' => $action,
                    'referer' => isset($_SERVER['HTTP_REFERER']) ? (string) $_SERVER['HTTP_REFERER'] : '',
                    'livewire' => $livewire === null ? null : array_slice($livewire, 0, 50),
                ], JSON_UNESCAPED_SLASHES | (defined('JSON_INVALID_UTF8_SUBSTITUTE') ? JSON_INVALID_UTF8_SUBSTITUTE : 0));
                if (!is_string($body)) {
                    return;
                }
                $fp = @fsockopen('127.0.0.1', $port, $errno, $errstr, 0.2);
                if (!$fp) {
                    return;
                }
                @stream_set_timeout($fp, 0, 200000);
                @fwrite($fp, "POST /db-change HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n"
                    . 'x-envkit-token: ' . $token . "\r\nContent-Length: " . strlen($body) . "\r\nConnection: close\r\n\r\n" . $body);
                @fgets($fp, 64);
                @fclose($fp);
            } catch (\Throwable $e) {
                // never let the notifier break the app's response
            }
        }, $__envkitLiveSite, $__envkitLiveMethod, (int) ($__envkitLiveDb['port'] ?? 0), (string) ($__envkitLiveDb['token'] ?? ''));
    }
    unset($__envkitLiveDb);
}
// "Don't reload the WordPress dashboard": its pages get no script, so nothing unsaved there is lost.
// A page of the site can be shown in a frame of the dashboard (a page builder's canvas); the script
// sees that itself, since a browser says so in a header only over HTTPS. It can't look into a page of
// another address (the dashboard on an alias of the site), so in a frame of one it stops too.
$__envkitLiveSkip = @include __DIR__ . '/skip-admin.php';
$__envkitLiveSkip = is_array($__envkitLiveSkip) && !empty($__envkitLiveSkip[$__envkitLiveSite]);
$__envkitLiveAdmin = $__envkitLiveSkip && stripos($__envkitLivePath, '/wp-admin/') !== false;
// The reload script goes into a page the browser shows. Browsers ask for one with `text/html`; a
// piece of a page that htmx, Livewire, Inertia, Turbo or jQuery puts into an open one is left alone.
if (!$__envkitLiveAdmin && $__envkitLiveMethod !== 'HEAD'
    && stripos(isset($_SERVER['HTTP_ACCEPT']) ? (string) $_SERVER['HTTP_ACCEPT'] : '', 'text/html') !== false
    && !array_intersect_key($_SERVER, ['HTTP_HX_REQUEST' => 1, 'HTTP_X_LIVEWIRE' => 1, 'HTTP_X_INERTIA' => 1, 'HTTP_X_PJAX' => 1, 'HTTP_TURBO_FRAME' => 1])
    && strcasecmp(isset($_SERVER['HTTP_X_REQUESTED_WITH']) ? (string) $_SERVER['HTTP_X_REQUESTED_WITH'] : '', 'XMLHttpRequest') !== 0
) {
    // Ours holds what the buffer under it holds (php.ini's output_buffering, or zlib's), so the app
    // can still read it, clean it and send headers for as long as without us. With none under it: up
    // to 1 MB, because an app that sees a buffer (ob_get_level()) relies on it and starts none. PHP
    // can't hide ours, so a bare flush() waits there; ob_flush() and then flush() sends at once.
    $__envkitLiveOver = '';
    $__envkitLiveOb = ob_get_status();
    $__envkitLiveSize = isset($__envkitLiveOb['chunk_size']) ? (int) $__envkitLiveOb['chunk_size'] : 1048576;
    if (ob_get_level() === 1 && ob_get_length() === 0 && isset($__envkitLiveOb['name'])) {
        if ($__envkitLiveOb['name'] === 'default output handler') {
            ob_end_clean(); // output_buffering: ours takes its place, so ob_get_level() stays 1
        } elseif (strcasecmp($__envkitLiveOb['name'], (string) ini_get('output_handler')) === 0 && ob_end_clean()) {
            // php.ini's output_handler stays the one on top, the one the app flushes or ends. It
            // does the holding, so ours passes everything on.
            $__envkitLiveOver = $__envkitLiveOb['name'];
            $__envkitLiveSize = 1;
        }
    }
    ob_start(static function ($buffer, $phase) use ($__envkitLiveSite, $__envkitLiveSkip) {
        static $begun = false, $done = false, $tail = '', $body = false;
        if ($phase & PHP_OUTPUT_HANDLER_CLEAN) {
            return ''; // thrown away by the app
        }
        if ($done) {
            return $buffer;
        }
        $sized = false;
        if ($buffer !== '' && (!$begun || !headers_sent())) {
            $done = in_array(http_response_code(), [204, 205, 206, 304], true);
            foreach (headers_list() as $header) {
                if (stripos($header, 'content-type:') === 0 && stripos($header, 'text/html') === false) {
                    $done = true;
                } elseif (!$begun && !headers_sent() && preg_match('/^content-length:\s*(\d+)\s*$/i', $header, $length) && (int) $length[1] === strlen($buffer)) {
                    $sized = true; // the whole page is in this piece: its length can still be corrected
                } elseif (preg_match('/^(content-encoding|content-length|content-range):|^content-disposition:\s*attachment/i', $header)) {
                    $done = true; // the length, the encoding or the file would be wrong
                }
            }
            $begun = true;
            if ($done) {
                return $buffer;
            }
        }
        // $tail: the last bytes that already left, for a tag cut in two.
        $text = $tail . $buffer;
        $at = stripos($text, '</head>');
        if ($at !== false) {
            $at -= strlen($tail);
            $at = $at < 0 ? $at + 7 : $at; // the tag's start has left: right behind it does as well
        } else {
            $body = $body || stripos($text, '</body>') !== false;
            $tail = (string) substr($text, -6);
            if (!$body || !($sized || $phase & PHP_OUTPUT_HANDLER_FINAL)) {
                return $buffer;
            }
            // A page without a head: before its last </body>, or at the end when that has left.
            $at = strripos($buffer, '</body>');
            $at = $at === false ? strlen($buffer) : $at;
        }
        $done = true;
        $name = json_encode($__envkitLiveSite, JSON_HEX_TAG | JSON_HEX_AMP | JSON_HEX_APOS | JSON_HEX_QUOT);
        $script = '<script>(function(){if(window.__envkitLiveReload||!window.EventSource)return;'
            . ($__envkitLiveSkip ? "try{if(top!==window&&top.location.pathname.indexOf('/wp-admin/')!==-1)return;}catch(x){return;}" : '')
            . 'window.__envkitLiveReload=true;'
            . "var es=new EventSource('/__envkit/live-reload/events?site='+encodeURIComponent(" . $name . '));'
            . "es.addEventListener('reload',function(){es.close();location.reload();});"
            // db-change: skip the tab that made the change — the page it was sent
            // from (Referer), a tab the user touched in the last 3 s (an XHR save
            // followed by pushState), or one that is submitting/unloading.
            . 'var busy=0,gone=false,mark=function(){busy=Date.now();};'
            . '["pointerdown","keydown"].forEach(function(t){addEventListener(t,mark,true);});'
            . 'addEventListener("submit",function(){gone=true;setTimeout(function(){gone=false;},5000);},true);'
            . 'addEventListener("pagehide",function(){gone=true;});addEventListener("pageshow",function(){gone=false;});'
            . 'es.addEventListener("db-change",function(e){var d={};try{d=JSON.parse(e.data)||{};}catch(x){}'
            . 'if(gone||Date.now()-busy<3000)return;'
            . 'if((d.pages||[]).indexOf(location.origin+location.pathname)!==-1)return;'
            . 'es.close();location.reload();});'
            . '})();</script>';
        if ($sized) {
            header('Content-Length: ' . (strlen($buffer) + strlen($script)));
        }
        return substr($buffer, 0, $at) . $script . substr($buffer, $at);
    }, $__envkitLiveSize, PHP_OUTPUT_HANDLER_STDFLAGS);
    if ($__envkitLiveOver !== '') {
        ob_start($__envkitLiveOver);
    }
    unset($__envkitLiveSize, $__envkitLiveOver, $__envkitLiveOb);
}
unset($__envkitLiveMethod, $__envkitLiveSite, $__envkitLivePath, $__envkitLiveAdmin, $__envkitLiveSkip);
