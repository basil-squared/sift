<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { openPath } from "@tauri-apps/plugin-opener";
  import { convertFileSrc } from "@tauri-apps/api/core";
  import {
    bytes,
    duration,
    issueText,
    SOURCE_LABEL,
    type Album,
    type Plan,
    type Track,
  } from "./types";

  let {
    plan,
    selected,
    onedit,
    onsearch,
  }: {
    plan: Plan;
    selected: { kind: "album" | "track"; id: string } | null;
    onedit: (
      albumId: string,
      field: "albumArtist" | "title",
      value: string,
    ) => void;
    onsearch: (albumId: string) => void;
  } = $props();

  // `selected` is a rune-backed getter, so TS narrowing on it doesn't survive
  // into the callbacks below. Bind it to a local first.
  const album = $derived.by((): Album | null => {
    const s = selected;
    if (!s) return null;
    if (s.kind === "album")
      return plan.albums.find((a) => a.id === s.id) ?? null;
    return plan.albums.find((a) => a.tracks.some((t) => t.id === s.id)) ?? null;
  });

  const track = $derived.by((): Track | null => {
    const s = selected;
    if (s?.kind !== "track" || !album) return null;
    return album.tracks.find((t) => t.id === s.id) ?? null;
  });

  const runtime = $derived(
    album ? album.tracks.reduce((n, t) => n + (t.duration_secs ?? 0), 0) : 0,
  );

  let seeding = $state(false);

  // Streamed via the asset protocol rather than base64 over IPC — a 40MB
  // remux would be a 55MB string otherwise. Preview is the fastest way to
  // identify a file whose tags are useless.
  const previewSrc = $derived(track ? convertFileSrc(track.source_path) : null);

  let art = $state<{ mime: string; data: string; origin: string } | null>(null);
  let artFor = $state<string | null>(null);

  // Keyed on album id so switching tracks within an album doesn't refetch, but
  // switching albums does. Art can be half a megabyte; reloading it on every
  // arrow-key press through a tracklist would be needlessly slow.
  $effect(() => {
    const id = album?.id ?? null;
    if (id === artFor) return;
    artFor = id;
    art = null;
    if (!id) return;
    invoke<{ mime: string; data: string; origin: string } | null>("album_art", {
      albumId: id,
    })
      .then((a) => {
        // Guard against a slow response landing after the user moved on.
        if (artFor === id) art = a;
      })
      .catch(() => {});
  });

  // The Add Release form only accepts POSTed data, so this opens a generated
  // local page that submits itself — the same trick Picard uses.
  async function seedMusicBrainz() {
    if (!album) return;
    seeding = true;
    try {
      const page = await invoke<string>("musicbrainz_seed_page", {
        albumId: album.id,
      });
      await openPath(page);
    } finally {
      seeding = false;
    }
  }

  function issueColor(kind: string): string {
    if (kind === "not_in_music_brainz") return "var(--purple)";
    if (kind === "no_cover_art" || kind === "mixed_formats")
      return "var(--fg-faint)";
    return "var(--magenta)";
  }
</script>

