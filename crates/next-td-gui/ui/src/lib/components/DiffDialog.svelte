<script lang="ts">
  // The compare's target picker: the marked file (the base, left) against
  // another file (the target, right) — local, this tab's host, or another
  // host, whose login is a hidden session of its own (the relay dialog's
  // destination pattern, and for the same reason: a compare must reach a
  // second host without a tab of its own). Confirm runs the compare —
  // `diffOpen` is a direct read, nothing travels as an event — and hands
  // the outcome plus both resolved sides to the viewer, which keeps the
  // hidden sessions alive for the write-back.
  import { onDestroy } from 'svelte';
  import Modal from '$lib/components/Modal.svelte';
  import Select from '$lib/components/Select.svelte';
  import { Button, Icon } from '$lib/theme';
  import type { DiffResultDto, FileEntryDto } from '$lib/bindings';
  import { hosts, firstOfEachName } from '$lib/stores/hosts';
  import { sftp, joinLocal, joinRemote, type PaneSide } from '$lib/stores/sftp';
  import { diffOpen, sftpClose, sftpOpen } from '$lib/ipc/commands';
  import { endpointDto, type DiffEndpoint, type DiffPlace } from '$lib/stores/diff';
  import { maskText } from '$lib/stores/streamer';
  import { t } from '$lib/i18n';

  let {
    sourceId,
    hostName,
    source,
    localPath,
    remotePath,
    onCompare,
    onClose
  }: {
    /** This tab's backend session id — a `thisHost` side reads through it. */
    sourceId: number;
    /** This tab's host, kept out of the other-host choices. */
    hostName: string;
    /** The marked file that started the compare, and the pane it came from. */
    source: { side: PaneSide; entry: FileEntryDto };
    /** The panes' current directories — the counterpart's default. */
    localPath: string;
    remotePath: string;
    onCompare: (result: DiffResultDto, left: DiffEndpoint, right: DiffEndpoint) => void;
    onClose: () => void;
  } = $props();

  /** One side as the picker edits it: its place, its path, and — for another
   *  host — the login's session once it opens. */
  interface SideState {
    place: DiffPlace;
    path: string;
    hostName: string;
    /** The `otherHost` side's hidden session once connected. */
    sessionId: number | null;
    opening: boolean;
    error?: string;
  }

  // The marked file is the base (left). The target (right) defaults to the
  // same file name in the other pane's directory — the usual "what does the
  // server's copy of this look like" ask. Both are snapshots of the props
  // the dialog opened with: an edit inside changes them, a change outside
  // does not.
  // svelte-ignore state_referenced_locally
  let left = $state<SideState>(
    source.side === 'local'
      ? { place: 'local', path: source.entry.path, hostName: '', sessionId: null, opening: false }
      : { place: 'thisHost', path: source.entry.path, hostName: '', sessionId: null, opening: false }
  );
  // svelte-ignore state_referenced_locally
  let right = $state<SideState>(
    source.side === 'local'
      ? {
          place: 'thisHost',
          path: joinRemote(remotePath, source.entry.name),
          hostName: '',
          sessionId: null,
          opening: false
        }
      : {
          place: 'local',
          path: joinLocal(localPath, source.entry.name),
          hostName: '',
          sessionId: null,
          opening: false
        }
  );

  const choices = $derived(firstOfEachName($hosts).filter((h) => h.name !== hostName));

  function errMsg(err: unknown): string {
    return err instanceof Error ? err.message : String(err);
  }

  // --- A side's hidden session, the relay dialog's destination pattern ---------
  // Only an `otherHost` side has one. Picking its host opens it; the dialog's
  // end closes it — unless it was handed to the viewer, which owns it from
  // there for the compare's reads and the write-back.
  let dead = false;
  let handed = new Set<number>();

  function closeSession(side: SideState): void {
    const id = side.sessionId;
    side.sessionId = null;
    side.opening = false;
    side.error = undefined;
    if (id != null && !handed.has(id)) {
      sftp.remove(id);
      void sftpClose(id).catch(() => {});
    }
  }

  onDestroy(() => {
    dead = true;
    closeSession(left);
    closeSession(right);
  });

  /** A place change leaves the path as given; leaving another host closes its
   *  session, arriving at one opens it below. */
  function onPlace(side: SideState, place: DiffPlace): void {
    if (side.place === place) return;
    closeSession(side);
    side.place = place;
  }

  async function pickHost(side: SideState, name: string): Promise<void> {
    closeSession(side);
    side.hostName = name;
    if (!name) return;
    side.opening = true;
    try {
      const id = await sftpOpen(name);
      if (dead) {
        void sftpClose(id).catch(() => {});
        return;
      }
      side.sessionId = id;
      sftp.open(id, name);
    } catch (err) {
      if (!dead) side.error = errMsg(err);
    } finally {
      side.opening = false;
    }
  }

  // --- The compare --------------------------------------------------------------
  let comparing = $state(false);
  let error = $state<string | undefined>(undefined);

  /** The side as the backend gets it: this tab's session for `thisHost`, the
   *  hidden one for `otherHost`. */
  function resolved(side: SideState): DiffEndpoint {
    return {
      place: side.place,
      sessionId: side.place === 'thisHost' ? sourceId : side.sessionId,
      hostName: side.place === 'otherHost' ? side.hostName : undefined,
      path: side.path.trim()
    };
  }

  const ready = $derived(
    left.path.trim() !== '' &&
      right.path.trim() !== '' &&
      (left.place !== 'otherHost' || left.sessionId != null) &&
      (right.place !== 'otherHost' || right.sessionId != null) &&
      !left.opening &&
      !right.opening
  );

  async function run(): Promise<void> {
    if (comparing || !ready) return;
    const l = resolved(left);
    const r = resolved(right);
    comparing = true;
    error = undefined;
    try {
      const result = await diffOpen(endpointDto(l), endpointDto(r));
      if (dead) {
        // The dialog went away mid-compare; its sessions close with it.
        for (const side of [l, r]) {
          if (side.sessionId != null) {
            sftp.remove(side.sessionId);
            void sftpClose(side.sessionId).catch(() => {});
          }
        }
        return;
      }
      // The viewer owns the other-host sessions from here on; mark them so
      // the dialog's own end does not close them out from under it.
      for (const id of [l.sessionId, r.sessionId]) {
        if (id != null) handed.add(id);
      }
      onCompare(result, l, r);
    } catch (err) {
      if (!dead) error = errMsg(err);
    } finally {
      comparing = false;
    }
  }

  const placeSelect =
    'rounded-full border border-default bg-surface py-1 pl-2.5 pr-8 text-xs font-medium text-muted ' +
    'transition hover:border-strong hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus';
  const field =
    'w-full rounded-lg bg-surface-inset px-3 py-2 font-mono text-xs text-fg outline-none ' +
    'focus-visible:ring-2 focus-visible:ring-focus placeholder:text-faint';
