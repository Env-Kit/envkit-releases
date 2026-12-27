// Databases → ER diagram → Open in browser (erd_server.rs serves this as /envkit-open.js on
// /open/<token>). Fetches the diagram registered under the token once, keeps the database's own
// entry in the tool's "My diagrams" (so opening it again adds no "Shared diagram" and keeps the
// table positions), then moves to the tool with its share link (#s=<payload>).
// prepare() and encode() are the in-app dialog's prepareErdStore / encodeErdPayload
// (ui/src/lib/erd-share.ts); a vitest runs both on the same cases
// (lib/__tests__/erd-open-script.test.ts). Change them together.
(function (root) {
  'use strict';
  var INDEX = 'dbdiga-docs';
  var MAP = 'envkit-erd-map';
  var WORKING_SQL = 'dbdiga-sql';
  var WORKING_LAYOUT = 'dbdiga-layout';
  var LAYOUT_KEYS = ['positions', 'camera', 'annotations', 'hidden', 'manualLinks', 'edgeBends', 'edgeAnchors', 'edgePaths'];

  function b64url(bytes) {
    var bin = '';
    var CH = 0x8000;
    for (var i = 0; i < bytes.length; i += CH) bin += String.fromCharCode.apply(null, bytes.subarray(i, i + CH));
    return btoa(bin).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  }

  async function deflateRaw(bytes) {
    var stream = new CompressionStream('deflate-raw');
    var writer = stream.writable.getWriter();
    writer.write(bytes);
    writer.close();
    return new Uint8Array(await new Response(stream.readable).arrayBuffer());
  }

  async function encode(sql, dialect, layout) {
    var obj = { app: 'dbdiga', version: 1, sql: sql, dialect: dialect };
    if (layout) {
      LAYOUT_KEYS.forEach(function (k) {
        if (layout[k] != null) obj[k] = layout[k];
      });
    }
    var bytes = new TextEncoder().encode(JSON.stringify(obj));
    if (typeof CompressionStream !== 'undefined') {
      try {
        var z = await deflateRaw(bytes);
        if (z.length < bytes.length) return 'z' + b64url(z);
      } catch (e) {
        /* the raw form below */
      }
    }
    return 'r' + b64url(bytes);
  }

  function newId() {
    return Date.now().toString(36) + Math.random().toString(36).slice(2, 6);
  }

  function readJson(storage, key) {
    var raw = storage.getItem(key);
    if (!raw) return null;
    try {
      return JSON.parse(raw);
    } catch (e) {
      return null;
    }
  }

  function isIndex(i) {
    return !!i && typeof i.current === 'string' && Array.isArray(i.docs) && i.docs.every(function (d) {
      return d && typeof d.id === 'string' && typeof d.name === 'string';
    });
  }

  function prepare(storage, key, name) {
    try {
      var stored = readJson(storage, INDEX);
      var idx;
      if (isIndex(stored) && stored.docs.length > 0) {
        idx = stored;
      } else {
        var first = newId();
        idx = { current: first, docs: [{ id: first, name: 'Untitled diagram', updatedAt: Date.now(), tables: 0, hash: '' }] };
      }
      if (!idx.docs.some(function (d) { return d.id === idx.current; })) idx.current = idx.docs[0].id;
      var workingSql = storage.getItem(WORKING_SQL) || '';
      var storedMap = readJson(storage, MAP);
      var map = storedMap && typeof storedMap === 'object' ? storedMap : {};
      var mapped = typeof map[key] === 'string' ? map[key] : undefined;
      var target =
        mapped !== undefined
          ? idx.docs.find(function (d) { return d.id === mapped; })
          : storedMap === null
            ? idx.docs.find(function (d) { return d.name === name; })
            : undefined;
      var layout = null;

      if (target && target.id === idx.current) {
        layout = readJson(storage, WORKING_LAYOUT);
      } else {
        if (workingSql.trim()) {
          var parked = {
            sql: workingSql,
            dialect: storage.getItem('dbdiga-dialect'),
            format: storage.getItem('dbdiga-format'),
            layout: readJson(storage, WORKING_LAYOUT),
          };
          storage.setItem('dbdiga-doc-' + idx.current, JSON.stringify(parked));
        }
        if (target) {
          var saved = readJson(storage, 'dbdiga-doc-' + target.id);
          layout = (saved && saved.layout) || null;
        } else if (!workingSql.trim() && idx.docs.length === 1 && idx.docs[0].name === 'Untitled diagram' && Object.values(map).indexOf(idx.docs[0].id) < 0) {
          target = idx.docs[0];
          target.name = name;
        } else {
          var names = new Set(idx.docs.map(function (d) { return d.name; }));
          var unique = name;
          for (var n = 2; names.has(unique); n++) unique = name + ' ' + n;
          target = { id: newId(), name: unique, updatedAt: Date.now(), tables: 0, hash: '' };
          idx.docs.push(target);
        }
        idx.current = target.id;
      }
      storage.setItem(INDEX, JSON.stringify(idx));
      var nextMap = Object.assign({}, map);
      nextMap[key] = target.id;
      storage.setItem(MAP, JSON.stringify(nextMap));
      storage.removeItem('dbdiga-doc-' + target.id);
      storage.removeItem(WORKING_SQL);
      storage.removeItem(WORKING_LAYOUT);
      return layout && typeof layout === 'object' ? layout : null;
    } catch (e) {
      return null;
    }
  }

  if (root.__ekErdOpenExports) {
    root.__ekErdOpenExports.prepare = prepare;
    root.__ekErdOpenExports.encode = encode;
    return;
  }

  function say(text) {
    var el = document.getElementById('msg');
    if (el) el.textContent = text;
  }

  (async function () {
    var m = /^\/open\/([0-9a-f]{32})$/.exec(location.pathname);
    if (!m) return say('This link is not an ER diagram link.');
    try {
      var res = await fetch('/open/' + m[1] + '/data', { cache: 'no-store' });
      var d = await res.json();
      if (!res.ok) return say(d.error || 'This link has expired. Open the diagram again from EnvKit.');
      var layout = null;
      try {
        if (d.theme === 'dark' || d.theme === 'light') localStorage.setItem('dbdiga-theme', d.theme);
        layout = prepare(localStorage, d.key, d.name);
      } catch (e) {
        /* storage unavailable: the tool still opens the schema */
      }
      var payload = await encode(d.sql, d.dialect, layout);
      location.replace('/index.html#s=' + payload);
    } catch (e) {
      say("Couldn't open the ER diagram: " + (e && e.message ? e.message : e));
    }
  })();
})(globalThis);
