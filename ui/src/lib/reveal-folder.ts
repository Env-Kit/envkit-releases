/**
 * i18n key for the "open the project's folder in the file manager" action,
 * named after the platform's own file manager: "Show in Finder" on macOS,
 * "Show in Explorer" on Windows, "Show in file manager" on Linux (no one file
 * manager there). Pass `envkit.platform`; unknown stays Explorer (Windows-first).
 */
export function revealFolderLabelKey(
  platform: string | undefined,
): 'siteDetail.showInFinder' | 'siteDetail.showInExplorer' | 'siteDetail.showInFileManager' {
  if (platform === 'darwin') return 'siteDetail.showInFinder';
  if (platform === 'linux') return 'siteDetail.showInFileManager';
  return 'siteDetail.showInExplorer';
}
