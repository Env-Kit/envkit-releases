/** Only an https link gets a button: the URL comes from the server, never open anything else. */
export function announcementLink(a: { linkUrl?: unknown }): string | null {
  if (typeof a.linkUrl !== 'string') return null;
  try {
    return new URL(a.linkUrl).protocol === 'https:' ? a.linkUrl : null;
  } catch {
    return null;
  }
}
