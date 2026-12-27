/**
 * The one clipboard write. Resolves false (never throws) when the clipboard is
 * refused (an unfocused window, a webview without permission), so each caller
 * picks its own feedback: a toast, an inline "Copied", or nothing.
 */
export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}
