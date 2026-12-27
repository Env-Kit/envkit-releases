import { describe, expect, it } from 'vitest';
import { wordPressAdminFromFields } from '../wordpress';

describe('wordPressAdminFromFields', () => {
  it('builds the admin, trimming everything but the password', () => {
    expect(
      wordPressAdminFromFields(
        { title: '  Shop  ', user: ' admin ', password: ' pass word ', email: ' me@example.com ' },
        'shop',
      ),
    ).toEqual({ title: 'Shop', user: 'admin', password: ' pass word ', email: 'me@example.com' });
  });

  it('falls back to the site name when the title is blank or missing', () => {
    const fields = { user: 'a', password: 'p', email: 'e@x.io' };
    expect(wordPressAdminFromFields({ ...fields, title: '   ' }, 'blog')?.title).toBe('blog');
    expect(wordPressAdminFromFields(fields, 'blog')?.title).toBe('blog');
  });

  it('returns null unless user, password and email are all present', () => {
    const full = { user: 'a', password: 'p', email: 'e@x.io' };
    expect(wordPressAdminFromFields({ ...full, user: '  ' }, 'blog')).toBeNull();
    expect(wordPressAdminFromFields({ ...full, password: '' }, 'blog')).toBeNull();
    expect(wordPressAdminFromFields({ ...full, email: undefined }, 'blog')).toBeNull();
    expect(wordPressAdminFromFields({}, 'blog')).toBeNull();
  });
});
