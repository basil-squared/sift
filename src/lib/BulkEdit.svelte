<script lang="ts">
  import type { Album } from "./types";

  let {
    albums,
    onapply,
    onclear,
    busy = false,
  }: {
    albums: Album[];
    onapply: (fields: {
      albumArtist?: string;
      title?: string;
      year?: number;
    }) => void;
    onclear: () => void;
    busy?: boolean;
  } = $props();

  let albumArtist = $state("");
  let title = $state("");
  let year = $state("");

  // Show what the selection currently holds, so it's obvious when you're about
  // to overwrite several different values with one. Blanking the field means
  // "leave alone", which needs to be visibly different from "set to empty".
  function summarise(pick: (a: Album) => string): string {
    const values = [...new Set(albums.map(pick).filter(Boolean))];
    if (values.length === 0) return "—";
    if (values.length === 1) return values[0];
    return `${values.length} different`;
  }

  const artistNow = $derived(summarise((a) => a.album_artist.value));
  const titleNow = $derived(summarise((a) => a.title.value));

  const dirty = $derived(
    albumArtist.trim() !== "" || title.trim() !== "" || year.trim() !== "",
  );

  function apply() {
    const fields: { albumArtist?: string; title?: string; year?: number } = {};
    if (albumArtist.trim()) fields.albumArtist = albumArtist.trim();
    if (title.trim()) fields.title = title.trim();
    const y = parseInt(year, 10);
    if (!Number.isNaN(y)) fields.year = y;
    onapply(fields);
    albumArtist = "";
    title = "";
    year = "";
  }
</script>

<div class="bar" role="region" aria-label="Bulk edit">
  <div class="count">
    <strong>{albums.length}</strong> selected
    <button class="clear" onclick={onclear} aria-label="Clear selection"
      >×</button
    >
  </div>

  <label>
    <span>album artist <em>{artistNow}</em></span>
    <input
      type="text"
      bind:value={albumArtist}
      placeholder="leave blank to keep"
      onkeydown={(e) => e.key === "Enter" && dirty && apply()}
    />
  </label>

  <label>
    <span>album <em>{titleNow}</em></span>
    <input
      type="text"
      bind:value={title}
      placeholder="leave blank to keep"
      onkeydown={(e) => e.key === "Enter" && dirty && apply()}
    />
  </label>

  <label class="yr">
    <span>year</span>
    <input type="text" bind:value={year} placeholder="—" inputmode="numeric" />
  </label>

  <button class="go" onclick={apply} disabled={!dirty || busy}>
    {busy ? "Applying…" : `Apply to ${albums.length}`}
  </button>
</div>

<style>
  /* Sits above the footer rather than floating over the tree: it appears and
     disappears with the selection, and content shifting under a cursor is
     worse than the pane getting shorter. */
  .bar {
    display: flex;
    align-items: flex-end;
    gap: 10px;
    padding: 8px 12px;
    border-top: 1px solid var(--magenta-dim);
    background: var(--void-2);
  }

  .count {
    display: flex;
    align-items: center;
    gap: 4px;
    font-family: var(--mono);
    font-size: 11px;
    color: var(--fg-dim);
    white-space: nowrap;
    padding-bottom: 6px;
  }

  .count strong {
    color: var(--magenta);
    font-weight: 500;
  }

  .clear {
    border: none;
    color: var(--fg-faint);
    font-size: 14px;
    line-height: 1;
    padding: 0 4px;
  }

  .clear:hover {
    background: none;
    color: var(--magenta);
  }

  label {
    flex: 1;
    min-width: 0;
  }

  label.yr {
    flex: 0 0 64px;
  }

  span {
    display: block;
    font-size: 10px;
    color: var(--fg-faint);
    margin-bottom: 3px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  /* Current value, so you can see what you're replacing. */
  em {
    font-style: normal;
    color: var(--fg-dim);
  }

  .bar button.go {
    white-space: nowrap;
    padding: 6px 12px;
  }
</style>
