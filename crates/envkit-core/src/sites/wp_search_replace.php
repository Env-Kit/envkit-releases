<?php
// EnvKit: Sites -> Duplicate. Replaces the old site's URL and folder with the copy's in a copied
// WordPress database, keeping serialized PHP values valid.
//
//   php wp_search_replace.php <job.json>              the database (connection from ENVKIT_SR_*)
//   php wp_search_replace.php --value <job.json> <in>  one value from a file, printed (tests)
//
// The job: {"pairs": [{"from", "to", "boundary"}], "prefix": "wp_", "newUrl": "https://x.test",
// "skipColumns": ["guid"]}. A pair with "boundary" only matches when no letter, digit or '-'
// follows (a host: //shop.test never turns //shop.testing into something else).
//
// Each value is replaced in one pass (the longest "from" wins at a position, and a replaced part
// is never looked at again). A serialized value is unserialized without classes
// (allowed_classes=false), its strings replaced (nested serialized strings too) and serialized
// again; one that holds objects (they come back as incomplete classes) is rewritten token by
// token instead, each string's length set to its new length. A value that looks serialized but
// can't be read either way is left as it is and counted in "skipped".
// Connection: ENVKIT_SR_HOST, ENVKIT_SR_PORT, ENVKIT_SR_SOCKET, ENVKIT_SR_USER, ENVKIT_SR_PASS,
// ENVKIT_SR_DB. Prints one JSON line: {"tables", "rows", "cells", "skipped", "home"}.

error_reporting(E_ALL & ~E_DEPRECATED);

function ek_fail($msg)
{
    fwrite(STDERR, $msg . "\n");
    exit(1);
}

function ek_build(array $pairs)
{
    usort($pairs, function ($a, $b) {
        return strlen($b['from']) <=> strlen($a['from']);
    });
    $alts = array();
    $map = array();
    foreach ($pairs as $p) {
        $from = (string) $p['from'];
        $to = (string) $p['to'];
        if ($from === '' || $from === $to || isset($map[$from])) {
            continue;
        }
        $map[$from] = $to;
        $alts[] = preg_quote($from, '~') . (empty($p['boundary']) ? '' : '(?![A-Za-z0-9-])');
    }
    return array('re' => $alts ? '~(?:' . implode('|', $alts) . ')~' : null, 'map' => $map, 'needles' => array_keys($map));
}

function ek_has_needle($s, $sr)
{
    foreach ($sr['needles'] as $n) {
        if (strpos($s, $n) !== false) {
            return true;
        }
    }
    return false;
}

function ek_str($s, $sr, &$hit)
{
    if ($sr['re'] === null || !ek_has_needle($s, $sr)) {
        return $s;
    }
    $map = $sr['map'];
    $out = preg_replace_callback($sr['re'], function ($m) use ($map) {
        return $map[$m[0]];
    }, $s);
    if ($out === null) {
        // PCRE gave up (a huge value): strtr is also one pass, longest first, without the boundary.
        $out = strtr($s, $map);
    }
    if ($out !== $s) {
        $hit = true;
    }
    return $out;
}

function ek_looks_serialized($s)
{
    $t = trim($s);
    if ($t === 'N;') {
        return true;
    }
    if (strlen($t) < 4 || $t[1] !== ':') {
        return false;
    }
    $last = substr($t, -1);
    if ($last !== ';' && $last !== '}') {
        return false;
    }
    return strpos('abidsOCE', $t[0]) !== false;
}

function ek_value($s, $sr, &$hit, &$skipped, $depth = 0)
{
    if (!is_string($s) || $s === '' || !ek_has_needle($s, $sr)) {
        return $s;
    }
    if ($depth < 10 && ek_looks_serialized($s)) {
        $r = ek_unserialized($s, $sr, $hit, $skipped, $depth);
        if ($r !== null) {
            return $r;
        }
        $r = ek_walk($s, $sr, $hit, $skipped, $depth);
        if ($r !== null) {
            return $r;
        }
        $skipped++;
        return $s;
    }
    return ek_str($s, $sr, $hit);
}

function ek_has_object($v)
{
    if (is_object($v)) {
        return true;
    }
    if (is_array($v)) {
        foreach ($v as $x) {
            if (ek_has_object($x)) {
                return true;
            }
        }
    }
    return false;
}

function ek_unserialized($s, $sr, &$hit, &$skipped, $depth)
{
    if ($s === 'b:0;') {
        return $s;
    }
    $v = @unserialize($s, array('allowed_classes' => false));
    if ($v === false || ek_has_object($v)) {
        return null;
    }
    $h = false;
    $nv = ek_walk_value($v, $sr, $h, $skipped, $depth + 1);
    if (!$h) {
        return $s;
    }
    $hit = true;
    return serialize($nv);
}

function ek_walk_value($v, $sr, &$hit, &$skipped, $depth)
{
    if (is_string($v)) {
        return ek_value($v, $sr, $hit, $skipped, $depth);
    }
    if (is_array($v)) {
        foreach ($v as $k => $x) {
            $v[$k] = ek_walk_value($x, $sr, $hit, $skipped, $depth);
        }
    }
    return $v;
}

