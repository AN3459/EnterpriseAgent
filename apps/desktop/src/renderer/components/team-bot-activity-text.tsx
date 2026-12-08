import React, { useEffect, useRef, useState } from 'react';

export function TeamBotActivityText({ children, moving }: { children: string; moving: boolean }) {
  const ref = useRef<HTMLSpanElement>(null);
  const [visible, setVisible] = useState(false);

  useEffect(() => {
    const element = ref.current;
    if (!moving || !element) return;

    let inView = typeof IntersectionObserver === 'undefined';
    const update = () => setVisible(inView && !document.hidden);
    const observer =
      typeof IntersectionObserver === 'undefined'
        ? null
        : new IntersectionObserver(([entry]) => {
            inView = entry.isIntersecting;
            update();
          });

    observer?.observe(element);
    document.addEventListener('visibilitychange', update);
    update();
    return () => {
      observer?.disconnect();
      document.removeEventListener('visibilitychange', update);
    };
  }, [moving]);

  return (
    <span
      ref={ref}
      className="sand-team-bot-activity-text"
      data-moving={moving || undefined}
      data-visible={visible || undefined}
    >
      {children}
    </span>
  );
}
