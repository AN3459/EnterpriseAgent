import React from 'react';
import { createRoot } from 'react-dom/client';
import './styles/tokens.css';
import './styles/components.css';
import './styles/login.css';
import { AppRuntime, AppRuntimeProvider } from './app-runtime/index.js';
import { AppShell } from './app-shell.js';

const rootElement = document.getElementById('root');
if (!rootElement) {
  throw new Error('Missing #root element in index.html');
}

const runtime = new AppRuntime();

createRoot(rootElement).render(
  <React.StrictMode>
    <AppRuntimeProvider runtime={runtime}>
      <AppShell />
    </AppRuntimeProvider>
  </React.StrictMode>,
);
