import { describe, expect, it } from 'vitest';
import {
  defaultWebServer,
  onboardingPlan,
  projectPlan,
  pathIdCommands,
  showFirstSiteStep,
  toolPathIds,
  toolsLeftUninstalled,
  backupRestoreIncomplete,
  gitToolState,
  droppedFileName,
} from '../onboarding-plan';
import { onboardingDoneRoute } from '../first-site';

describe('onboardingPlan: what each goal installs', () => {
  it('Laravel / PHP: PHP, Composer, MySQL, Node for Vite, and a web server that stays', () => {
    const plan = onboardingPlan(['laravel']);
    expect(plan.selected).toEqual(['php', 'composer', 'mysql', 'nodejs']);
    expect(plan.pickable).toEqual([]);
    expect(plan.web).toEqual({ wanted: true, required: true, included: true });
  });

  it('WordPress: the web server, PHP and MySQL its creation path checks for; no Composer', () => {
    const plan = onboardingPlan(['wordpress']);
    expect(plan.selected).toEqual(['php', 'mysql']);
    expect(plan.web.required).toBe(true);
  });

  it.each([
    ['node', ['nodejs', 'git']],
    ['python', ['python', 'git']],
  ] as const)('%s: its runtime and Git, with a web server that can come off', (goal, tools) => {
    const plan = onboardingPlan([goal]);
    expect(plan.selected).toEqual(tools);
    expect(plan.web).toEqual({ wanted: true, required: false, included: true });
    expect(onboardingPlan([goal], { webRemoved: true }).web).toEqual({ wanted: true, required: false, included: false });
  });

  it('Rust and Go are separate goals: each installs only itself, no web server', () => {
    expect(onboardingPlan(['rust'])).toMatchObject({ tools: ['rust'], pickable: [], selected: ['rust'] });
    expect(onboardingPlan(['go']).selected).toEqual(['go']);
    expect(onboardingPlan(['go', 'rust']).selected).toEqual(['rust', 'go']);
    for (const id of ['bun', 'deno', 'mysql', 'postgres', 'redis'] as const) expect(onboardingPlan([id]).selected).toEqual([id]);
    // Laravel lets MySQL come off; asking for MySQL itself doesn't.
    expect(onboardingPlan(['laravel', 'mysql']).removable).toEqual([]);
    expect(onboardingPlan(['rust']).web).toEqual({ wanted: false, required: false, included: false });
  });

  it('Just the tools: no web server, nothing preselected, every runtime offered', () => {
    const plan = onboardingPlan(['tools']);
    expect(plan.web.wanted).toBe(false);
    expect(plan.selected).toEqual([]);
    expect(plan.pickable).toEqual(['php', 'nodejs', 'python', 'rust', 'go', 'bun', 'deno']);
  });

  it('ticking PHP brings Composer along', () => {
    expect(onboardingPlan(['tools'], { picked: ['php'] }).selected).toEqual(['php', 'composer']);
  });
});

describe('onboardingPlan: several goals', () => {
  it('lists an item once, in install order, with PHP ahead of Composer', () => {
    expect(onboardingPlan(['node', 'laravel', 'python']).selected).toEqual([
      'php',
      'composer',
      'mysql',
      'nodejs',
      'python',
      'git',
    ]);
  });

  it('a goal that needs the web server wins over one that does not', () => {
    const plan = onboardingPlan(['node', 'wordpress'], { webRemoved: true });
    expect(plan.web).toEqual({ wanted: true, required: true, included: true });
  });

  it('never offers a tick box for something already on the list', () => {
    const plan = onboardingPlan(['laravel', 'node', 'tools']);
    expect(plan.pickable).toEqual(['python', 'rust', 'go', 'bun', 'deno']);
  });

  it('ignores a tick for something the goals no longer offer', () => {
    expect(onboardingPlan(['node'], { picked: ['rust'] }).selected).toEqual(['nodejs', 'git']);
  });

  it('adds no web server when Rust/Go or tools sit beside each other', () => {
    expect(onboardingPlan(['rust', 'tools']).web.wanted).toBe(false);
  });

  it('an empty choice installs nothing', () => {
    expect(onboardingPlan([]).selected).toEqual([]);
    expect(onboardingPlan([]).web.wanted).toBe(false);
  });
});

describe('defaultWebServer', () => {
  const all = ['nginx', 'apache', 'caddy', 'frankenphp'] as const;

  it('is nginx on a clean machine, whatever the config default says', () => {
    expect(defaultWebServer(all, new Set(), 'caddy')).toBe('nginx');
  });

  it('keeps the active server when it is installed, so nothing is reinstalled', () => {
    expect(defaultWebServer(all, new Set(['nginx', 'caddy']), 'caddy')).toBe('caddy');
  });

  it('prefers any installed server over installing nginx', () => {
    expect(defaultWebServer(all, new Set(['frankenphp']), 'nginx')).toBe('frankenphp');
  });

  it('never returns a server this platform does not offer (Apache on macOS)', () => {
    expect(defaultWebServer(['nginx', 'caddy', 'frankenphp'], new Set(['apache']), 'apache')).toBe('nginx');
  });
});

describe('showFirstSiteStep', () => {
  it('follows a goal that makes sites, once a web server can serve them', () => {
    for (const goal of ['laravel', 'wordpress', 'node', 'python'] as const) {
      expect(showFirstSiteStep([goal], true)).toBe(true);
      expect(showFirstSiteStep([goal], false)).toBe(false);
    }
  });

  it('is skipped for Rust/Go and Just the tools', () => {
    expect(showFirstSiteStep(['rust'], true)).toBe(false);
    expect(showFirstSiteStep(['tools'], true)).toBe(false);
    expect(showFirstSiteStep(['rust', 'tools'], true)).toBe(false);
    expect(showFirstSiteStep(['rust', 'node'], true)).toBe(true);
  });
});

