import { describe, expect, it } from 'vitest';
import { revealFolderLabelKey } from '../reveal-folder';

describe('revealFolderLabelKey', () => {
  it('names Finder on macOS', () => {
    expect(revealFolderLabelKey('darwin')).toBe('siteDetail.showInFinder');
  });

  it.each(['win32', undefined])('names Explorer on %s', (platform) => {
    expect(revealFolderLabelKey(platform)).toBe('siteDetail.showInExplorer');
  });

  it('names the file manager on Linux', () => {
    expect(revealFolderLabelKey('linux')).toBe('siteDetail.showInFileManager');
  });
});
