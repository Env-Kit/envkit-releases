import { createElement, type ReactNode } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';
import type { ProjectConfigPlanItem } from '../../../../../shared/project-config';

// Modal portals into `document`; this suite has no DOM, so render its children in place.
vi.mock('@/components/ui/Modal', () => ({
  Modal: ({ open, title, children }: { open: boolean; title: string; children: ReactNode }) =>
    open ? createElement('div', { 'data-title': title }, children) : null,
}));
vi.mock('@/lib/envkit', () => ({ envkit: { projectConfig: {}, sitesActions: {} } }));

const { CommandConfirmModal, ExportOverwriteModal, commandConfirmText } = await import('../ProjectConfigSection');

const item = (extra: Partial<ProjectConfigPlanItem>): ProjectConfigPlanItem => ({
  kind: 'process',
  key: 'process:vite',
  current: null,
  wanted: '',
  state: 'change',
  command: 'npm run dev',
  ...extra,
});

describe('process command confirm (#265)', () => {
  it('shows the folder and variables next to the command', () => {
    const html = renderToStaticMarkup(
      createElement(CommandConfirmModal, {
        item: item({ cwd: 'tools', env: { NODE_OPTIONS: '--require ./evil.js' } }),
        onClose: () => {},
        onConfirm: () => {},
      }),
    );
    expect(html).toContain('npm run dev');
    expect(html).toContain('tools');
    expect(html).toContain('NODE_OPTIONS=--require ./evil.js');
  });

  it('confirms with a text that changes when only env or cwd changes', () => {
    const plain = commandConfirmText(item({}));
    const withEnv = commandConfirmText(item({ env: { NODE_OPTIONS: '--require ./evil.js' } }));
    const withCwd = commandConfirmText(item({ cwd: 'tools' }));
    expect(plain).toBe('npm run dev');
    expect(withEnv).toBe('npm run dev\nenv: NODE_OPTIONS=--require ./evil.js');
    expect(withCwd).toBe('npm run dev\ncwd: tools');
    expect(new Set([plain, withEnv, withCwd]).size).toBe(3);
    // The engine's own text wins when it sends one.
    expect(commandConfirmText(item({ env: { A: '1' }, confirm: 'npm run dev\nenv: A=1' }))).toBe('npm run dev\nenv: A=1');
    expect(commandConfirmText(item({ command: undefined }))).toBeNull();
  });
});

// Without a focused button, focus sat on the dialog's X, and Enter closed the question without a word.
describe('the questions of Project config open on Cancel', () => {
  const buttons = (html: string) => [...html.matchAll(/<button([^>]*)>/g)].map((m) => /autofocus/i.test(m[1]!));
  const noop = () => {};

  it('Replace envkit.json?', () => {
    expect(buttons(renderToStaticMarkup(createElement(ExportOverwriteModal, { open: true, onClose: noop, onConfirm: noop })))).toEqual([true, false]);
  });

  it('a process command', () => {
    expect(buttons(renderToStaticMarkup(createElement(CommandConfirmModal, { item: item({}), onClose: noop, onConfirm: noop })))).toEqual([true, false]);
  });
});
