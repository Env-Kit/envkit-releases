import { useEffect, useRef, useState } from 'react';

/** Fire once when the element enters (or nears) the viewport — for lazy sections. */
export function useWhenVisible<T extends HTMLElement>(rootMargin = '240px') {
  const ref = useRef<T>(null);
  const [visible, setVisible] = useState(false);

  useEffect(() => {
    const el = ref.current;
    if (!el || visible) return;
    const obs = new IntersectionObserver(
      ([entry]) => {
        if (entry?.isIntersecting) {
          setVisible(true);
          obs.disconnect();
        }
      },
      { rootMargin },
    );
    obs.observe(el);
    return () => obs.disconnect();
  }, [visible, rootMargin]);

  return [ref, visible] as const;
}
