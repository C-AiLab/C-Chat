// Root component: stage machine (compliance -> setup -> login -> main)

import { useEffect } from 'react';
import { useTranslation } from 'react-i18next';
import './i18n';
import './styles/globals.css';
import { useAppStore } from './stores/appStore';
import ComplianceDialog from './components/ComplianceDialog';
import DragRestoreOverlay from './components/DragRestoreOverlay';
import PermissionAsk from './components/PermissionAsk';
import Setup from './pages/Setup';
import Login from './pages/Login';
import Main from './pages/Main';

function App() {
  const stage = useAppStore((s) => s.stage);
  const init = useAppStore((s) => s.init);
  const darkMode = useAppStore((s) => s.darkMode);
  const themeColor = useAppStore((s) => s.themeColor);
  const themePack = useAppStore((s) => s.themePack);
  const switching = useAppStore((s) => s.switching);
  const { i18n } = useTranslation();

  useEffect(() => {
    init();
  }, [init]);

  // Dark mode class on <html>. A theme pack with its own surface decides
  // whether the canvas is dark, so the host tokens (glass, borders) follow it.
  const packSurface = themePack?.surfaceRgb;
  const packDark = themePack?.dark;
  useEffect(() => {
    document.documentElement.classList.toggle('dark', packSurface ? !!packDark : darkMode);
  }, [darkMode, packSurface, packDark]);

  // Theme colour as a data attribute on <html>, so the CSS variables in
  // globals.css can respond without touching any component. (There is no
  // `data-texture` anymore: the solid base layer and the glass floating layer
  // are both always on — see the material note in globals.css.)
  useEffect(() => {
    document.documentElement.dataset.theme = themeColor;
  }, [themeColor]);

  // Theme pack (card 16): the package supplies the hue (and optionally a
  // validated surface/ink pair + one closed backdrop token); the host derives
  // the neutral palette and decides everything else. Inline variables beat
  // the `[data-theme]` / `.dark` rules on purpose — while a pack is worn it
  // owns them, and taking it off restores the preset underneath without a
  // reload.
  useEffect(() => {
    const root = document.documentElement;
    const vars: Array<[string, string | undefined]> = [
      ['--color-primary', themePack?.primaryRgb],
      ['--color-accent', themePack?.accentRgb],
      ['--color-surface', themePack?.surfaceRgb],
      ['--color-surface-alt', themePack?.surfaceAltRgb],
      ['--color-bg-rgb', themePack?.surfaceRgb],
      ['--color-text', themePack?.inkRgb],
      ['--color-text-secondary', themePack?.textSecondaryRgb],
      ['--color-border', themePack?.borderRgb],
    ];
    for (const [name, value] of vars) {
      if (value) root.style.setProperty(name, value);
      else root.style.removeProperty(name);
    }
    if (themePack?.backdrop) root.dataset.backdrop = themePack.backdrop;
    else delete root.dataset.backdrop;
  }, [themePack]);

  // Apply stored language preference
  useEffect(() => {
    const stored = localStorage.getItem('cchat-lang');
    if (stored && stored !== 'system' && i18n.resolvedLanguage !== stored) {
      i18n.changeLanguage(stored);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  switch (stage) {
    case 'loading':
      return (
        <>
          <LoadingScreen />
          <SwitchMask visible={switching} />
        </>
      );
    case 'error':
      return (
        <div className="h-screen flex items-center justify-center bg-surface-alt">
          <div className="card p-8 text-center max-w-sm">
            <div className="text-4xl mb-3">⚠️</div>
            <p className="text-sm text-text-secondary">
              Backend unavailable. Please launch the app via the packaged executable.
            </p>
          </div>
        </div>
      );
    case 'compliance':
      return (
        <>
          <ComplianceDialog />
          <DragRestoreOverlay />
          <SwitchMask visible={switching} />
        </>
      );
    case 'setup':
      return (
        <>
          <Setup />
          <DragRestoreOverlay />
          <SwitchMask visible={switching} />
        </>
      );
    case 'login':
      return (
        <>
          <Login />
          <DragRestoreOverlay />
          <SwitchMask visible={switching} />
        </>
      );
    case 'main':
      return (
        <>
          <Main />
          <DragRestoreOverlay />
          <SwitchMask visible={switching} />
          {/* Card 37: a package waiting on an `ask` door holds its call open
              until this is answered — mounted last so it sits above the app. */}
          <PermissionAsk />
        </>
      );
  }
}

function LoadingScreen() {
  return (
    <div className="h-screen flex items-center justify-center bg-surface-alt">
      <div className="flex flex-col items-center gap-3">
        <div className="w-12 h-12 rounded-2xl bg-gradient-to-br from-primary to-accent animate-pulse flex items-center justify-center text-white text-xl">
          💬
        </div>
        <span className="text-sm text-text-secondary">C-Chat</span>
      </div>
    </div>
  );
}

/** Full-screen mask shown while an account switch is in progress. */
function SwitchMask({ visible }: { visible: boolean }) {
  const { t } = useTranslation();
  if (!visible) return null;
  return (
    <div className="scrim fixed inset-0 z-[100] flex items-center justify-center bg-slate-900/70 backdrop-blur-sm">
      <div className="flex flex-col items-center gap-3 text-white">
        <div className="w-10 h-10 rounded-full border-[3px] border-white/30 border-t-white animate-spin" />
        <span className="text-sm font-medium">{t('accounts.switching')}</span>
      </div>
    </div>
  );
}

export default App;
