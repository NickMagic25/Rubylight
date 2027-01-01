<script lang="ts">
  import type { Snippet } from 'svelte';
  import Icon from '../Icon.svelte';

  let { label, absent = false, children }: {
    /** The button's word, and unseen what the menu is for. */
    label: Snippet;
    /** Keeps the menu's place in a row without one. */
    absent?: boolean;
    children?: Snippet;
  } = $props();

  /** A row menu closes on a click outside it and on Escape, like other menus. */
  function menu(node: HTMLDetailsElement) {
    const outside = (event: MouseEvent) => {
      const target = event.target as Element;
      if (!node.open || node.contains(target)) return;
      // A confirm dialog a menu item opened is not "outside": its Cancel gives focus
      // back to that item, which must still be there. Checked in the capture phase,
      // before the Cancel handler closes the dialog.
      if (target.closest?.('dialog[open]')) return;
      const focused = node.contains(document.activeElement);
      node.open = false;
      if (focused) node.querySelector('summary')?.focus();
    };
    const escape = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || !node.open) return;
      node.open = false;
      node.querySelector('summary')?.focus();
    };
    document.addEventListener('click', outside, true);
    node.addEventListener('keydown', escape);
    return {
      destroy() {
        document.removeEventListener('click', outside, true);
        node.removeEventListener('keydown', escape);
      },
    };
  }
</script>

<details class="more" class:absent inert={absent} aria-hidden={absent || undefined} use:menu><summary>{@render label()}<Icon name="chevron" size={14} /></summary><div class="menu-list">{@render children?.()}</div></details>

<style>
  /* Row menus: a quiet button that opens a small list over the page. */
  /* The menu's words, not its empty edge, end where the row does. */
  .more { position: relative; margin-inline-end: calc(-1 * var(--space-3)); }
  .absent { visibility: hidden; }
  .more > summary {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    min-height: var(--control-height);
    padding: 0 var(--space-3);
    border-radius: var(--radius);
    color: var(--ink-2);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    list-style: none;
    transition: background var(--duration-fast);
  }
  .more > summary::-webkit-details-marker { display: none; }
  .more > summary::before,
  .more > summary::after { content: none; display: none; }
  .more > summary :global(svg) { transform: rotate(90deg); transition: transform var(--duration-fast) var(--ease-standard); }
  .more[open] > summary :global(svg) { transform: rotate(-90deg); }
  .more > summary:hover,
  .more[open] > summary { background: var(--sunken); color: var(--ink); }
  .menu-list {
    animation: console-enter var(--duration-fast) var(--ease-enter);
    position: absolute;
    inset-inline-end: var(--space-3);
    top: calc(100% + var(--space-1));
    z-index: var(--z-sticky);
    display: grid;
    gap: var(--space-2);
    min-width: 200px;
    padding: var(--space-2);
    background: var(--panel-raised);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    box-shadow: var(--shadow-pop);
  }
</style>