<aside class="panel">
  {#if !album}
    <div class="empty">
      <p>Pick an album or a track.</p>
      <p class="hint">
        Everything shown here is read from tags — nothing is written back.
      </p>
    </div>
  {:else}
    <div class="art" class:none={!art}>
      {#if art}
        <img
          src="data:{art.mime};base64,{art.data}"
          alt="Cover art for {album.title.value}"
        />
        <span class="artsrc">{art.origin}</span>
      {:else}
        <span class="artnone">no cover</span>
      {/if}
    </div>

    <h2>{track ? track.title.value : album.title.value || "Unknown Album"}</h2>
    <p class="sub">{album.album_artist.value || "Unknown Artist"}</p>

    <dl>
      {#if track}
        <div>
          <dt>track</dt>
          <dd>
            {track.track_no ?? "—"} / {album.tracks.length}{track.disc_no &&
            track.disc_no > 1
              ? ` \u00b7 disc ${track.disc_no}`
              : ""}
          </dd>
        </div>
        <div>
          <dt>length</dt>
          <dd>{duration(track.duration_secs)}</dd>
        </div>
        <div>
          <dt>format</dt>
          <dd>
            {track.codec}{track.bitrate_kbps
              ? ` \u00b7 ${track.bitrate_kbps} kbps`
              : ""}
          </dd>
        </div>
        <div>
          <dt>size</dt>
          <dd>{bytes(track.size_bytes)}</dd>
        </div>
        {#if track.artist && track.artist !== album.album_artist.value}
          <div>
            <dt>artist</dt>
            <dd>{track.artist}</dd>
          </div>
        {/if}
      {:else}
        <div>
          <dt>tracks</dt>
          <dd>{album.tracks.length}</dd>
        </div>
        <div>
          <dt>runtime</dt>
          <dd>{duration(runtime)}</dd>
        </div>
        <div>
          <dt>year</dt>
          <dd>{album.year ?? "—"}</dd>
        </div>
        <div>
          <dt>size</dt>
          <dd>{bytes(album.total_bytes)}</dd>
        </div>
        {#if album.extras.length}
          <div>
            <dt>extras</dt>
            <dd>{album.extras.length} files</dd>
          </div>
        {/if}
      {/if}
    </dl>

    <!-- Provenance is editable in place. Fixing a field here is the whole
         correction workflow; there is no separate edit mode. -->
    <div class="fields">
      <label>
        <span class="lbl"
          >album artist <em>{SOURCE_LABEL[album.album_artist.source]}</em></span
        >
        <input
          type="text"
          value={album.album_artist.value}
          placeholder="Who the library should file this under"
          onchange={(e) =>
            onedit(album.id, "albumArtist", e.currentTarget.value)}
        />
      </label>
      <label>
        <span class="lbl"
          >album <em>{SOURCE_LABEL[album.title.source]}</em></span
        >
        <input
          type="text"
          value={album.title.value}
          placeholder="Album name"
          onchange={(e) => onedit(album.id, "title", e.currentTarget.value)}
        />
      </label>
    </div>

    <!-- Always available, not just on a failed match: the automatic pass only
         accepts a candidate when the track count agrees, so overriding it is a
         normal action rather than an error path. -->
    <button class="findbtn" onclick={() => onsearch(album.id)}>
      {album.musicbrainz_album_id ? "Change release…" : "Find release…"}
    </button>

    {#each album.issues as issue}
      <div class="issue" style="--ic: {issueColor(issue.kind)}">
        <p>{issueText(issue)}</p>
        {#if issue.kind === "not_in_music_brainz"}
          <button onclick={seedMusicBrainz} disabled={seeding}>
            {seeding ? "Opening…" : "Add it to MusicBrainz"}
          </button>
        {/if}
      </div>
    {/each}

    {#if previewSrc}
      <div class="preview">
        <span class="lbl">preview</span>
        <!-- svelte-ignore a11y_media_has_caption -->
        <audio controls preload="none" src={previewSrc}></audio>
      </div>
    {/if}

    <div class="dest">
      <span class="lbl">destination</span>
      <code>{track?.dest_rel ?? album.dest_rel}</code>
    </div>
  {/if}
</aside>

<style>
  .panel {
    width: 268px;
    flex: 0 0 268px;
    border-left: 1px solid var(--line);
    background: var(--void-1);
    padding: 12px;
    overflow-y: auto;
    height: 100%;
  }

  .empty {
    color: var(--fg-faint);
    font-size: 12px;
    margin-top: 40%;
    text-align: center;
  }

  .hint {
    font-size: 11px;
    line-height: 1.6;
  }

  /* Square art slot reserved even when empty — a panel that changes height
     on selection makes the eye chase it. */
  .art {
    position: relative;
    aspect-ratio: 1;
    width: 100%;
    background: var(--void-2);
    border: 1px solid var(--line);
    border-radius: var(--r);
    display: grid;
    place-items: center;
    margin-bottom: 10px;
    font-family: var(--mono);
    font-size: 11px;
    overflow: hidden;
  }

  .art img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }

  /* Provenance for the art, same as every other field in this panel — you
     should be able to tell embedded art from a sidecar at a glance. */
  .artsrc {
    position: absolute;
    bottom: 0;
    left: 0;
    right: 0;
    background: linear-gradient(transparent, rgba(7, 6, 11, 0.9));
    color: var(--fg-dim);
    font-size: 10px;
    padding: 12px 6px 3px;
    text-align: right;
  }

  .art.none {
    border-style: dashed;
  }

  .artnone {
    color: var(--fg-faint);
  }

  h2 {
    font-size: 13px;
    font-weight: 500;
    margin: 0;
    line-height: 1.35;
  }

  .sub {
    font-size: 12px;
    color: var(--fg-dim);
    margin: 2px 0 10px;
  }

  dl {
    margin: 0 0 12px;
    font-family: var(--mono);
    font-size: 11px;
  }

  dl div {
    display: flex;
    justify-content: space-between;
    padding: 1px 0;
  }

  dt {
    color: var(--fg-faint);
  }

  dd {
    margin: 0;
    color: var(--fg-dim);
  }

  .fields label {
    display: block;
    margin-bottom: 8px;
  }

  .lbl {
    display: block;
    font-size: 10.5px;
    color: var(--fg-faint);
    margin-bottom: 3px;
  }

  .lbl em {
    font-style: normal;
    color: var(--purple);
  }

  .findbtn {
    width: 100%;
    font-size: 11.5px;
    margin-bottom: 8px;
  }

  .issue {
    border-left: 2px solid var(--ic);
    background: var(--void-2);
    padding: 8px 10px;
    margin-bottom: 8px;
    border-radius: 0;
  }

  .issue p {
    margin: 0 0 6px;
    font-size: 11.5px;
    line-height: 1.5;
    color: var(--ic);
  }

  .issue button {
    font-size: 11px;
    padding: 3px 8px;
  }

  .preview {
    margin-bottom: 10px;
  }

  .preview audio {
    width: 100%;
    height: 30px;
    filter: invert(1) hue-rotate(180deg) saturate(0.7);
    opacity: 0.85;
  }

  .dest {
    border-top: 1px solid var(--line);
    padding-top: 8px;
    margin-top: 4px;
  }

  code {
    font-family: var(--mono);
    font-size: 10.5px;
    color: var(--fg-dim);
    word-break: break-all;
    line-height: 1.5;
  }
</style>
