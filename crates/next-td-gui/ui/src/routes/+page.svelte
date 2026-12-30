<!-- Content follows the active entity (tech-gui.md §2): exactly one of Dashboard,
     Snippets, or one session. Terminal and SFTP tabs live in a persistent layer so
     their scrollback / byte stream (terminal) and pane state (SFTP) survive switching
     away — only visibility toggles. The list_hosts call feeds the status-bar count. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { listHosts, sqlListConnections } from '$lib/ipc/commands';
  import { hosts } from '$lib/stores/hosts';
  import { sqlConnections } from '$lib/stores/sqlClient';
  import { refreshSqlScripts } from '$lib/stores/sqlScripts';
  import { lastError } from '$lib/stores/notifications';
  import { activeEntity } from '$lib/stores/activeEntity';
  import { sessions } from '$lib/stores/sessions';
  import AppShell from '$lib/components/AppShell.svelte';
  import Dashboard from '$lib/screens/Dashboard.svelte';
  import Snippets from '$lib/screens/Snippets.svelte';
  import Settings from '$lib/screens/Settings.svelte';
  import SqlSessionView from '$lib/screens/SqlSessionView.svelte';
  import TerminalView from '$lib/screens/TerminalView.svelte';
  import SftpView from '$lib/screens/SftpView.svelte';
  import HostMonitorDock from '$lib/components/HostMonitorDock.svelte';
  import FilePanel from '$lib/components/FilePanel.svelte';
  import { monitorPanel } from '$lib/stores/monitorPanel';
  import { filePanel } from '$lib/stores/filePanel';

  onMount(async () => {
    try {
      hosts.set(await listHosts());
    } catch (err) {
      lastError.set(err instanceof Error ? err.message : String(err));
    }
    // The SQL connections feed the dashboard's db cards and the palette's db
    // picker; a failure here never blocks the host list above.
    try {
      sqlConnections.set(await sqlListConnections());
    } catch {
      // Backend-side or file error; the surfaces show an empty list and the
      // dashboard's add-db flow can still surface a real error on save.
    }
    // The synced SQL script library feeds the query window's Scripts dropdown;
    // same non-blocking shape as the connections load.
    void refreshSqlScripts().catch(() => {});
  });

  const activeSessionId = $derived($activeEntity.kind === 'session' ? $activeEntity.id : null);
  // The FinalShell-style monitor dock rides along with the active session.
  const activeSession = $derived($sessions.find((s) => s.id === activeSessionId));
  // The docked file panel follows the active *terminal* tab (it browses that
  // tab's hidden SFTP session); an SFTP tab has its own dual panes.
  const activeTerminal = $derived(
    activeSession?.kind === 'terminal' ? activeSession : undefined
  );
  const filePanelShown = $derived($filePanel.open && activeTerminal != null);
  // Keyed by tab: switching tabs remounts the panel onto the new tab's session,
  // dropping any open viewer — browse state lives in the sftp store and survives.
  const filePanelDock = $derived($filePanel.dock);
  // A selector (Dashboard/Snippets) owns the overlay; a session owns the
  // persistent layer. The two are mutually exclusive — the §2 exactly-one-active
  // invariant.
  const selectorActive = $derived(
    $activeEntity.kind === 'dashboard' ||
      $activeEntity.kind === 'snippets' ||
      $activeEntity.kind === 'settings'
  );
</script>

<AppShell>
  <div class="flex h-full">
    {#if filePanelShown && filePanelDock === 'left' && activeTerminal}
      <FilePanel tabId={activeTerminal.id} hostName={activeTerminal.hostName} dock="left" />
    {/if}

    <div class="flex h-full min-w-0 flex-1 flex-col">
      <div class="relative min-h-0 flex-1">
        {#each $sessions as s (s.id)}
          {#if s.kind === 'terminal'}
            <TerminalView session={s} active={activeSessionId === s.id} />
          {:else if s.kind === 'sql'}
            <SqlSessionView session={s} active={activeSessionId === s.id} />
          {:else}
            <SftpView session={s} active={activeSessionId === s.id} />
          {/if}
        {/each}

        {#if selectorActive}
          <!-- Inset the scroll container (not the content) below the macOS title-bar strip,
               so selector content scrolls within its pane and never under the traffic lights. -->
          <div class="absolute inset-0 pt-[var(--titlebar-h)]">
            <div class="h-full overflow-auto overscroll-contain">
              {#if $activeEntity.kind === 'dashboard'}
                <Dashboard />
              {:else if $activeEntity.kind === 'snippets'}
                <Snippets />
              {:else if $activeEntity.kind === 'settings'}
                <Settings />
              {/if}
            </div>
          </div>
        {/if}
      </div>

      {#if filePanelShown && filePanelDock === 'bottom' && activeTerminal}
        <FilePanel tabId={activeTerminal.id} hostName={activeTerminal.hostName} dock="bottom" />
      {/if}
    </div>

    {#if activeSession && activeSession.kind !== 'sql' && $monitorPanel}
      <HostMonitorDock hostName={activeSession.hostName} />
    {/if}
  </div>
</AppShell>
