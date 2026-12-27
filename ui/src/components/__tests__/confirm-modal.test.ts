import { createElement, type ReactNode } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';

// Modal portals into `document`; this suite has no DOM, so render its children in place.
vi.mock('@/components/ui/Modal', () => ({
  Modal: ({ open, children }: { open: boolean; children: ReactNode }) => (open ? createElement('div', null, children) : null),
}));

const { ConfirmModal } = await import('../ConfirmModal');

// envkit-releases #222: "Some buttons are outside the modal window frame. For example, when
// attempting to switch between MariaDB versions." Cancel + "Switch without them" + "Copy
// databases and switch" are wider than the dialog; the button row has to wrap.
describe('ConfirmModal', () => {
  it('wraps its buttons when three of them do not fit on one line', () => {
    const html = renderToStaticMarkup(
      createElement(ConfirmModal, {
        open: true,
        onClose: () => {},
        onConfirm: () => {},
        onAlt: () => {},
        title: 'Switch to MariaDB 13.0.2?',
        message: 'MariaDB 13.0.2 has its own data folder.',
        altLabel: 'Switch without them',
        confirmLabel: 'Copy databases and switch',
        variant: 'primary',
      }),
    );
    const row = html.match(/<div class="([^"]*)">(?:(?!<div).)*Switch without them/)?.[1] ?? '';
    expect(row.split(' ')).toContain('flex-wrap');
    expect(html).toContain('Copy databases and switch');
  });

  it('has only its one button when there is nothing to cancel', () => {
    const buttons = (noCancel: boolean) =>
      renderToStaticMarkup(
        createElement(ConfirmModal, { open: true, onClose: () => {}, onConfirm: () => {}, title: 'Moved', message: 'D:\\bin stayed.', confirmLabel: 'Restart', noCancel }),
      ).match(/<button/g)?.length;
    expect([buttons(false), buttons(true)]).toEqual([2, 1]);
  });
});
