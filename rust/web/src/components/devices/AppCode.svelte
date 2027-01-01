<script lang="ts">
  // Where to get the app, as a code any phone or tablet camera reads. Beside it stands the code that pairs.
  import { APP_PAGE, APP_ROWS } from './app-qr';

  const size = APP_ROWS.length;
  const path = APP_ROWS.map((row, y) => Array.from({ length: size }, (_, x) =>
    (row >> (size - 1 - x)) & 1 ? `M${x} ${y}h1v1h-1z` : '').join('')).join('');
</script>

<div class="app">
  <div class="frame">
    <svg viewBox="-2 -2 {size + 4} {size + 4}" role="img" aria-label="QR code for {APP_PAGE}" shape-rendering="crispEdges"><path d={path} /></svg>
  </div>
  <p class="muted">Once Nightjar is on the device, choose Scan QR code here.</p>
</div>

<style>
  .app {
    display: grid;
    gap: var(--space-4);
    inline-size: min(100%, 280px);
    font-size: var(--text-sm);
  }
  /* The paper the pairing code has (QrPairing), so one takes the other's place without a jump. */
  .frame {
    width: 280px;
    max-width: 100%;
    height: 280px;
    padding: calc(var(--space-4) + var(--space-1));
    border-radius: var(--radius-xl);
    background: var(--qr-paper);
    box-shadow: var(--edge), var(--shadow-raised);
  }
  svg {
    display: block;
    width: 100%;
    height: 100%;
    fill: var(--qr-ink);
  }
</style>
