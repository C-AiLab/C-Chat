// Shell registry — Hyper-Extension seam (bomb 2).
//
// The window content ("shell") is mounted through this registry instead of
// main.tsx hard-wiring ReactDOM.createRoot directly. Today exactly one shell
// exists (cchat.default, registered by main.tsx) and mounting it reproduces
// the pre-registry DOM byte for byte.
//
// TODO(Hyper-Extension, v1.0): external shells register here after passing
// manifest validation (bomb 3) and user consent. Nothing in this file loads,
// resolves or trusts external code — registration is in-process only.

export interface ShellManifest {
  /** Stable shell identifier, e.g. 'cchat.default'. */
  id: string;
  /** Human-readable name, for a future shell picker. */
  name: string;
  /** Optional longer description, for a future shell picker. */
  description?: string;
  /**
   * Render the shell into the given element.
   * Returns a disposer that unmounts the shell and releases the element.
   */
  mount(element: HTMLElement): () => void;
}

const shells = new Map<string, ShellManifest>();
const active = new WeakMap<HTMLElement, () => void>();

/** Register a shell. Registering the same id again replaces the manifest. */
export function registerShell(manifest: ShellManifest): void {
  shells.set(manifest.id, manifest);
}

/** Look up a registered shell by id. */
export function getShell(id: string): ShellManifest | undefined {
  return shells.get(id);
}

/** All registered shell ids, in registration order. */
export function listShellIds(): string[] {
  return [...shells.keys()];
}

/**
 * Mount a registered shell into the element and return its disposer.
 * Anything already mounted at that element is unmounted first.
 */
export function mountShell(id: string, element: HTMLElement): () => void {
  const shell = shells.get(id);
  if (!shell) {
    throw new Error(
      `shell '${id}' is not registered (known: ${[...shells.keys()].join(', ') || 'none'})`
    );
  }
  unmountShell(element);
  const dispose = shell.mount(element);
  active.set(element, dispose);
  return dispose;
}

/** Unmount whatever shell is mounted at the element. True if one was. */
export function unmountShell(element: HTMLElement): boolean {
  const dispose = active.get(element);
  if (!dispose) return false;
  active.delete(element);
  dispose();
  return true;
}