// The token walker: copies the serialized text, every string payload replaced and its length
// set again. Objects (O:, C:) are never instantiated. Null when the text is not well formed.
function ek_walk($s, $sr, &$hit, &$skipped, $depth)
{
    $p = 0;
    $out = '';
    $h = false;
    if (!ek_tok($s, $p, $out, $sr, $h, $skipped, $depth, true) || $p !== strlen($s)) {
        return null;
    }
    if (!$h) {
        return $s;
    }
    $hit = true;
    return $out;
}

function ek_tok($s, &$p, &$out, $sr, &$hit, &$skipped, $depth, $replace)
{
    $n = strlen($s);
    if ($p >= $n) {
        return false;
    }
    $t = $s[$p];
    if ($t === 'N') {
        if (substr($s, $p, 2) !== 'N;') {
            return false;
        }
        $out .= 'N;';
        $p += 2;
        return true;
    }
    if ($p + 1 >= $n || $s[$p + 1] !== ':') {
        return false;
    }
    switch ($t) {
        case 'b':
        case 'i':
        case 'd':
        case 'r':
        case 'R':
            $e = strpos($s, ';', $p);
            if ($e === false) {
                return false;
            }
            $out .= substr($s, $p, $e - $p + 1);
            $p = $e + 1;
            return true;
        case 's':
        case 'E':
            if (!preg_match('/\G[sE]:(\d+):"/', $s, $m, 0, $p)) {
                return false;
            }
            $len = (int) $m[1];
            $start = $p + strlen($m[0]);
            if ($start + $len + 2 > $n || substr($s, $start + $len, 2) !== '";') {
                return false;
            }
            $str = substr($s, $start, $len);
            if ($t === 's' && $replace) {
                $str = ek_value($str, $sr, $hit, $skipped, $depth + 1);
            }
            $out .= $t . ':' . strlen($str) . ':"' . $str . '";';
            $p = $start + $len + 2;
            return true;
        case 'a':
        case 'O':
            $re = $t === 'a' ? '/\Ga:(\d+):\{/' : '/\GO:\d+:"[^"]*":(\d+):\{/';
            if (!preg_match($re, $s, $m, 0, $p)) {
                return false;
            }
            $out .= $m[0];
            $p += strlen($m[0]);
            $count = (int) $m[1];
            for ($i = 0; $i < $count; $i++) {
                // The key is kept as it is, the value replaced.
                if (!ek_tok($s, $p, $out, $sr, $hit, $skipped, $depth, false) || !ek_tok($s, $p, $out, $sr, $hit, $skipped, $depth, $replace)) {
                    return false;
                }
            }
            if ($p >= $n || $s[$p] !== '}') {
                return false;
            }
            $out .= '}';
            $p++;
            return true;
        case 'C':
            if (!preg_match('/\G(C:\d+:"[^"]*":)(\d+):\{/', $s, $m, 0, $p)) {
                return false;
            }
            $len = (int) $m[2];
            $start = $p + strlen($m[0]);
            if ($start + $len + 1 > $n || $s[$start + $len] !== '}') {
                return false;
            }
            $data = substr($s, $start, $len);
            if ($replace) {
                $data = ek_value($data, $sr, $hit, $skipped, $depth + 1);
            }
            $out .= $m[1] . strlen($data) . ':{' . $data . '}';
            $p = $start + $len + 1;
            return true;
    }
    return false;
}

function ek_job($file)
{
    $job = json_decode((string) @file_get_contents($file), true);
    if (!is_array($job) || !isset($job['pairs']) || !is_array($job['pairs'])) {
        ek_fail("Not a search-replace job: $file");
    }
    return $job;
}

function ek_ident($name)
{
    return '`' . str_replace('`', '``', $name) . '`';
}

function ek_like($db, $needle)
{
    return "'%" . $db->real_escape_string(addcslashes($needle, '\\%_')) . "%'";
}

$args = array_slice($argv, 1);
if (count($args) === 3 && $args[0] === '--value') {
    $sr = ek_build(ek_job($args[1])['pairs']);
    $hit = false;
    $skipped = 0;
    echo ek_value((string) file_get_contents($args[2]), $sr, $hit, $skipped);
    exit(0);
}
if (count($args) !== 1) {
    ek_fail('usage: wp_search_replace.php <job.json>');
}
if (!extension_loaded('mysqli')) {
    ek_fail('The mysqli extension is not available in this PHP.');
}
$job = ek_job($args[0]);
$pairs = $job['pairs'];
$prefix = isset($job['prefix']) ? (string) $job['prefix'] : 'wp_';
$newUrl = isset($job['newUrl']) ? (string) $job['newUrl'] : '';
$skipColumns = array_map('strtolower', isset($job['skipColumns']) ? $job['skipColumns'] : array('guid'));

