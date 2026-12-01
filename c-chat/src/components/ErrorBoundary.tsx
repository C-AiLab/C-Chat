// Last-resort UI boundary: a render error must not leave a blank window.
// The native startup dialog covers failures before the webview exists; this
// covers runtime React errors after it does.

import { Component, type ErrorInfo, type ReactNode } from 'react';
import i18n from '../i18n';

interface Props {
  children: ReactNode;
}

interface State {
  error: Error | null;
}

export default class ErrorBoundary extends Component<Props, State> {
  state: State = { error: null };

  static getDerivedStateFromError(error: Error): State {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error('Unhandled UI error', error, info.componentStack);
  }

  render() {
    const { error } = this.state;
    if (!error) return this.props.children;
    return (
      <div className="h-screen flex flex-col items-center justify-center gap-4 p-8 bg-surface text-center">
        <div className="text-5xl">⚠️</div>
        <h1 className="text-lg font-semibold">{i18n.t('error.title')}</h1>
        <p className="text-sm text-text-secondary max-w-md">{i18n.t('error.body')}</p>
        <pre className="max-w-full overflow-auto text-xs text-left p-3 rounded-lg bg-surface-alt text-text-secondary">
          {error.message}
        </pre>
        <button className="btn-primary" onClick={() => window.location.reload()}>
          {i18n.t('error.reload')}
        </button>
      </div>
    );
  }
}
