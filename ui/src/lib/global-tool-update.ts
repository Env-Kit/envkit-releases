/**
 * Tools → Global CLI tools: whether an installed tool's row offers Update.
 *
 * Only when the latest-version check found a newer release. Every installed row
 * used to carry an Update button (ghost when current), so a tool that was up to
 * date, or whose latest version couldn't be looked up, still showed Update and
 * removing + reinstalling never made it go away (#172).
 */
export function globalToolShowsUpdate(
  tool: { installed: boolean; version: string | null },
  info: { latest: string | null; updateAvailable: boolean } | undefined,
): boolean {
  return Boolean(tool.installed && tool.version && info?.latest && info.updateAvailable);
}