mysqli_report(MYSQLI_REPORT_OFF);
$db = mysqli_init();
$socket = getenv('ENVKIT_SR_SOCKET');
$ok = @$db->real_connect(
    (string) getenv('ENVKIT_SR_HOST'),
    (string) getenv('ENVKIT_SR_USER'),
    (string) getenv('ENVKIT_SR_PASS'),
    (string) getenv('ENVKIT_SR_DB'),
    (int) getenv('ENVKIT_SR_PORT'),
    $socket ? $socket : null
);
if (!$ok) {
    ek_fail('Could not connect to the copied database: ' . mysqli_connect_error());
}
$db->set_charset('utf8mb4');

// The home URL the database itself has: when it is not on the old host (an imported site still
// on http://localhost/shop), it maps to the copy's URL as well.
$home = null;
$res = @$db->query('SELECT option_value FROM ' . ek_ident($prefix . 'options') . " WHERE option_name = 'home' LIMIT 1");
if ($res) {
    $row = $res->fetch_row();
    $home = $row ? rtrim((string) $row[0], '/') : null;
    $res->free();
}
if ($home !== null && $home !== '' && $newUrl !== '') {
    $probe = ek_build($pairs);
    $h = false;
    if (ek_str($home, $probe, $h) === $home) {
        $pairs[] = array('from' => $home, 'to' => $newUrl, 'boundary' => true);
        $pairs[] = array('from' => str_replace('/', '\\/', $home), 'to' => str_replace('/', '\\/', $newUrl), 'boundary' => true);
    }
}
$sr = ek_build($pairs);
if ($sr['re'] === null) {
    echo json_encode(array('tables' => 0, 'rows' => 0, 'cells' => 0, 'skipped' => 0, 'home' => $home)), "\n";
    exit(0);
}

$stats = array('tables' => 0, 'rows' => 0, 'cells' => 0, 'skipped' => 0, 'home' => $home);
$tables = $db->query("SHOW FULL TABLES WHERE Table_type = 'BASE TABLE'");
if (!$tables) {
    ek_fail('Could not list the tables: ' . $db->error);
}
$names = array();
while ($r = $tables->fetch_row()) {
    $names[] = $r[0];
}
$tables->free();

foreach ($names as $table) {
    $stats['tables']++;
    $cols = $db->query('SHOW COLUMNS FROM ' . ek_ident($table));
    if (!$cols) {
        ek_fail("Could not read the columns of $table: " . $db->error);
    }
    $pk = array();
    $text = array();
    while ($c = $cols->fetch_assoc()) {
        if ($c['Key'] === 'PRI') {
            $pk[] = $c['Field'];
        }
        if (preg_match('/char|text|blob|json/i', $c['Type']) && !in_array(strtolower($c['Field']), $skipColumns, true)) {
            $text[] = $c['Field'];
        }
    }
    $cols->free();
    $changedRows = array();
    foreach ($text as $col) {
        $likes = array();
        foreach ($sr['needles'] as $needle) {
            $likes[] = ek_ident($col) . ' LIKE ' . ek_like($db, $needle);
        }
        $select = array_merge($pk, array($col));
        $sql = 'SELECT ' . implode(', ', array_map('ek_ident', $select)) . ' FROM ' . ek_ident($table) . ' WHERE ' . implode(' OR ', $likes);
        $res = $db->query($sql);
        if (!$res) {
            ek_fail("Could not read $table.$col: " . $db->error);
        }
        $rows = $res->fetch_all(MYSQLI_ASSOC);
        $res->free();
        if (!$rows) {
            continue;
        }
        $where = $pk ? implode(' AND ', array_map(function ($k) {
            return ek_ident($k) . ' = ?';
        }, $pk)) : 'BINARY ' . ek_ident($col) . ' = ? LIMIT 1';
        $stmt = $db->prepare('UPDATE ' . ek_ident($table) . ' SET ' . ek_ident($col) . ' = ? WHERE ' . $where);
        if (!$stmt) {
            ek_fail("Could not update $table.$col: " . $db->error);
        }
        foreach ($rows as $row) {
            $old = $row[$col];
            if ($old === null) {
                continue;
            }
            $hit = false;
            $new = ek_value($old, $sr, $hit, $stats['skipped']);
            if (!$hit || $new === $old) {
                continue;
            }
            $params = array($new);
            if ($pk) {
                foreach ($pk as $k) {
                    $params[] = $row[$k];
                }
            } else {
                $params[] = $old;
            }
            $types = str_repeat('s', count($params));
            $stmt->bind_param($types, ...$params);
            if (!$stmt->execute()) {
                ek_fail("Could not update $table.$col: " . $stmt->error);
            }
            $stats['cells']++;
            $changedRows[$pk ? implode("\0", array_map(function ($k) use ($row) {
                return (string) $row[$k];
            }, $pk)) : $col . "\0" . count($changedRows)] = true;
        }
        $stmt->close();
    }
    $stats['rows'] += count($changedRows);
}
echo json_encode($stats), "\n";
