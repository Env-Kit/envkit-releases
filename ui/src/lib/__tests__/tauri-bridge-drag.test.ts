// The Tauri build's native file drags (desktop/bridge/envkit-bridge.js): Tauri's drag events
// are replayed on the element under the pointer, a dragleave says where the drag went, and the
// window hears `ek-native-drag-end` when a drag leaves, is cancelled or drops, so a drop zone
// never stays lit.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

type Fired = { on: string; type: string; related?: unknown };

function loadBridge() {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const listeners: Record<string, (e: { payload: unknown }) => void> = {};
  const fired: Fired[] = [];
  const windowEvents: { type: string; reason: unknown }[] = [];
  const el = (name: string) => ({ name, dispatchEvent: (ev: { type: string; relatedTarget?: unknown }) => fired.push({ on: name, type: ev.type, related: ev.relatedTarget && (ev.relatedTarget as { name: string }).name }) });
  const zone = el('zone');
  const row = el('row');
  let under: unknown = zone;
  class CustomEvent {
    type: string;
    detail: unknown;
    constructor(type: string, init?: { detail?: unknown }) {
      this.type = type;
      this.detail = init?.detail;
    }
  }
  const ctx: Record<string, unknown> = {
    window: {
      devicePixelRatio: 1,
      __TAURI__: {
        core: { invoke: async () => null },
        event: { listen: (name: string, cb: (e: { payload: unknown }) => void) => ((listeners[name] = cb), Promise.resolve(() => {})) },
      },
      addEventListener() {},
      removeEventListener() {},
      dispatchEvent: (e: CustomEvent) => (windowEvents.push({ type: e.type, reason: (e.detail as { reason?: unknown })?.reason }), true),
    },
    document: { elementFromPoint: () => under, activeElement: null, body: el('body'), addEventListener() {}, documentElement: {} },
    navigator: { userAgent: 'node', platform: 'Win32' },
    localStorage: { setItem() {}, getItem() { return null; } },
    console,
    setTimeout: () => 0,
    clearTimeout: () => {},
    TextEncoder,
    TextDecoder,
    URL,
    Promise,
    Date,
    Event: class {
      type: string;
      constructor(type: string) {
        this.type = type;
      }
    },
    CustomEvent,
    File,
    WeakMap,
  };
  vm.createContext(ctx);
  vm.runInContext(src, ctx);
  return { listeners, fired, windowEvents, zone, row, setUnder: (x: unknown) => (under = x) };
}

describe('tauri bridge: native drags', () => {
  it('replays the drag, says where a dragleave went, and ends it on leave and on drop', () => {
    const b = loadBridge();
    b.listeners['tauri://drag-enter']({ payload: { position: { x: 5, y: 5 } } });
    expect(b.fired.map((f) => `${f.on}:${f.type}`)).toEqual(['zone:dragenter', 'zone:dragover']);
    b.setUnder(b.row);
    b.listeners['tauri://drag-over']({ payload: { position: { x: 6, y: 6 } } });
    expect(b.fired.find((f) => f.type === 'dragleave')).toEqual({ on: 'zone', type: 'dragleave', related: 'row' });
    // Cancelled in Finder / dragged out of the window: a dragleave to nowhere, then the window hears the end.
    b.listeners['tauri://drag-leave']({ payload: null });
    expect(b.fired.at(-1)).toEqual({ on: 'row', type: 'dragleave', related: null });
    expect(b.windowEvents).toEqual([{ type: 'ek-native-drag-end', reason: 'leave' }]);
    b.listeners['tauri://drag-drop']({ payload: { paths: ['/tmp/a.png'], position: { x: 6, y: 6 } } });
    expect(b.fired.slice(-3).map((f) => `${f.on}:${f.type}`)).toEqual(['row:dragenter', 'row:dragover', 'row:drop']);
    expect(b.windowEvents.at(-1)).toEqual({ type: 'ek-native-drag-end', reason: 'drop' });
  });
});
