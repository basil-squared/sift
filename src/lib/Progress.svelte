<script lang="ts">
  import { bytes, type Progress } from "./types";

  let {
    progress,
    onundo,
    ondismiss,
    oncancel,
    undoing = false,
    undoResult = null,
    cancelling = false,
  }: {
    progress: Progress;
    onundo: () => void;
    ondismiss: () => void;
    oncancel: () => void;
    undoing?: boolean;
    undoResult?: string | null;
    cancelling?: boolean;
  } = $props();

  // Phases are listed up front because they have wildly different durations —
  // connecting is 200ms, moving is four minutes. A single morphing label makes
  // the fast phases look like glitches.
  const PHASES = [
    "connecting",
    "creating_folders",
    "moving",
    "finalizing",
  ] as const;

  const currentIndex = $derived(
    progress.phase === "done"
      ? PHASES.length
      : PHASES.indexOf(progress.phase as never),
  );

  const pct = $derived.by(() => {
    if (progress.phase === "done") return 100;
    if (progress.phase === "moving" && progress.bytes_total > 0)
      return 10 + (progress.bytes_done / progress.bytes_total) * 82;
    if (progress.phase === "finalizing") return 95;
    if (progress.phase === "creating_folders") return 8;
    return 2;
  });

  const label = $derived.by(() => {
    switch (progress.phase) {
      case "connecting":
        return "Connecting with key";
      case "creating_folders":
        return `Creating ${progress.total} folders`;
      case "moving":
        return `Moving ${progress.file_name}`;
      case "finalizing":
        return "Verifying and setting permissions";
      case "done":
        if (progress.cancelled) {
          return `Stopped — ${progress.albums_moved} albums moved before you cancelled`;
        }
        return progress.failures.length
          ? `Done — ${progress.albums_moved} moved, ${progress.failures.length} failed`
          : `Done — ${progress.albums_moved} albums moved`;
    }
  });

  const stat = $derived.by(() => {
    if (progress.phase === "moving")
      return `${progress.files_done}/${progress.files_total} files \u00b7 ${bytes(progress.bytes_done)}/${bytes(progress.bytes_total)}`;
    if (progress.phase === "done")
      return `${Math.round(progress.elapsed_secs)}s`;
    return "";
  });

  const eta = $derived.by(() => {
    if (progress.phase !== "moving" || progress.bytes_per_sec === 0) return "";
    const left =
      (progress.bytes_total - progress.bytes_done) / progress.bytes_per_sec;
    return `${bytes(progress.bytes_per_sec)}/s \u00b7 about ${Math.max(1, Math.round(left))}s left`;
  });

  const PHASE_LABEL: Record<string, string> = {
    connecting: "Connecting with key",
    creating_folders: "Creating folders",
    moving: "Moving files",
    finalizing: "Verifying and setting permissions",
  };
</script>

<div class="prog">
  <ul>
    {#each PHASES as p, i}
      <li class:done={i < currentIndex} class:run={i === currentIndex}>
        <span class="tick"
          >{i < currentIndex
            ? "\u2713"
            : i === currentIndex
              ? "\u25b8"
              : "\u00b7"}</span
        >
        {PHASE_LABEL[p]}
      </li>
    {/each}
  </ul>

  <div class="head">
    <span class="label" class:ok={progress.phase === "done"}>{label}</span>
    <span class="stat">{stat}</span>
  </div>

  <div class="bar">
    <div
      class="fill"
      class:ok={progress.phase === "done"}
      style="width: {pct.toFixed(1)}%"
    ></div>
  </div>

  <div class="foot">
    <span class="sub">
      {#if undoResult}
        {undoResult}
      {:else if progress.phase === "done" && progress.cancelled}
        Partial work kept on the server — moving again resumes where this left
        off
      {:else if progress.phase === "done"}
        Undo log written
      {:else}
        {eta}
      {/if}
    </span>
    <!-- Cancel and undo share a slot: the moment you notice something went
         wrong is the moment the run finishes. -->
    {#if progress.phase === "done"}
      <div class="actions">
        <button onclick={onundo} disabled={undoing}>
          {undoing ? "Undoing…" : "Undo this move"}
        </button>
        <!-- Dismiss is only offered once the move is finished. Mid-transfer it
             would look like a cancel button while doing nothing of the sort. -->
        <button
          class="close"
          onclick={ondismiss}
          disabled={undoing}
          aria-label="Close and start another"
        >
          ×
        </button>
      </div>
    {:else}
      <button onclick={oncancel} disabled={cancelling}>
        {cancelling ? "Stopping…" : "Stop"}
      </button>
    {/if}
  </div>

  {#if progress.phase === "done" && progress.failures.length}
    <ul class="fails">
      {#each progress.failures as f}
        <li><code>{f.source}</code> — {f.reason}</li>
      {/each}
    </ul>
  {/if}
</div>

<style>
  .prog {
    padding: 10px 14px;
    border-top: 1px solid var(--line);
    background: var(--void-1);
  }

  ul {
    list-style: none;
    margin: 0 0 10px;
    padding: 0;
    font-family: var(--mono);
    font-size: 11px;
    line-height: 1.8;
    color: var(--fg-faint);
  }

  li.done {
    color: var(--fg-dim);
  }

  li.run {
    color: var(--fg);
  }

  li.done .tick {
    color: var(--cyan);
  }

  li.run .tick {
    color: var(--magenta);
  }

  .tick {
    display: inline-block;
    width: 14px;
  }

  .head {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    gap: 12px;
    margin-bottom: 6px;
    font-family: var(--mono);
    font-size: 12px;
  }

  .label.ok {
    color: var(--cyan);
  }

  .stat {
    color: var(--fg-faint);
    font-size: 10.5px;
    white-space: nowrap;
  }

  .bar {
    height: 3px;
    background: var(--void-3);
    overflow: hidden;
  }

  .fill {
    height: 100%;
    background: var(--magenta);
    transition: width 140ms linear;
  }

  .fill.ok {
    background: var(--cyan);
  }

  .foot {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-top: 8px;
  }

  .sub {
    font-family: var(--mono);
    font-size: 10.5px;
    color: var(--fg-faint);
  }

  .actions {
    display: flex;
    gap: 6px;
    align-items: center;
  }

  .close {
    border: none;
    color: var(--fg-faint);
    font-size: 16px;
    line-height: 1;
    padding: 3px 8px;
  }

  .close:hover {
    background: none;
    color: var(--magenta);
  }

  .close:disabled {
    opacity: 0.4;
  }

  .fails {
    margin-top: 8px;
    font-size: 11px;
    color: var(--magenta);
  }

  .fails code {
    color: var(--fg-dim);
  }
</style>
