import { describe, expect, it } from 'vitest';
import {
  ONBOARDING_GOALS,
  RENDERER_EVENT_NAMES,
  normalizeUiLanguage,
  routePattern,
  sanitizeRendererEvent,
  siteCreateSourceProps,
} from '../analytics-events';

describe('renderer event allow-list', () => {
  it('is exactly the renderer events of analytics-plan §2.2', () => {
    expect([...RENDERER_EVENT_NAMES].sort()).toEqual(
      [
        'onboarding.step',
        'onboarding.done',
        'onboarding.dismiss',
        'onboarding.goal',
        'onboarding.skip',
        'site.open',
        'debug.open',
        'page.view',
        'star_prompt.shown',
        'star_prompt.clicked',
        'star_prompt.dismissed',
        'feedback.trustpilot_click',
        'update.prompt',
        'update.install_click',
        'settings.change',
        'share.nudge_shown',
        'share.nudge_clicked',
        'share.nudge_dismissed',
        'first_site.nudge_shown',
        'first_site.nudge_clicked',
        'first_site.nudge_dismissed',
        'support.prompt_shown',
        'support.prompt_dismissed',
        'support.click',
        'site.create_failed',
      ].sort(),
    );
  });

  it('drops names that are not renderer events, including engine-only ones', () => {
    for (const name of ['site.create', 'mcp.call', 'cli.run', 'error', 'feedback', 'x', '', 42, null]) {
      expect(sanitizeRendererEvent(name, {})).toBeNull();
    }
    expect(sanitizeRendererEvent('__proto__', {})).toBeNull();
    expect(sanitizeRendererEvent('toString', {})).toBeNull();
  });

  it('drops an event whose prop value is off-list', () => {
    expect(sanitizeRendererEvent('page.view', { route: '/sites/acme-client' })).toBeNull();
    expect(sanitizeRendererEvent('onboarding.step', { step: 'C:\\Users\\me' })).toBeNull();
    expect(sanitizeRendererEvent('onboarding.done', { path: 'fresh', stacks: -1 })).toBeNull();
    expect(sanitizeRendererEvent('onboarding.done', { path: 'fresh', stacks: 1.5 })).toBeNull();
    expect(sanitizeRendererEvent('site.open', { kind: 'laravel', https: 'yes' })).toBeNull();
    expect(sanitizeRendererEvent('site.open', { kind: 'shop.test', https: true })).toBeNull();
    expect(sanitizeRendererEvent('settings.change', { key: 'github_token=ghp_secret' })).toBeNull();
    expect(sanitizeRendererEvent('feedback.trustpilot_click', { from: 'https://evil.example' })).toBeNull();
    expect(sanitizeRendererEvent('feedback.trustpilot_click', { from: 'topbar', url: 'x' })?.props).toEqual({ from: 'topbar' });
    expect(
      sanitizeRendererEvent('update.prompt', { from: 'my notes', to: '0.33.0', required: false }),
    ).toBeNull();
  });

  it('keeps only the known keys of a valid event', () => {
    expect(
      sanitizeRendererEvent('site.open', {
        kind: 'wordpress',
        https: true,
        hostname: 'shop.test',
        root: '/Users/me/Sites/shop',
      }),
    ).toEqual({ name: 'site.open', props: { kind: 'wordpress', https: true } });
    expect(sanitizeRendererEvent('debug.open', { site: 'shop' })).toEqual({
      name: 'debug.open',
      props: {},
    });
    expect(
      sanitizeRendererEvent('update.install_click', {
        from: '0.33.0-beta.25',
        to: '0.33.0-beta.26',
        required: true,
      }),
    ).toEqual({
      name: 'update.install_click',
      props: { from: '0.33.0-beta.25', to: '0.33.0-beta.26', required: true },
    });
  });
});

describe('routePattern', () => {
  it('collapses site names and service ids into their param', () => {
    expect(routePattern('/sites/acme-client')).toBe('/sites/:name');
    expect(routePattern('/services/mysql')).toBe('/services/:id');
  });

  it('keeps static routes and ignores a trailing slash or query', () => {
    expect(routePattern('/')).toBe('/');
    expect(routePattern('/settings/')).toBe('/settings');
    expect(routePattern('/logs?source=nginx')).toBe('/logs');
  });

  it('knows the Dumps page, so its page.view passes the allow-list', () => {
    expect(routePattern('/dumps')).toBe('/dumps');
    expect(sanitizeRendererEvent('page.view', { route: '/dumps' })).toEqual({
      name: 'page.view',
      props: { route: '/dumps' },
    });
  });

  it('returns null for a route the router does not have', () => {
    expect(routePattern('/sites/a/b')).toBeNull();
    expect(routePattern('/nope')).toBeNull();
  });
});