describe('PATH mapping', () => {
  it('names a real Environment Path candidate for each tool', () => {
    expect(toolPathIds(['php', 'composer', 'nodejs', 'rust', 'go'])).toEqual([
      'php:bin',
      'composer:bin',
      'nodejs:bin',
      'rust:bin',
      'go:bin',
    ]);
  });

  it('turns the ids that reached PATH into what to type', () => {
    expect(pathIdCommands(['rust:bin', 'nodejs:bin', 'unknown:bin'])).toEqual(['node', 'cargo']);
    expect(pathIdCommands([])).toEqual([]);
  });
});

describe('where Done lands for a goal with no site', () => {
  it('the Dashboard when the goals cannot make a site', () => {
    expect(onboardingDoneRoute('fresh', null, false)).toBe('/');
  });

  it('Sites when they still can, and a made site always opens its page', () => {
    expect(onboardingDoneRoute('fresh', null, true)).toBe('/sites');
    expect(onboardingDoneRoute('fresh', 'hello', false)).toBe('/sites/hello');
  });

  it('imports stay on Sites', () => {
    expect(onboardingDoneRoute('herd', null, false)).toBe('/sites');
    expect(onboardingDoneRoute('backup', null, false)).toBe('/sites');
  });
});

describe('toolsLeftUninstalled', () => {
  it('lists what the list still has uninstalled, so the end screen is not "your stack is ready"', () => {
    expect(toolsLeftUninstalled(true, ['nginx', 'nodejs', 'git'], { nginx: 'installed', nodejs: 'missing', git: 'missing' })).toEqual(['nodejs', 'git']);
  });

  it('is empty when everything installed, and on an import or a restored backup', () => {
    expect(toolsLeftUninstalled(true, ['nginx'], { nginx: 'installed' })).toEqual([]);
    expect(toolsLeftUninstalled(false, ['nginx'], {})).toEqual([]);
  });
});

describe('backupRestoreIncomplete', () => {
  const summary = { installedServices: ['nginx'], addedSites: [], skippedSites: [], errors: [] };

  it('is false for a clean restore and for no restore at all', () => {
    expect(backupRestoreIncomplete(summary)).toBe(false);
    expect(backupRestoreIncomplete(null)).toBe(false);
  });

  it('is true when a service failed to install or a site folder is missing', () => {
    expect(backupRestoreIncomplete({ ...summary, errors: ['install nginx 1.28.0: network'] })).toBe(true);
    expect(backupRestoreIncomplete({ ...summary, skippedSites: ['hello-laravel'] })).toBe(true);
  });
});

describe('gitToolState: no Git install offered on Linux', () => {
  // A real message: onboarding offered Git and its install failed with
  // "Error occurred in handler for 'envkit:git:install': Error: Git install is only supported on Windows and macOS."
  it('a missing Git on Linux is unavailable, so onboarding never calls git.install there', () => {
    expect(gitToolState(false, 'linux')).toBe('unavailable');
  });
  it('Windows and macOS still install it; an installed Git is ready everywhere', () => {
    expect(gitToolState(false, 'win32')).toBe('missing');
    expect(gitToolState(false, 'darwin')).toBe('missing');
    expect(gitToolState(true, 'linux')).toBe('installed');
  });
});

describe('onboardingPlan removable items', () => {
  it("lets a Laravel user untick MySQL (their own server on 3306)", () => {
    const on = onboardingPlan(['laravel']);
    expect(on.removable).toEqual(['mysql']);
    expect(on.selected).toContain('mysql');
    const off = onboardingPlan(['laravel'], { removed: ['mysql'] });
    expect(off.selected).toEqual(['php', 'composer', 'nodejs']);
    expect(off.tools).toContain('mysql');
  });

  it('keeps MySQL when WordPress is also chosen (WordPress needs it)', () => {
    const p = onboardingPlan(['laravel', 'wordpress'], { removed: ['mysql'] });
    expect(p.removable).toEqual([]);
    expect(p.selected).toContain('mysql');
  });

  it('ignores a removal of something that is not removable', () => {
    expect(onboardingPlan(['laravel'], { removed: ['php'] }).selected).toContain('php');
  });
});

describe('projectPlan', () => {
  const need = (id: string, running = false) => ({ id, from: null, version: null, port: null, running });
  it('leaves out a database that already runs, until it is ticked', () => {
    const needs = [need('php'), need('mysql', true), need('redis'), need('something-new')];
    const plan = projectPlan(needs);
    expect(plan.selected).toEqual(['php', 'redis']);
    expect(plan.removable).toEqual(['mysql', 'redis']);
    expect(plan.web).toEqual({ wanted: true, required: true, included: true });
    expect(projectPlan(needs, new Set(['mysql', 'redis'])).selected).toEqual(['php', 'mysql']);
  });
});

describe('droppedFileName: a file dropped where a project folder goes', () => {
  it("names the file from the engine's refusal (project_needs.rs inspect)", () => {
    const why = "\"my-shop-main.zip\" is a file, not a folder. Choose the project's folder; extract an archive first.";
    expect(droppedFileName(new Error(why))).toBe('my-shop-main.zip');
    expect(droppedFileName(`Error: ${why}`)).toBe('my-shop-main.zip');
  });

  it('leaves a folder that is not there to the usual error', () => {
    expect(droppedFileName(new Error("~\\Documents\\my-shop-main.zip is not a folder"))).toBeNull();
  });
});
