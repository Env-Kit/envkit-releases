import { describe, expect, it } from 'vitest';
import { announcementLink } from '../announcement-link';

describe('announcementLink', () => {
  it('keeps an https link', () => {
    const url = 'https://www.producthunt.com/products/envkit?utm_source=app';
    expect(announcementLink({ linkUrl: url })).toBe(url);
  });

  it('gives no button without a link (old backend shape)', () => {
    expect(announcementLink({})).toBeNull();
  });

  it('refuses anything but https', () => {
    for (const linkUrl of ['http://example.com', 'file:///C:/Windows', 'javascript:alert(1)', 'not a url', '']) {
      expect(announcementLink({ linkUrl })).toBeNull();
    }
  });
});