describe('normalizeUiLanguage', () => {
  it('accepts i18n codes up to 8 chars', () => {
    expect(normalizeUiLanguage('ar')).toBe('ar');
    expect(normalizeUiLanguage('pt-BR')).toBe('pt-BR');
  });

  it('rejects anything else', () => {
    expect(normalizeUiLanguage('English')).toBeNull();
    expect(normalizeUiLanguage('zh-Hant-TW')).toBeNull();
    expect(normalizeUiLanguage('../x')).toBeNull();
    expect(normalizeUiLanguage(7)).toBeNull();
  });
});

describe('onboarding first-site step', () => {
  it('tracks the new site step and keeps onboarding.done unchanged', () => {
    expect(sanitizeRendererEvent('onboarding.step', { step: 'site' })).toEqual({
      name: 'onboarding.step',
      props: { step: 'site' },
    });
    expect(sanitizeRendererEvent('onboarding.dismiss', { step: 'site' })?.props).toEqual({ step: 'site' });
    expect(sanitizeRendererEvent('onboarding.done', { path: 'fresh', stacks: 1, site: true })?.props).toEqual({
      path: 'fresh',
      stacks: 1,
    });
  });
});

describe('onboarding goals and skip', () => {
  it('forwards each goal of the fixed list and nothing else', () => {
    for (const goal of ONBOARDING_GOALS) {
      expect(sanitizeRendererEvent('onboarding.goal', { goal })?.props).toEqual({ goal });
    }
    expect(sanitizeRendererEvent('onboarding.goal', { goal: 'my secret project' })).toBeNull();
    expect(sanitizeRendererEvent('onboarding.goal', { goal: ['node'] })).toBeNull();
    expect(sanitizeRendererEvent('onboarding.goal', {})).toBeNull();
    expect(sanitizeRendererEvent('onboarding.goal', { goal: 'node', path: '/Users/me' })?.props).toEqual({ goal: 'node' });
  });

  it('accepts skip only from the two steps that offer it', () => {
    expect(sanitizeRendererEvent('onboarding.skip', { step: 'goal' })?.props).toEqual({ step: 'goal' });
    expect(sanitizeRendererEvent('onboarding.skip', { step: 'install' })?.props).toEqual({ step: 'install' });
    expect(sanitizeRendererEvent('onboarding.skip', { step: 'site' })).toBeNull();
    expect(sanitizeRendererEvent('onboarding.skip', { step: 'C:\\Users\\me' })).toBeNull();
  });

  it('tracks the new step names and no longer accepts the old ones', () => {
    for (const step of ['goal', 'install', 'site', 'import', 'success']) {
      expect(sanitizeRendererEvent('onboarding.step', { step })?.props).toEqual({ step });
    }
    for (const step of ['webserver', 'source', 'stack', 'tools']) {
      expect(sanitizeRendererEvent('onboarding.step', { step })).toBeNull();
      expect(sanitizeRendererEvent('onboarding.dismiss', { step })).toBeNull();
    }
  });
});

describe('onboarding WampServer import', () => {
  it('accepts the wamp step and path', () => {
    expect(sanitizeRendererEvent('onboarding.step', { step: 'wamp' })?.props).toEqual({ step: 'wamp' });
    expect(sanitizeRendererEvent('onboarding.done', { path: 'wamp', stacks: 0 })?.props).toEqual({
      path: 'wamp',
      stacks: 0,
    });
  });
});

