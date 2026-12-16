// Phone layout switch.
//
// Below Tailwind's `md` breakpoint (768px) the app renders ONE pane at a
// time (sidebar OR chat) instead of the desktop's side-by-side columns. The
// hook follows the media query so rotating the device or resizing a desktop
// window re-lays out immediately — no reload, no platform sniffing.

import { useEffect, useState } from 'react';

const QUERY = '(max-width: 767px)';

function matches(): boolean {
  if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') {
    return false;
  }
  return window.matchMedia(QUERY).matches;
}

export function useIsMobile(): boolean {
  const [mobile, setMobile] = useState<boolean>(matches);
  useEffect(() => {
    const mq = window.matchMedia(QUERY);
    const onChange = () => setMobile(mq.matches);
    onChange();
    mq.addEventListener('change', onChange);
    return () => mq.removeEventListener('change', onChange);
  }, []);
  return mobile;
}
