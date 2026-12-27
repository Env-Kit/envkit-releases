import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';
import { Anim, Emoji, emojiGlyph, isAnimName, isAnimatedEmoji, syncPlayback, type AnimName, type LottieLike } from '../Anim';
import success from '@/assets/anim/success.json';
import failure from '@/assets/anim/failure.json';
import warning from '@/assets/anim/warning.json';
import connected from '@/assets/anim/connected.json';
import empty from '@/assets/anim/empty.json';
import celebrate from '@/assets/anim/celebrate.json';

function fake(totalFrames = 48): LottieLike & { calls: string[] } {
  const calls: string[] = [];
  return {
    calls,
    totalFrames,
    play: vi.fn(() => calls.push('play')),
    pause: vi.fn(() => calls.push('pause')),
    goToAndStop: vi.fn((v: number, isFrame?: boolean) => calls.push(`stop:${v}:${isFrame}`)),
  };
}

describe('syncPlayback', () => {
  it('reduced motion shows the final frame, still, and never plays', () => {
    const a = fake(48);
    expect(syncPlayback(a, { still: true, hidden: false, done: false })).toBe('static');
    expect(a.calls).toEqual(['stop:47:true']);
  });

  it('a hidden window pauses it, showing it again plays', () => {
    const a = fake();
    expect(syncPlayback(a, { still: false, hidden: true, done: false })).toBe('paused');
    expect(syncPlayback(a, { still: false, hidden: false, done: false })).toBe('playing');
    expect(a.calls).toEqual(['pause', 'play']);
  });

  it('a play-once animation that finished is not started again on show', () => {
    const a = fake();
    expect(syncPlayback(a, { still: false, hidden: false, done: true })).toBe('done');
    expect(a.calls).toEqual([]);
  });
});

describe('<Anim>', () => {
  it('renders nothing for an unknown name', () => {
    expect(isAnimName('nope')).toBe(false);
    expect(renderToStaticMarkup(createElement(Anim, { name: 'nope' as AnimName }))).toBe('');
  });

  it('holds a same-size box (and the fallback) before the player loads', () => {
    const html = renderToStaticMarkup(createElement(Anim, { name: 'success', size: 64, fallback: createElement('i', null, 'ok') }));
    expect(html).toContain('width:64px');
    expect(html).toContain('height:64px');
    expect(html).toContain('aria-hidden="true"');
    expect(html).toContain('<i>ok</i>');
  });

  it('a label makes it an image with a name', () => {
    const html = renderToStaticMarkup(createElement(Anim, { name: 'success', label: 'Done' }));
    expect(html).toContain('role="img"');
    expect(html).toContain('aria-label="Done"');
  });
});

describe('<Emoji>', () => {
  it('maps codepoints to the glyph', () => {
    expect(emojiGlyph('1f680')).toBe('🚀');
    expect(emojiGlyph('26a0_fe0f')).toBe('⚠️');
    expect(emojiGlyph('zz')).toBeNull();
    expect(emojiGlyph('110000')).toBeNull();
  });

  it('falls back to the static glyph when not animated or not bundled', () => {
    expect(renderToStaticMarkup(createElement(Emoji, { code: '1f680' }))).toContain('🚀');
    expect(isAnimatedEmoji('1f600')).toBe(false);
    expect(renderToStaticMarkup(createElement(Emoji, { code: '1f600', animated: true }))).toContain('😀');
  });

  it('an animated bundled emoji shows the glyph until the animation loads', () => {
    const html = renderToStaticMarkup(createElement(Emoji, { code: '1f389', animated: true, size: 32 }));
    expect(html).toContain('🎉');
    expect(html).toContain('ek-anim');
  });

  it('renders nothing for a code that is not an emoji', () => {
    expect(renderToStaticMarkup(createElement(Emoji, { code: 'hello' }))).toBe('');
  });
});

describe('bundled animations', () => {
  const all: Record<string, { w: number; h: number; fr: number; op: number; layers: unknown[] }> = {
    success,
    failure,
    warning,
    connected,
    empty,
    celebrate,
  };

  it('are small, square Lottie files with at least one layer', () => {
    for (const [name, a] of Object.entries(all)) {
      expect(isAnimName(name)).toBe(true);
      expect(a.w).toBe(a.h);
      expect(a.fr).toBe(60);
      expect(a.op).toBeGreaterThan(0);
      expect(a.layers.length).toBeGreaterThan(0);
      expect(JSON.stringify(a).length).toBeLessThan(20_000);
    }
  });

  it('success keeps the brand mint → teal', () => {
    const s = JSON.stringify(success);
    // #2dd4aa → [0.176, 0.831, 0.667], #0d9488 → [0.051, 0.58, 0.533]
    expect(s).toContain('0.176,0.831,0.667');
    expect(s).toContain('0.051,0.58,0.533');
  });
});