describe('growth prompts (share nudge, support asks)', () => {
  it('sends the share nudge events with no props, whatever the renderer passes', () => {
    for (const name of ['share.nudge_shown', 'share.nudge_clicked', 'share.nudge_dismissed']) {
      expect(sanitizeRendererEvent(name, { site: 'client-shop', hostname: 'shop.test' })).toEqual({
        name,
        props: {},
      });
    }
  });

  it('sends the first-site nudge events with the stage only', () => {
    for (const name of ['first_site.nudge_shown', 'first_site.nudge_clicked', 'first_site.nudge_dismissed']) {
      expect(sanitizeRendererEvent(name, { stage: 'day1', site: 'shop' })).toEqual({ name, props: { stage: 'day1' } });
      expect(sanitizeRendererEvent(name, { stage: 'day3' })?.props).toEqual({ stage: 'day3' });
      expect(sanitizeRendererEvent(name, { stage: 'day7' })).toBeNull();
      expect(sanitizeRendererEvent(name, {})).toBeNull();
    }
  });

  it('keeps an on-list support source and drops everything else', () => {
    for (const name of ['support.prompt_shown', 'support.prompt_dismissed', 'support.click']) {
      expect(sanitizeRendererEvent(name, { from: 'feedback', url: 'https://ko-fi.com/envkit' })).toEqual({
        name,
        props: { from: 'feedback' },
      });
      expect(sanitizeRendererEvent(name, { from: 'recurring' })?.props).toEqual({ from: 'recurring' });
      expect(sanitizeRendererEvent(name, { from: 'https://ko-fi.com/envkit' })).toBeNull();
      expect(sanitizeRendererEvent(name, {})).toBeNull();
    }
  });
});

describe('site.create_failed', () => {
  it('keeps an on-list reason and the optional onboarding source', () => {
    expect(sanitizeRendererEvent('site.create_failed', { reason: 'port', source: 'onboarding' })).toEqual({
      name: 'site.create_failed',
      props: { reason: 'port', source: 'onboarding' },
    });
    expect(sanitizeRendererEvent('site.create_failed', { reason: 'unknown' })?.props).toEqual({ reason: 'unknown' });
  });

  it('never forwards the error text, and drops an off-list reason or source', () => {
    expect(
      sanitizeRendererEvent('site.create_failed', {
        reason: 'runtime',
        message: 'ENOENT C:\\Users\\jane\\shop\\composer',
        source: 'C:\\Users\\jane',
      })?.props,
    ).toEqual({ reason: 'runtime' });
    expect(sanitizeRendererEvent('site.create_failed', { reason: 'Port 80 is in use by nginx' })).toBeNull();
    expect(sanitizeRendererEvent('site.create_failed', { reason: 'exists' })?.props).toEqual({ reason: 'exists' });
    expect(sanitizeRendererEvent('site.create_failed', { reason: 'os_error_5' })?.props).toEqual({ reason: 'os_error_5' });
    expect(sanitizeRendererEvent('site.create_failed', { reason: 'os_error_C:\\Users' })).toBeNull();
    expect(sanitizeRendererEvent('site.create_failed', {})).toBeNull();
  });
});

describe('siteCreateSourceProps', () => {
  it('passes the onboarding source through', () => {
    expect(siteCreateSourceProps({ source: 'onboarding' })).toEqual({ source: 'onboarding' });
  });

  it('drops a missing, off-list or non-string source and every other key', () => {
    expect(siteCreateSourceProps(undefined)).toEqual({});
    expect(siteCreateSourceProps(null)).toEqual({});
    expect(siteCreateSourceProps({})).toEqual({});
    expect(siteCreateSourceProps({ source: 'C:\\Users\\me' })).toEqual({});
    expect(siteCreateSourceProps({ source: 1 })).toEqual({});
    expect(siteCreateSourceProps(['onboarding'])).toEqual({});
    expect(siteCreateSourceProps({ source: 'onboarding', root: '/Users/me/shop' })).toEqual({ source: 'onboarding' });
  });
});

describe('servers page view', () => {
  it('sends the page as its route pattern only', () => {
    expect(sanitizeRendererEvent('page.view', { route: '/servers' })?.props ?? null).toEqual({ route: '/servers' });
  });
});

describe('star prompt events', () => {
  it('keep only an on-list source and method', () => {
    expect(sanitizeRendererEvent('star_prompt.shown', { source: 'milestone', user: 'octocat' })).toEqual({
      name: 'star_prompt.shown',
      props: { source: 'milestone' },
    });
    expect(sanitizeRendererEvent('star_prompt.dismissed', { source: 'popup' })).toBeNull();
    expect(sanitizeRendererEvent('star_prompt.clicked', { source: 'rating', method: 'gh' })).toEqual({
      name: 'star_prompt.clicked',
      props: { source: 'rating', method: 'gh' },
    });
    expect(sanitizeRendererEvent('star_prompt.clicked', { source: 'rating' })).toBeNull();
    expect(sanitizeRendererEvent('star_prompt.clicked', { source: 'rating', method: 'curl' })).toBeNull();
    expect(sanitizeRendererEvent('feedback.star_click', {})).toBeNull();
  });
});
