<script lang="ts">
  import type { Album, Plan, Track } from "./types";

  let {
    plan,
    selected = $bindable(),
    checked = $bindable(),
    filter = "",
    problemsOnly = false,
  }: {
    plan: Plan;
    selected: { kind: "album" | "track"; id: string } | null;
    checked: Set<string>;
    filter?: string;
    problemsOnly?: boolean;
  } = $props();

  // Artists are derived, not stored — the plan is a flat album list and the
  // artist level is purely a display grouping.
  const byArtist = $derived.by(() => {
    const q = filter.trim().toLowerCase();
    const map = new Map<string, Album[]>();
    for (const a of plan.albums) {
      // Filtering happens here rather than in the backend: the plan is already
      // in memory and re-planning on every keystroke would be absurd.
      if (
        problemsOnly &&
        a.status !== "needs_you" &&
        a.status !== "contributable"
      )
        continue;
      if (
        q &&
        !a.title.value.toLowerCase().includes(q) &&
        !a.album_artist.value.toLowerCase().includes(q) &&
        !a.tracks.some((t) => t.title.value.toLowerCase().includes(q))
      )
        continue;
      const key = a.album_artist.value || "Unknown Artist";
      if (!map.has(key)) map.set(key, []);
      map.get(key)!.push(a);
    }
    return [...map.entries()].sort((x, y) => x[0].localeCompare(y[0]));
  });

  // Shift-click selects a range, the way every file manager does. Without it,
  // "fix these twelve albums from the same rip" is twelve separate clicks.
  let lastToggled = $state<string | null>(null);

  const flatAlbumIds = $derived(
    byArtist.flatMap(([, albums]) => albums.map((a) => a.id)),
  );

  function toggle(id: string, shift: boolean) {
    const next = new Set(checked);
    if (shift && lastToggled) {
      const a = flatAlbumIds.indexOf(lastToggled);
      const b = flatAlbumIds.indexOf(id);
      if (a >= 0 && b >= 0) {
        for (const x of flatAlbumIds.slice(Math.min(a, b), Math.max(a, b) + 1))
          next.add(x);
        checked = next;
        return;
      }
    }
    if (next.has(id)) next.delete(id);
    else next.add(id);
    lastToggled = id;
    checked = next;
  }

  let open = $state(new Set<string>());

  // A freshly scanned folder should show its albums, not a column of collapsed
  // artist names. Albums stay closed — expanding every tracklist would bury
  // the thing you're actually reviewing.
  let lastRoot = $state<string | null>(null);
  $effect(() => {
    // Re-expand when a filter narrows things down: a filtered tree of collapsed
    // artist rows hides the very results you searched for.
    const key = `${plan.source_root}|${filter}|${problemsOnly}`;
    if (key === lastRoot) return;
    lastRoot = key;
    open = new Set(byArtist.map(([artist]) => artist));
  });

  function toggleOpen(id: string) {
    const next = new Set(open);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    open = next;
  }

  function statusColor(a: Album): string {
    if (a.status === "needs_you") return "var(--magenta)";
    if (a.status === "contributable") return "var(--purple)";
    if (a.status === "already_there") return "var(--fg-faint)";
    return "var(--cyan)";
  }

  function statusMark(a: Album): string {
    if (a.status === "needs_you") return "!";
    if (a.status === "contributable") return "?";
    if (a.status === "already_there") return "\u2261";
    return "\u2713";
  }

  // Multi-disc albums get an extra tree level. Single-disc ones must not,
  // or every album gains a pointless "Disc 1" node.
  function discs(a: Album): Map<number, Track[]> {
    const map = new Map<number, Track[]>();
    for (const t of a.tracks) {
      const d = t.disc_no ?? 1;
      if (!map.has(d)) map.set(d, []);
      map.get(d)!.push(t);
    }
    return map;
  }

  function isMulti(a: Album): boolean {
    return discs(a).size > 1;
  }

  function pick(kind: "album" | "track", id: string) {
    selected = { kind, id };
  }
</script>

