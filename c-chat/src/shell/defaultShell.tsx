// The built-in C-Chat shell — Hyper-Extension seam (bomb 2).
//
// This is the mount logic that used to live in main.tsx, moved verbatim:
// i18n + global CSS side-effect imports, then the React tree
// StrictMode > ErrorBoundary > App on a fresh ReactDOM root.
//
// TODO(Hyper-Extension, v1.0): an external shell replaces this manifest in
// the registry under its own id; 'cchat.default' must stay registered as the
// always-available fallback.

import React from 'react';
import ReactDOM from 'react-dom/client';

import App from '../App';
import ErrorBoundary from '../components/ErrorBoundary';
import type { ShellManifest } from './registry';

import '../i18n';
import '../styles/globals.css';

export const defaultShell: ShellManifest = {
  id: 'cchat.default',
  name: 'C-Chat',
  description: 'Built-in shell: account bar, sidebar, chat window, global search.',
  mount(element) {
    const root = ReactDOM.createRoot(element);
    root.render(
      <React.StrictMode>
        <ErrorBoundary>
          <App />
        </ErrorBoundary>
      </React.StrictMode>
    );
    return () => {
      root.unmount();
    };
  },
};
