/// <reference types="react" />

import type { GrokDesktopGlobal } from '../preload/index.js';

declare module '*.css' {
  const styles: Record<string, string>;
  export default styles;
}

declare global {
  interface Window {
    grokDesktop?: GrokDesktopGlobal;
  }
}

export {};