<div class="tree" role="tree" aria-label="Destination library">
  {#each byArtist as [artist, albums] (artist)}
    {@const missing = albums.some((a) => a.album_artist.source === "missing")}
    <div class="row artist" class:warn={missing}>
      <button
        class="twist"
        aria-label={open.has(artist) ? "Collapse" : "Expand"}
        onclick={() => toggleOpen(artist)}
        >{open.has(artist) ? "\u25be" : "\u25b8"}</button
      >
      <span class="name">{artist}</span>
      <span class="prov">{missing ? "no albumartist tag" : "albumartist"}</span>
    </div>

    {#if open.has(artist)}
      <div class="branch">
        {#each albums as album (album.id)}
          <div
            class="row album"
            class:dim={album.status === "already_there"}
            class:sel={selected?.kind === "album" && selected.id === album.id}
          >
            <button
              class="twist"
              aria-label={open.has(album.id) ? "Collapse" : "Expand"}
              onclick={() => toggleOpen(album.id)}
              >{open.has(album.id) ? "\u25be" : "\u25b8"}</button
            >
            <input
              type="checkbox"
              class="pick"
              checked={checked.has(album.id)}
              onclick={(e) => toggle(album.id, e.shiftKey)}
              aria-label="Select {album.title.value}"
            />
            <button class="name asrow" onclick={() => pick("album", album.id)}>
              {album.title.value || "Unknown Album"}{album.year
                ? ` (${album.year})`
                : ""}
            </button>
            <span class="mark" style="color: {statusColor(album)}"
              >{statusMark(album)}</span
            >
          </div>

          {#if open.has(album.id)}
            <div class="branch">
              {#if isMulti(album)}
                {#each [...discs(album).entries()] as [d, tracks] (d)}
                  <div class="row disc">
                    <span class="name">Disc {d}/</span>
                  </div>
                  <div class="branch">
                    {#each tracks as t (t.id)}
                      <button
                        class="row track asrow"
                        class:sel={selected?.kind === "track" &&
                          selected.id === t.id}
                        onclick={() => pick("track", t.id)}
                      >
                        <span class="num"
                          >{String(t.track_no ?? 0).padStart(2, "0")}</span
                        >
                        <span class="name">{t.title.value}</span>
                      </button>
                    {/each}
                  </div>
                {/each}
              {:else}
                {#each album.tracks as t (t.id)}
                  <button
                    class="row track asrow"
                    class:sel={selected?.kind === "track" &&
                      selected.id === t.id}
                    onclick={() => pick("track", t.id)}
                  >
                    <span class="num"
                      >{String(t.track_no ?? 0).padStart(2, "0")}</span
                    >
                    <span class="name">{t.title.value}</span>
                  </button>
                {/each}
              {/if}
            </div>
          {/if}
        {/each}
      </div>
    {/if}
  {/each}

  {#if byArtist.length === 0}
    <p class="empty">Nothing matches.</p>
  {/if}

  {#if plan.orphans.length && !filter && !problemsOnly}
    <div class="row artist warn">
      <span class="twist">!</span>
      <span class="name">{plan.orphans.length} files with nothing to go on</span
      >
    </div>
  {/if}
</div>

<style>
  .tree {
    font-family: var(--mono);
    font-size: 12px;
    line-height: 1.75;
    overflow-y: auto;
    height: 100%;
    padding: 8px 4px 24px 8px;
  }

  .row {
    display: flex;
    align-items: center;
    gap: 6px;
    white-space: nowrap;
    padding: 0 4px;
    border-radius: var(--r);
  }

  /* Buttons used as tree rows need their chrome stripped, but keeping them
     buttons is what makes the tree keyboard-navigable for free. */
  .asrow {
    background: none;
    border: none;
    padding: 0;
    font-family: inherit;
    font-size: inherit;
    color: inherit;
    text-align: left;
    cursor: pointer;
  }

  .asrow:hover {
    background: none;
    border: none;
    color: var(--cyan);
  }

  .row.track {
    width: 100%;
    color: var(--fg-dim);
  }

  .row.track:hover {
    background: var(--void-2);
  }

  .row.sel,
  .row.track.sel {
    background: var(--void-3);
    box-shadow: inset 2px 0 0 var(--cyan);
    color: var(--fg);
  }

  .artist {
    color: var(--fg);
    margin-top: 4px;
  }

  .artist.warn {
    color: var(--magenta);
  }

  .album {
    color: var(--fg-dim);
  }

  /* Already on the server: still listed, because "where did my album go" is a
     worse experience than a greyed row, but visually out of the way. */
  .album.dim {
    opacity: 0.45;
  }

  .disc {
    color: var(--fg-faint);
  }

  .twist {
    background: none;
    border: none;
    color: var(--fg-faint);
    padding: 0;
    width: 12px;
    font-size: 10px;
    cursor: pointer;
  }

  .twist:hover {
    background: none;
    border: none;
    color: var(--purple);
  }

  .empty {
    color: var(--fg-faint);
    font-family: var(--sans);
    font-size: 12px;
    padding: 12px 8px;
  }

  .pick {
    accent-color: var(--magenta);
    width: 12px;
    height: 12px;
    margin: 0;
    flex-shrink: 0;
    cursor: pointer;
  }

  .num {
    color: var(--fg-faint);
    min-width: 18px;
  }

  .name {
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .prov {
    color: var(--fg-faint);
    font-size: 10.5px;
  }

  .mark {
    font-size: 11px;
  }

  /* Vertical guides make depth readable without indentation alone doing the
     work, which matters once you're four levels into a multi-disc album. */
  .branch {
    margin-left: 6px;
    padding-left: 12px;
    border-left: 1px solid var(--line);
  }
</style>
