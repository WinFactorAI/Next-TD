import { get, writable } from 'svelte/store';

// Whether the OS starts Next-TD at login (Settings → Window). The switch reads
// the OS's own registry — never a remembered copy — so an entry changed outside
// the app still shows the truth; a flip is optimistic and reverts with the
// reason when the OS refuses.
const { subscribe, set } = writable(false);
export const autostart = { subscribe };

let ready = false;

/** Seed the switch from the OS once the backend is reachable. */
export async function hydrateAutostart(): Promise<void> {
  if (ready) return;
  ready = true;
  try {
    const { autostartIsEnabled } = await import('$lib/ipc/commands');
    set(await autostartIsEnabled());
  } catch {
    // Not under Tauri (tests, preview): the switch stays off and inert.
  }
}

/** Flips the login item; `onRefuse` hears the reason and the switch reverts. */
export async function toggleAutostart(onRefuse: (reason: string) => void): Promise<void> {
  const on = !get(autostart);
  set(on);
  try {
    const { autostartEnable, autostartDisable, autostartIsEnabled } = await import('$lib/ipc/commands');
    if (on) await autostartEnable();
    else await autostartDisable();
    // What the OS now holds wins, even when it differs from the ask.
    set(await autostartIsEnabled());
  } catch (e) {
    set(!on);
    onRefuse(e instanceof Error ? e.message : String(e));
  }
}
