/**
 * The `key` of a keydown event, '' when it has none. Chromium (WebView2) sends a `keydown` that is
 * a plain Event, with no `key`, when the user picks an autofill or datalist suggestion, and a
 * window-wide handler that reads `e.key.length` threw on it.
 */
export const eventKey = (e: { key?: string }): string => e.key ?? '';
