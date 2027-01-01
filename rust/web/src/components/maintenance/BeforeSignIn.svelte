<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import { missing, type BeforeSignIn } from '../../lib/before-sign-in';
  import { failed } from '../../lib/feedback.svelte';
  import CopyButton from '../CopyButton.svelte';
  import Toggle from '../Toggle.svelte';

  // Turning this on or off changes what the switch above can do, so the panel reads that again.
  let { onchange }: { onchange?: () => void } = $props();

  let status = $state<BeforeSignIn | null>(null);
  let saving = $state(false);
  const steps = $derived(status ? missing(status) : []);
  onMount(() => {
    void api.host.beforeSignIn().then(state => { status = state; }).catch(() => {});
  });

  async function change() {
    if (!status || saving) return;
    saving = true;
    const before = status;
    status = { ...before, enabled: !before.enabled };
    try {
      status = await api.host.setBeforeSignIn(!before.enabled);
      onchange?.();
    } catch (error) {
      status = before;
      failed('Could not change what starts before sign-in', error);
    } finally {
      saving = false;
    }
  }
</script>

{#if status && status.enabled !== null}
  <Toggle label="Stream private games before anyone signs in"
    hint="After a restart, games that run in Gamescope stream without a sign-in at this PC. The desktop still needs one. All services of your user then start with the PC."
    checked={status.enabled} disabled={saving} onchange={change} />
  {#if !saving}
    {#each steps as step (step.text)}
      <div class="notice" role="status">
        <p>{step.text}</p>
        {#if step.command}
          <div class="command"><code>{step.command}</code><CopyButton value={step.command} label="Copy command" what="the command" /></div>
        {/if}
      </div>
    {/each}
  {/if}
{/if}

<style>
  p {
    margin: 0;
  }
  .command {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
  }
  code {
    min-width: 0;
    overflow-wrap: anywhere;
    user-select: all;
  }
</style>
