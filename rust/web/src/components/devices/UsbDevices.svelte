<script lang="ts">
  import FailureText from '../FailureText.svelte';
  import Button from '../Button.svelte';
  import Icon from '../Icon.svelte';
  import Panel from '../Panel.svelte';
  import Toggle from '../Toggle.svelte';
  import DeviceRow from './DeviceRow.svelte';
  import RowMenu from './RowMenu.svelte';
  import { navigate } from '../../lib/router.svelte';
  import type { UsbAttachment, UsbHostState } from '../../lib/api';
  import { hostState, inOrder, usbId, usbState } from './usb';

  let {
    devices,
    host = null,
    hostError = null,
    restartMayHelp = false,
    error = '',
    busy = null,
    acting = false,
    ondetach,
    onretry,
    onswitch,
  }: {
    devices: UsbAttachment[];
    /** Where this PC stands; null until it is known. */
    host?: UsbHostState | null;
    /** Why the last set up failed. */
    hostError?: string | null;
    /** The driver works since its first installation, without the restart its installer asks for. */
    restartMayHelp?: boolean;
    /** Why the list could not be loaded. */
    error?: string;
    /** The attachment being given back. */
    busy?: number | null;
    /** Another action on the page is under way. */
    acting?: boolean;
    ondetach: (device: UsbAttachment) => void;
    onretry: () => void;
    /** Set up, and the switch once it is done. */
    onswitch: (on: boolean) => void;
  } = $props();

  const pc = $derived(host === null ? null : hostState(host));
  const unset = $derived(host === 'needs_setup' || host === 'setting_up' || host === 'needs_administrator');
</script>

<Panel title="USB devices" description={unset ? 'Use a wheel, stick or headset plugged into your device on this PC.'
  : host === 'ready' && restartMayHelp ? 'If a USB device does not appear, restart this PC once.' : undefined} flush>
  {#if error}
    <div class="notice danger usb-error" role="alert">
      <FailureText title="Could not load USB devices." detail={error} />
      <Button size="sm" onclick={onretry}>Retry</Button>
    </div>
  {/if}
  {#if hostError && host === 'needs_setup'}
    <div class="notice danger usb-error" role="alert">
      <div>
        <FailureText title="USB devices could not be set up." />
        <p>{hostError}</p>
      </div>
    </div>
  {/if}
  <ul>
    {#if pc}
      <li>
        <DeviceRow short>
          {#snippet mark()}<Icon name="monitor" size={22} />{/snippet}
          <span class="name">This PC</span>
          <p class="state" class:warn={pc.warn} role="status">{pc.label}</p>
          {#snippet action()}
            {#if host === 'needs_setup' && hostError}
              <Button variant="primary" size="sm" disabled={acting} onclick={() => onswitch(true)}>Try again</Button>
            {:else if host === 'needs_setup' || host === 'setting_up'}
              <Button variant="primary" size="sm" disabled={acting} busy={host === 'setting_up'} onclick={() => onswitch(true)}>Set up<span class="visually-hidden"> USB devices</span></Button>
            {:else if host === 'needs_administrator'}
              <Button size="sm" onclick={() => navigate('/troubleshoot#usb')}>Show how</Button>
            {:else}
              {#key host}<Toggle bare label="USB devices" checked={host !== 'off'} disabled={acting} onchange={onswitch} />{/key}
            {/if}
          {/snippet}
          {#snippet menu()}<RowMenu absent>{#snippet label()}More{/snippet}</RowMenu>{/snippet}
        </DeviceRow>
      </li>
    {/if}
    {#each inOrder(devices) as device (device.id)}
      {@const state = usbState(device)}
      <li>
        <DeviceRow short>
          {#snippet mark()}<Icon name="usb" size={22} />{/snippet}
          <span class="name">{device.name}</span>
          <p class="state" class:warn={state.warn}>{state.label}</p>
          {#snippet action()}
            <Button size="sm" disabled={busy !== null || device.state === 'detaching'} busy={busy === device.id} onclick={() => ondetach(device)}>
              Give back<span class="visually-hidden"> {device.name}</span>
            </Button>
          {/snippet}
          {#snippet menu()}
            <RowMenu>
              {#snippet label()}More<span class="visually-hidden"> for {device.name}</span>{/snippet}
              <span class="muted mono">{usbId(device)} · {device.busid}</span>
              {#if device.error}<FailureText detail={device.error} />{/if}
            </RowMenu>
          {/snippet}
        </DeviceRow>
      </li>
    {/each}
  </ul>
</Panel>

<style>
  .usb-error {
    margin: var(--space-3) var(--space-5);
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li + li {
    border-top: 1px solid var(--line);
  }
  .name {
    font-size: var(--text);
    font-weight: var(--weight-semibold);
    overflow-wrap: anywhere;
  }
  .state {
    color: var(--ink-2);
    font-size: var(--text-sm);
  }
  .warn {
    color: var(--warn);
  }
</style>