</script>

<Modal label={$t('sftp.diff.title')} onClose={close}>
  <header class="border-b border-default px-5 py-3.5">
    <h2 class="text-sm font-semibold">{$t('sftp.diff.title')}</h2>
    <p class="mt-0.5 truncate font-mono text-xs text-muted" title={source.entry.path}>
      {$t('sftp.diff.base')}: {source.entry.path}
    </p>
  </header>
  <form
    onsubmit={(e) => {
      e.preventDefault();
      void run();
    }}
  >
    <div class="grid grid-cols-2 gap-5 px-5 py-4">
      {#each [{ side: 'left', state: left }, { side: 'right', state: right }] as { side, state } (side)}
        <label class="block space-y-1.5">
          <span class="text-xs font-medium text-muted">
            {side === 'left' ? $t('sftp.diff.base') : $t('sftp.diff.target')}
          </span>
          <Select
            bind:value={state.place}
            class={placeSelect}
            aria-label={side === 'left' ? $t('sftp.diff.base') : $t('sftp.diff.target')}
            onchange={(e) => onPlace(state, e.currentTarget.value as DiffPlace)}
          >
            <option value="local">{$t('sftp.diff.place.local')}</option>
            <option value="thisHost">{$t('sftp.diff.place.thisHost')}</option>
            <option value="otherHost">{$t('sftp.diff.place.otherHost')}</option>
          </Select>
          {#if state.place === 'otherHost'}
            <div class="space-y-1.5">
              <Select
                bind:value={state.hostName}
                class="w-full rounded-lg bg-surface-inset px-3 py-2 text-xs text-fg"
                aria-label={$t('sftp.diff.host')}
                onchange={(e) => void pickHost(state, e.currentTarget.value)}
              >
                <option value="" disabled>{$t('sftp.diff.pickHost')}</option>
                {#each choices as host (host.name)}
                  <option value={host.name}>{host.name}</option>
                {/each}
              </Select>
              {#if state.opening}
                <p class="text-xs text-muted">{$t('sftp.diff.comparing')}</p>
              {:else if state.error}
                <p class="text-xs text-status-crit">{$maskText(state.error)}</p>
              {/if}
            </div>
          {/if}
          <input
            bind:value={state.path}
            class={field}
            placeholder={$t('sftp.diff.path')}
            aria-label={side === 'left' ? $t('sftp.diff.base') : $t('sftp.diff.target')}
          />
        </label>
      {/each}
    </div>
    {#if error}
      <p class="px-5 pb-3 text-xs text-status-crit">{$maskText(error)}</p>
    {/if}
    <footer class="flex justify-end gap-2 border-t border-default px-5 py-3">
      <Button variant="ghost" onclick={onClose}>{$t('common.cancel')}</Button>
      <Button variant="primary" disabled={!ready || comparing} onclick={() => void run()}>
        <Icon name="compare" size={13} />
        {comparing ? $t('sftp.diff.comparing') : $t('sftp.diff.start')}
      </Button>
    </footer>
  </form>
</Modal>