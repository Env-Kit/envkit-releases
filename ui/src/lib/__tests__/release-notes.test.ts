import { describe, expect, it } from 'vitest';
import { parseReleaseNotes, splitCode } from '../release-notes';

describe('parseReleaseNotes', () => {
  it('reads the htmlToText shape (bare headings, • bullets)', () => {
    const notes = [
      'New',
      '',
      '• Scripts: Run now runs a package.json script inside EnvKit.',
      '• Plain php in your own terminal now follows the site.',
      '',
      'Fixes',
      '',
      '• pgAdmin starts even when its log file was created earlier.',
    ].join('\n');
    expect(parseReleaseNotes(notes)).toEqual([
      {
        title: 'New',
        items: [
          { lead: 'Scripts', text: 'Run now runs a package.json script inside EnvKit.' },
          { text: 'Plain php in your own terminal now follows the site.' },
        ],
      },
      { title: 'Fixes', items: [{ text: 'pgAdmin starts even when its log file was created earlier.' }] },
    ]);
  });

  it('reads the markdown shape (##, -, nested, **bold**)', () => {
    const notes = '## New\n- **AI bots** on each site.\n  - Detective finds N+1 queries.\n\n## Notes\n- Mac: accepts both accounts.';
    expect(parseReleaseNotes(notes)).toEqual([
      {
        title: 'New',
        items: [{ text: 'AI bots on each site.' }, { text: 'Detective finds N+1 queries.', nested: true }],
      },
      { title: 'Notes', items: [{ lead: 'Mac', text: 'accepts both accounts.' }] },
    ]);
  });

  it('keeps prose without bullets as paragraphs and joins wrapped bullet lines', () => {
    expect(parseReleaseNotes('A small fix release.\n\n• First line\ncontinues here.')).toEqual([
      { items: [{ text: 'A small fix release.', plain: true }, { text: 'First line continues here.' }] },
    ]);
  });

  it('does not take a long sentence before a colon as a lead-in', () => {
    const [s] = parseReleaseNotes('• If another program already holds the port of PHP: EnvKit moves.');
    expect(s.items[0].lead).toBeUndefined();
  });
});

describe('splitCode', () => {
  it('splits backtick spans out', () => {
    expect(splitCode('Run `php artisan` now')).toEqual([
      { code: false, text: 'Run ' },
      { code: true, text: 'php artisan' },
      { code: false, text: ' now' },
    ]);
  });
});
