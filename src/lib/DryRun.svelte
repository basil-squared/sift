<script lang="ts">
  import { bytes, type DryRunReport } from "./types";

  let {
    report,
    onclose,
    onproceed,
  }: {
    report: DryRunReport;
    onclose: () => void;
    onproceed: () => void;
  } = $props();

  const savings = $derived(
    report.sourceBytes > 0
      ? Math.round((1 - report.estimatedBytes / report.sourceBytes) * 100)
      : 0,
  );

  // Warnings are informational; only a hard blocker should stop the move.
  const blocked = $derived(!report.libraryWritable || !report.enoughSpace);
</script>

<div class="panel">
  <header>
    <h2>Dry run</h2>
    <button class="x" onclick={onclose} aria-label="Close">×</button>
  </header>

  <dl>
    <div>
      <dt>albums</dt>
      <dd>{report.albums}</dd>
    </div>
    <div>
      <dt>files</dt>
      <dd>{report.files}</dd>
    </div>
    <div>
      <dt>on disk</dt>
      <dd>{bytes(report.sourceBytes)}</dd>
    </div>
    <div>
      <dt>will upload</dt>
      <dd>
        {bytes(report.estimatedBytes)}
        {#if savings > 1}<span class="save">−{savings}%</span>{/if}
      </dd>
    </div>
    <div>
      <dt>free on server</dt>
      <dd class:bad={!report.enoughSpace}>{bytes(report.freeBytes)}</dd>
    </div>
    {#if report.resumableBytes > 0}
      <!-- Left over from an interrupted run; it won't be sent again. -->
      <div>
        <dt>resumable</dt>
        <dd>{bytes(report.resumableBytes)}</dd>
      </div>
    {/if}
  </dl>

  {#if report.warnings.length}
    <ul class="warnings">
      {#each report.warnings as w}
        <li>{w}</li>
      {/each}
    </ul>
  {:else}
    <p class="clean">Nothing looks wrong.</p>
  {/if}

  {#if report.collisions.length}
    <details>
      <summary
        >{report.collisions.length} folder(s) already hold other files</summary
      >
      <ul class="coll">
        {#each report.collisions.slice(0, 12) as c}
          <li>{c}</li>
        {/each}
        {#if report.collisions.length > 12}
          <li class="more">+ {report.collisions.length - 12} more</li>
        {/if}
      </ul>
    </details>
  {/if}

  <div class="row">
    <button class="go" onclick={onproceed} disabled={blocked}>
      {blocked ? "Can't move yet" : "Looks good — move"}
    </button>
    <button onclick={onclose}>Back</button>
  </div>
</div>

<style>
  .panel {
    width: 300px;
    flex: 0 0 300px;
    border-left: 1px solid var(--line);
    background: var(--void-1);
    padding: 12px;
    overflow-y: auto;
    height: 100%;
  }

  header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-bottom: 12px;
  }

  h2 {
    font-size: 13px;
    font-weight: 500;
    margin: 0;
  }

  .x {
    border: none;
    color: var(--fg-dim);
    font-size: 16px;
    line-height: 1;
    padding: 2px 6px;
  }

  dl {
    margin: 0 0 12px;
    font-family: var(--mono);
    font-size: 11.5px;
  }

  dl div {
    display: flex;
    justify-content: space-between;
    padding: 2px 0;
  }

  dt {
    color: var(--fg-faint);
  }

  dd {
    margin: 0;
    color: var(--fg-dim);
  }

  dd.bad {
    color: var(--magenta);
  }

  .save {
    color: var(--cyan);
    margin-left: 5px;
  }

  .warnings {
    list-style: none;
    padding: 0;
    margin: 0 0 12px;
  }

  .warnings li {
    font-size: 11.5px;
    line-height: 1.5;
    color: var(--amber);
    border-left: 2px solid var(--amber);
    padding: 5px 0 5px 8px;
    margin-bottom: 5px;
  }

  .clean {
    font-size: 12px;
    color: var(--cyan);
    margin: 0 0 12px;
  }

  details {
    font-size: 11.5px;
    color: var(--fg-dim);
    margin-bottom: 12px;
  }

  summary {
    cursor: pointer;
    color: var(--fg-faint);
  }

  .coll {
    list-style: none;
    padding: 6px 0 0;
    margin: 0;
    font-family: var(--mono);
    font-size: 10.5px;
    line-height: 1.6;
    word-break: break-all;
  }

  .more {
    color: var(--fg-faint);
  }

  .row {
    display: flex;
    gap: 8px;
  }
</style>
