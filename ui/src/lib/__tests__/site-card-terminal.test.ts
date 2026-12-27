import { describe, expect, it } from 'vitest';
import { cardHasTerminal, firstTerminalCard } from '../site-card-terminal';

const REQUEST =
  "terminal icon on a site's card\n\nOpen a terminal from the Sites list, without opening the site first.";

describe(`Sites card terminal button (${REQUEST.split('\n')[0]})`, () => {
  it('shows on every card the site page shows Terminal for, not on a proxy', () => {
    expect(cardHasTerminal({ framework: 'laravel' })).toBe(true);
    expect(cardHasTerminal({ framework: 'node' })).toBe(true);
    expect(cardHasTerminal({ framework: null })).toBe(true);
    expect(cardHasTerminal({})).toBe(true);
    expect(cardHasTerminal({ framework: 'proxy' })).toBe(false);
    // The site page's isProxy is "no command + a proxy port", whatever the stored framework.
    expect(cardHasTerminal({ framework: 'laravel', proxy_port: 8000 })).toBe(false);
  });

  it('puts the one "new" dot on the first visible card that has the button', () => {
    const s = (name: string, framework?: string) => ({ name, framework });
    const none = () => false;
    expect(firstTerminalCard([], [s('p', 'proxy'), s('a', 'laravel')], none, 'U')).toBe('a');
    expect(firstTerminalCard([{ title: 'G', sites: [s('g', 'node')] }], [s('a')], none, 'U')).toBe('g');
    expect(firstTerminalCard([{ title: 'G', sites: [s('g', 'node')] }], [s('a')], (k) => k === 'G', 'U')).toBe('a');
    // No groups: the list has no header to collapse, so a remembered collapsed key doesn't hide the dot.
    expect(firstTerminalCard([], [s('a')], (k) => k === 'U', 'U')).toBe('a');
    expect(firstTerminalCard([{ title: 'G', sites: [s('g', 'proxy')] }], [s('a')], (k) => k === 'U', 'U')).toBeUndefined();
    expect(firstTerminalCard([], [s('p', 'proxy')], none, 'U')).toBeUndefined();
  });
});
