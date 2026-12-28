// The page reads the site every two seconds while its dev server starts. An answer from before the
// start that came last put "stopped" back over "running", and nothing asked again.
import { describe, expect, it } from 'vitest';
import { siteDetailLoader } from '../detail-load';

function page() {
  const answers: { ok: (state: string) => void; fail: (why: string) => void }[] = [];
  const shown: string[] = [];
  const load = siteDetailLoader(
    {
      detail: () => new Promise<string>((ok, no) => answers.push({ ok, fail: (why) => no(new Error(why)) })),
      node: async () => `node ${shown.length}`,
    },
    {
      detail: (d) => shown.push(d),
      notFound: () => shown.push('not found'),
      failed: (why) => shown.push(`failed: ${why}`),
      node: () => {},
    },
  );
  return { answers, shown, load };
}

describe('the reads of a site page', () => {
  it('keeps the newer answer when an older one comes late', async () => {
    const { answers, shown, load } = page();
    const reads = [load(), load(), load()];
    answers[1].ok('running');
    await reads[1];
    answers[0].ok('stopped');
    answers[2].fail('Site not found: shop');
    await Promise.all(reads);
    expect(shown).toEqual(['running', 'not found']);
  });

  it('drops an old failure, and shows each answer of a slow engine', async () => {
    const { answers, shown, load } = page();
    const reads = [load(), load(), load()];
    answers[0].ok('starting');
    await reads[0];
    answers[2].ok('running');
    await reads[2];
    answers[1].fail('timed out');
    await reads[1];
    expect(shown).toEqual(['starting', 'running']);
  });

  it('shows an older answer after a newer read that failed', async () => {
    const { answers, shown, load } = page();
    const reads = [load(), load()];
    answers[1].fail('timed out');
    await reads[1];
    answers[0].ok('running');
    await reads[0];
    expect(shown).toEqual(['failed: timed out', 'running']);
  });

  it('keeps the newer Node info too', async () => {
    const answers: ((n: string) => void)[] = [];
    const shown: string[] = [];
    const load = siteDetailLoader(
      { detail: async () => 'd', node: () => new Promise<string>((ok) => answers.push(ok)) },
      { detail: () => {}, notFound: () => {}, failed: () => {}, node: (n) => shown.push(n) },
    );
    const reads = [load(), load()];
    await Promise.resolve();
    await Promise.resolve();
    answers[1]('24');
    await reads[1];
    answers[0]('22');
    await reads[0];
    expect(shown).toEqual(['24']);
  });

  it('counts a Node read from when it began, not from when its load did', async () => {
    const details: (() => void)[] = [];
    const versions = ['22', '24'];
    const shown: string[] = [];
    const load = siteDetailLoader(
      { detail: () => new Promise<string>((ok) => details.push(() => ok('d'))), node: async () => versions.shift()! },
      { detail: () => {}, notFound: () => {}, failed: () => {}, node: (n) => shown.push(n) },
    );
    const reads = [load(), load()];
    details[1]();
    await reads[1];
    details[0]();
    await reads[0];
    expect(shown).toEqual(['22', '24']);
  });
});
