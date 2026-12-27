import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { expect, it } from 'vitest';
import { ShareProviderPicker } from '../SharePicker';

// Closing the share dialog after only picking a card asked "Discard changes?".
it('the cards are marked as a choice that is no loss', () => {
  const html = renderToStaticMarkup(createElement(ShareProviderPicker, { value: 'envkit', onChange: () => {}, onContinue: () => {} }));
  const group = /<div role="radiogroup"[^>]*>/.exec(html)?.[0] ?? '';
  expect(group).toContain('data-choice-no-loss');
  expect(html.match(/role="radio"/g)).toHaveLength(3);
});
