<script lang="ts">
  import { tick } from 'svelte';
  import Button from '../Button.svelte';
  import RemoveButton from '../RemoveButton.svelte';
  import { keepRowFocus } from '../../lib/design/focus';
  import type { ConfigValue } from '../../lib/api';
  import { MAX_SIZES, readSize, sizeErrors, sizeText, type DisplaySize } from '../../lib/display-sizes';
  import { toList } from './values';

  let {
    id,
    value,
    onchange,
    oninvalid,
  }: {
    id: string;
    value: ConfigValue;
    onchange: (value: ConfigValue) => void;
    oninvalid?: (text: string | null) => void;
  } = $props();

  const sizes = $derived(toList(value).map(readSize));
  const problems = $derived(sizeErrors(sizes));

  let rowsElement = $state<HTMLElement>();

  // As for shared folders: a wrong row stays, and holds the save.
  function setSizes(next: DisplaySize[]) {
    const rows = next.map(sizeText);
    onchange(rows);
    oninvalid?.(sizeErrors(next).some(Boolean) ? JSON.stringify(rows) : null);
  }
  const setSize = (index: number, change: Partial<DisplaySize>) =>
    setSizes(sizes.map((size, at) => (at === index ? { ...size, ...change } : size)));

  async function addRow() {
    setSizes([...sizes, { width: '', height: '', refresh: '' }]);
    await tick();
    const rows = rowsElement?.querySelectorAll('[data-row]');
    rows?.[rows.length - 1]?.querySelector('input')?.focus();
  }
</script>

{#snippet field(index: number, name: keyof DisplaySize, label: string, placeholder: string)}
  <label class="cell">
    <span class="cell-label">{label}<span class="visually-hidden">{` ${index + 1}`}</span></span>
    <input
      class="input mono"
      inputmode="decimal"
      autocomplete="off"
      {placeholder}
      aria-invalid={problems[index] ? 'true' : undefined}
      aria-describedby={problems[index] ? `${id}-${index}-error` : undefined}
      value={sizes[index]?.[name] ?? ''}
      oninput={(event) => setSize(index, { [name]: event.currentTarget.value.replace(/[x×@]/gi, '') })}
    />
  </label>
{/snippet}

<div class="setting-rows" {id} bind:this={rowsElement} {@attach keepRowFocus}>
  {#each sizes as _, index}
    <div class="size" data-row>
      {@render field(index, 'width', 'Width', '1280')}
      {@render field(index, 'height', 'Height', '1024')}
      {@render field(index, 'refresh', 'Refresh rate (Hz)', '')}
      <RemoveButton label="Remove size {index + 1}" onclick={() => setSizes(sizes.filter((_, at) => at !== index))} />
      {#if problems[index]}<p class="error" id="{id}-{index}-error">{problems[index]}</p>{/if}
    </div>
  {:else}
    <p class="none">No sizes added.</p>
  {/each}
  {#if sizes.length < MAX_SIZES}
    <div><Button size="sm" icon="plus" onclick={addRow}>Add size</Button></div>
  {/if}
</div>

<style>
  .size {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr)) auto;
    gap: var(--space-2);
    align-items: end;
  }
  .size .error {
    grid-column: 1 / -1;
    margin: 0;
  }
</style>
