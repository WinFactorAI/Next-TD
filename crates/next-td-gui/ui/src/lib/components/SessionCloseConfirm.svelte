<script lang="ts">
  // Asks before a user's own close cuts off live work (stores/navigation.ts's
  // closeRequest). Cancel holds the focus, so a stray Enter — or a key meant for
  // the terminal the dialog covers — never closes anything. Sessions that ended
  // on their own never come through here.
  import Modal from './Modal.svelte';
  import { closeRequest, closeSession } from '$lib/stores/navigation';
  import { sessionTitle } from '$lib/stores/sessions';
  import { t } from '$lib/i18n';

  let cancelButton = $state<HTMLButtonElement>();

  const session = $derived($closeRequest);

  // `autofocus` yields to whatever holds the focus, often a live terminal.
  $effect(() => {
    if (session) cancelButton?.focus();
  });

  function cancel(): void {
    closeRequest.set(null);
  }

  function close(): void {
    const s = session;
    closeRequest.set(null);
    if (s) closeSession(s.id);
  }

  const button =
    'inline-flex items-center justify-center rounded-full px-7 py-2.5 text-sm font-medium transition ' +
    'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus disabled:opacity-50';
</script>

{#if session}
  <Modal label={$t('sessionClose.title')} onClose={cancel}>
    <div class="space-y-3 px-5 py-4">
      <h2 class="text-sm font-semibold">{$t('sessionClose.title')}</h2>
      <p class="text-sm text-muted">
        {#if session.kind === 'sql'}
          {$t('sessionClose.bodySql', { title: sessionTitle(session) })}
        {:else}
          {$t('sessionClose.body', { title: sessionTitle(session) })}
        {/if}
      </p>
      <div class="flex justify-end gap-2 pt-1">
        <button
          bind:this={cancelButton}
          type="button"
          class="{button} text-muted hover:bg-surface-inset hover:text-fg"
          onclick={cancel}
        >
          {$t('quit.cancel')}
        </button>
        <button
          type="button"
          class="{button} bg-status-crit text-bg hover:opacity-90 active:scale-[0.98]"
          onclick={close}
        >
          {$t('sessionClose.close')}
        </button>
      </div>
    </div>
  </Modal>
{/if}
