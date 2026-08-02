<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import type { Album } from "./types";

  let {
    album,
    onpick,
    onclose,
  }: {
    album: Album;
    onpick: (c: {
      musicbrainzId?: string;
      title?: string;
      artist?: string;
      year?: number;
    }) => void;
    onclose: () => void;
  } = $props();

  interface Candidate {
    source: string;
    id: string;
    title: string;
    artist: string;
    year: number | null;
    trackCount: number | null;
    score: number;
    romaji: string | null;
    english: string | null;
    japanese: string | null;
  }

  // Prefilled from the album so the common case is one keypress, not typing
  // the whole thing out again. Deliberately a snapshot, not a derived value:
  // these are editable, and re-deriving would wipe what was typed the moment
  // anything upstream changed.
  // svelte-ignore state_referenced_locally
  let query = $state(album.title.value);
  // svelte-ignore state_referenced_locally
  let artist = $state(album.album_artist.value);
  let results = $state<Candidate[] | null>(null);
  let busy = $state(false);
  let error = $state<string | null>(null);

  async function search() {
    busy = true;
    error = null;
    try {
      results = await invoke<Candidate[]>("search_releases", {
        query,
        artist: artist.trim() || null,
      });
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  // Track count is the strongest signal that a candidate is the same edition
  // rather than merely the same album.
  function countHint(c: Candidate): string {
    if (c.trackCount === null) return "";
    return c.trackCount === album.tracks.length
      ? `${c.trackCount} tracks ✓`
      : `${c.trackCount} tracks ≠ your ${album.tracks.length}`;
  }

  function choose(c: Candidate, nameOverride?: string) {
    onpick({
      musicbrainzId: c.source === "MusicBrainz" ? c.id : undefined,
      title: nameOverride ?? undefined,
      year: c.year ?? undefined,
    });
  }
</script>

<div class="panel">
  <header>
    <h2>Find this release</h2>
    <button class="x" onclick={onclose} aria-label="Close">×</button>
  </header>

  <label
    ><span>album</span><input
      type="text"
      bind:value={query}
      onkeydown={(e) => e.key === "Enter" && search()}
    /></label
  >
  <label
    ><span>artist</span><input
      type="text"
      bind:value={artist}
      onkeydown={(e) => e.key === "Enter" && search()}
    /></label
  >

  <button class="go search" onclick={search} disabled={busy || !query.trim()}>
    {busy ? "Searching…" : "Search"}
  </button>

  {#if error}<p class="bad">{error}</p>{/if}

  {#if results !== null}
    {#if results.length === 0}
      <p class="none">
        Nothing found. Try a shorter query, or the original-language title —
        databases often file releases under the name printed on the disc.
      </p>
    {:else}
      <ul>
        {#each results as c}
          <li>
            <div class="head">
              <span class="src" class:mb={c.source === "MusicBrainz"}
                >{c.source}</span
              >
              {#if c.trackCount !== null}
                <span
                  class="count"
                  class:ok={c.trackCount === album.tracks.length}
                >
                  {countHint(c)}
                </span>
              {/if}
            </div>
            <div class="title">{c.title}</div>
            <div class="sub">{c.artist}{c.year ? ` · ${c.year}` : ""}</div>

            <div class="acts">
              <button onclick={() => choose(c)}>Use this</button>
              <!-- Alternate names come from VocaDB's curated fields, so
                   picking one here is choosing a translation, not generating
                   a transliteration. -->
              {#if c.romaji && c.romaji !== c.title}
                <button class="alt" onclick={() => choose(c, c.romaji!)}>
                  as “{c.romaji}”
                </button>
              {/if}
              {#if c.english && c.english !== c.title && c.english !== c.romaji}
                <button class="alt" onclick={() => choose(c, c.english!)}>
                  as “{c.english}”
                </button>
              {/if}
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  {/if}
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

  label {
    display: block;
    margin-bottom: 8px;
  }

  label span {
    display: block;
    font-size: 10.5px;
    color: var(--fg-faint);
    margin-bottom: 3px;
  }

  .search {
    width: 100%;
    margin-bottom: 12px;
  }

  .bad {
    color: var(--magenta);
    font-size: 11.5px;
  }

  .none {
    font-size: 11.5px;
    line-height: 1.55;
    color: var(--fg-faint);
  }

  ul {
    list-style: none;
    padding: 0;
    margin: 0;
  }

  li {
    border: 1px solid var(--line);
    border-radius: var(--r);
    padding: 8px;
    margin-bottom: 6px;
  }

  li:hover {
    border-color: var(--purple-dim);
  }

  .head {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    gap: 6px;
    margin-bottom: 4px;
  }

  .src {
    font-family: var(--mono);
    font-size: 9.5px;
    color: var(--purple);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }

  .src.mb {
    color: var(--cyan);
  }

  .count {
    font-family: var(--mono);
    font-size: 9.5px;
    color: var(--fg-faint);
  }

  .count.ok {
    color: var(--cyan);
  }

  .title {
    font-size: 12.5px;
    line-height: 1.3;
  }

  .sub {
    font-size: 11px;
    color: var(--fg-dim);
    margin-bottom: 6px;
  }

  .acts {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }

  .acts button {
    font-size: 10.5px;
    padding: 3px 7px;
  }

  .alt {
    border-color: var(--purple-dim);
    color: var(--purple);
  }
</style>
