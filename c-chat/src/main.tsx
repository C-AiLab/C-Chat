// Entry point — the window content is mounted through the shell registry.
// Only the built-in shell ('cchat.default') exists today; external shell
// loading does not exist. (The default UI slot registry was removed with the
// plugin subsystem — the slot call sites render their components directly;
// see docs/PLUGIN_EXCISION.md.)

import { registerShell, mountShell } from './shell/registry';
import { defaultShell } from './shell/defaultShell';

registerShell(defaultShell);
mountShell(defaultShell.id, document.getElementById('root')!);
