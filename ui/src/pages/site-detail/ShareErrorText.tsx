import { useEffect, useRef } from 'react';

/**
 * Why a share failed. It can appear below the visible part of the dialog, so it scrolls itself into
 * view, with the rest of its box: "Try again" sits under the text.
 */
export function ShareErrorText({ text }: { text: string }) {
  const ref = useRef<HTMLParagraphElement>(null);
  useEffect(() => {
    // In braces: WebView2 159 returns a Promise here, and React calls what an effect returns.
    (ref.current?.closest('[role="alert"]') ?? ref.current)?.scrollIntoView({ block: 'nearest' });
  }, [text]);
  return (
    <p ref={ref} className="selectable whitespace-pre-line text-sm text-text-secondary">
      {text}
    </p>
  );
}
