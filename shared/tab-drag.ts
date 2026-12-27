/**
 * Tab drags between windows (desktop/src/tab_drag.rs): the ghost window that follows the pointer
 * outside every window, the drop marker in the window under it, and what a moving tab carries.
 */

/** Which tabs: Files tabs go to Files windows (and main), Servers tabs to Servers windows (and main). */
export type TabDragKind = 'files' | 'ssh';

export interface TabDragStart {
  kind: TabDragKind;
  /** The tab's name, on the ghost. */
  name: string;
  /** The ghost's hint over nothing that takes the tab, and over a window that does. */
  hintNew: string;
  hintMove: string;
  theme: 'light' | 'dark';
  rtl: boolean;
}

/** The pointer over this window during another window's tab drag, in page pixels. */
export interface TabDragOver {
  kind: TabDragKind;
  x: number;
  y: number;
}

export interface TabDragAPI {
  /** The tab left its window: the ghost opens. Its id, or null where there is none (Wayland). */
  start: (s: TabDragStart) => Promise<number | null>;
  /** The tab is out of its window (true) or back in it (the ghost hides). */
  out: (id: number, out: boolean) => Promise<void>;
  /** Let go or cancelled: the ghost goes. */
  end: (id: number) => Promise<void>;
  /** Another window's tab is dragged over this one (null: it left, or the drag ended). */
  onOver: (cb: (over: TabDragOver | null) => void) => () => void;
  /** What a tab moving to another window carries (`files:<id>`, `ssh:<id>`); every window hears it. */
  carry: (key: string, value: unknown) => Promise<void>;
  onCarry: (cb: (key: string, value: unknown) => void) => () => void;
  /** What was carried before this window opened (its first script). */
  carried: () => Record<string, unknown>;
}
