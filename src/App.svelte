<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { open } from "@tauri-apps/plugin-dialog";
  import Tree from "./lib/Tree.svelte";
  import Inspector from "./lib/Inspector.svelte";
  import Settings from "./lib/Settings.svelte";
  import ProgressView from "./lib/Progress.svelte";
  import Setup from "./lib/Setup.svelte";
  import BulkEdit from "./lib/BulkEdit.svelte";
  import DryRunPanel from "./lib/DryRun.svelte";
  import ReleaseSearch from "./lib/ReleaseSearch.svelte";
  import {
    bytes,
    type AppConfig,
    type Plan,
    type Progress,
    type DryRunReport,
    type NameLanguage,
    type RemoteIndex,
    type ServerConfig,
  } from "./lib/types";

  let plan = $state<Plan | null>(null);
  let selected = $state<{ kind: "album" | "track"; id: string } | null>(null);
  let showSettings = $state(false);
  let progress = $state<Progress | null>(null);
  let scanning = $state(false);
  let source = $state<string | null>(null);

  let cfg = $state<ServerConfig>({
    host: "10.0.0.4",
    port: 22,
    user: "void",
    key_path: null,
    library_root: "/mnt/media/music",
    permissions: "read_only",
  });

  let extras = $state(["cue", "log", "jpg", "jpeg", "png", "m3u"]);
  let deleteSource = $state(true);
  let transliterate = $state(false);
  let skipDuplicates = $state(true);
  let compression = $state<"none" | "flacReencode" | "opusHigh" | "opusSmall">(
    "flacReencode",
  );
  let encoderAvailable = $state(true);

  let checked = $state(new Set<string>());
  let bulkBusy = $state(false);
  let filter = $state("");
  let problemsOnly = $state(false);
  let lyricsBusy = $state(false);
  let lyricsResult = $state<string | null>(null);
  let lyricsProgress = $state<string | null>(null);

  let verifyBusy = $state(false);
  let verifyResult = $state<string | null>(null);
  let verifyProgress = $state<string | null>(null);
  let nameLanguage = $state<NameLanguage>("asTagged");

  let dryReport = $state<DryRunReport | null>(null);
  let dryBusy = $state(false);
  let searchingAlbum = $state<string | null>(null);

  const searchTarget = $derived(
    plan && searchingAlbum
      ? (plan.albums.find((a) => a.id === searchingAlbum) ?? null)
      : null,
  );

  async function applyRelease(fields: {
    musicbrainzId?: string;
    title?: string;
    artist?: string;
    year?: number;
  }) {
    if (!searchingAlbum) return;
    try {
      plan = await invoke<Plan>("apply_release", {
        albumId: searchingAlbum,
        ...fields,
        settings: settings(),
      });
      // The id is derived from the destination path, so a rename invalidates
      // it — close rather than leave the panel pointing at nothing.
      searchingAlbum = null;
      selected = null;
    } catch (e) {
      error = String(e);
    }
  }

  // MusicBrainz allows one request per second, so this is minutes for a large
  // batch. Progress events keep it from looking frozen.
  async function verifyMetadata() {
    verifyBusy = true;
    verifyResult = null;
    const un = await listen<{ done: number; total: number; album: string }>(
      "sift://verify",
      (e) => {
        verifyProgress = `${e.payload.done}/${e.payload.total} · ${e.payload.album}`;
      },
    );
    try {
      const r = await invoke<{
        checked: number;
        found: number;
        notFound: number;
        editionMismatch: number;
        renamed: number;
      }>("verify_metadata", { nameLanguage, settings: settings() });
      const parts = [`${r.found} confirmed`];
      if (r.notFound) parts.push(`${r.notFound} not in MusicBrainz`);
      if (r.editionMismatch)
        parts.push(`${r.editionMismatch} edition mismatch`);
      if (r.renamed) parts.push(`${r.renamed} renamed`);
      verifyResult = parts.join(" · ");
      plan = await invoke<Plan>("apply_bulk_edit", {
        albumIds: [],
        settings: settings(),
      });
    } catch (e) {
      error = String(e);
    } finally {
      un();
      verifyProgress = null;
      verifyBusy = false;
    }
  }

  async function runDryRun() {
    dryBusy = true;
    error = null;
    try {
      dryReport = await invoke<DryRunReport>("dry_run", { cfg, compression });
    } catch (e) {
      error = String(e);
    } finally {
      dryBusy = false;
    }
  }

  async function fetchLyrics() {
    lyricsBusy = true;
    lyricsResult = null;
    const un = await listen<{ done: number; total: number; found: number }>(
      "sift://lyrics",
      (e) => {
        lyricsProgress = `${e.payload.done}/${e.payload.total} · ${e.payload.found} found`;
      },
    );
    try {
      const r = await invoke<{ found: number; missing: number }>(
        "fetch_lyrics",
      );
      lyricsResult =
        r.found === 0
          ? "no lyrics found"
          : `${r.found} lyrics · ${r.missing} not found`;
    } catch (e) {
      error = String(e);
    } finally {
      un();
      lyricsProgress = null;
      lyricsBusy = false;
    }
  }

  const checkedAlbums = $derived(
    plan ? plan.albums.filter((a) => checked.has(a.id)) : [],
  );

  async function applyBulk(fields: {
    albumArtist?: string;
    title?: string;
    year?: number;
  }) {
    bulkBusy = true;
    try {
      plan = await invoke<Plan>("apply_bulk_edit", {
        albumIds: [...checked],
        ...fields,
        settings: settings(),
      });
      // Ids are derived from the destination path, so editing an artist name
      // changes them. Clearing avoids a selection that points at nothing.
      checked = new Set();
    } catch (e) {
      error = String(e);
    } finally {
      bulkBusy = false;
    }
  }

  // null while we're still reading config — showing the wizard before we know
  // whether setup already happened would make it flash on every launch.
  let setupComplete = $state<boolean | null>(null);
  let remoteIndex = $state<RemoteIndex>({ files: {}, ledger: {} });
  let indexing = $state(false);

  $effect(() => {
    if (setupComplete !== null) return;
    invoke<AppConfig | null>("load_config").then((saved) => {
      if (saved) {
        cfg = saved.server;
        extras = saved.extras;
        deleteSource = saved.deleteSource;
        transliterate = saved.transliterate;
        skipDuplicates = saved.skipDuplicates;
        compression = saved.compression ?? "flacReencode";
        nameLanguage = saved.nameLanguage ?? "asTagged";
        setupComplete = saved.setupComplete;
        if (saved.setupComplete) refreshIndex();
        invoke<boolean>("encoder_available").then(
          (ok) => (encoderAvailable = ok),
        );
      } else {
        setupComplete = false;
      }
    });
  });

  function persist() {
    invoke("save_config", {
      config: {
        server: cfg,
        extras,
        deleteSource,
        transliterate,
        skipDuplicates,
        compression,
        nameLanguage,
        setupComplete: setupComplete === true,
      },
    });
  }

  // Indexing on connect is what makes a repeat run a no-op. It's one `find`
  // over the library — cheap enough to do every launch, and stale data here
  // would mean re-uploading things that are already there.
  async function refreshIndex() {
    indexing = true;
    try {
      remoteIndex = await invoke<RemoteIndex>("index_library", { cfg });
    } catch (e) {
      // Not fatal: without an index everything simply looks new.
      error = `Couldn't read the server's library, so nothing will be skipped. ${e}`;
    } finally {
      indexing = false;
    }
  }

  function finishSetup(server: ServerConfig) {
    cfg = server;
    setupComplete = true;
    persist();
    refreshIndex();
  }

  const counts = $derived.by(() => {
    if (!plan) return { ready: 0, needs: 0, contrib: 0, already: 0 };
    return {
      ready: plan.albums.filter((a) => a.status === "ready").length,
      needs: plan.albums.filter((a) => a.status === "needs_you").length,
      contrib: plan.albums.filter((a) => a.status === "contributable").length,
      already: plan.albums.filter((a) => a.status === "already_there").length,
    };
  });

  const movable = $derived(
    plan
      ? plan.albums.filter(
          (a) => a.status !== "needs_you" && a.status !== "already_there",
        ).length
      : 0,
  );

  // Only what will actually be sent, so the footer doesn't promise to move
  // three gigabytes when most of it is already on the server.
  const totalBytes = $derived(
    plan
      ? plan.albums
          .filter((a) => a.status !== "already_there")
          .reduce(
            (n, a) =>
              n +
              a.tracks
                .filter((t) => !t.already_present)
                .reduce((m, t) => m + t.size_bytes, 0),
            0,
          )
      : 0,
  );

  // Destination-shaping options, shared by scan and edit. The Rust side
  // flattens these into ScanRequest, so the key names have to match exactly.
  function settings() {
    return {
      libraryRoot: cfg.library_root,
      transliterate,
      targetFs: "posix",
      extrasWhitelist: extras,
      remoteIndex,
      skipDuplicates,
      compression,
    };
  }

  let error = $state<string | null>(null);

  async function pickFolder() {
    const dir = await open({ directory: true, multiple: false });
    if (typeof dir !== "string") return;
    source = dir;
    scanning = true;
    error = null;
    try {
      plan = await invoke<Plan>("scan_directory", {
        req: { source: dir, ...settings() },
      });
      selected = null;
    } catch (e) {
      error = String(e);
    } finally {
      scanning = false;
    }
  }

  async function handleEdit(
    albumId: string,
    field: "albumArtist" | "title",
    value: string,
  ) {
    plan = await invoke<Plan>("apply_edit", {
      edit: { albumId, [field]: value },
      settings: settings(),
    });
  }

  async function startMove() {
    progress = { phase: "connecting" };
    // Progress arrives as events rather than a return value so the phase list
    // can update live during a transfer that may run for minutes.
    const unlisten = await listen<Progress>("sift://progress", (e) => {
      progress = e.payload;
    });
    try {
      await invoke("start_move", {
        cfg,
        deleteSource,
        compression,
        chownGroup: null,
      });
    } finally {
      unlisten();
      cancelling = false;
    }
  }

  let cancelling = $state(false);

  async function cancelMove() {
    cancelling = true;
    await invoke("cancel_move");
  }

  let undoing = $state(false);
  let undoResult = $state<string | null>(null);

  // Clear the finished move so another folder can be loaded without relaunching.
  // The index is refreshed first: files just landed on the server, and a stale
  // index would offer to send them all over again.
  async function dismissProgress() {
    progress = null;
    undoResult = null;
    error = null;
    plan = null;
    selected = null;
    source = null;
    await refreshIndex();
  }

  async function undoMove() {
    if (progress?.phase !== "done") return;
    undoing = true;
    undoResult = null;
    try {
      const r = await invoke<{
        restored: number;
        removed: number;
        skipped: number;
        errors: string[];
      }>("undo_move", { logPath: progress.undo_log, cfg });

      // Report what happened rather than silently clearing the screen. "0
      // restored, 12 removed" is a meaningfully different outcome from
      // "12 restored" and the operator should see which they got.
      const parts = [
        `${r.restored} restored`,
        `${r.removed} removed from server`,
      ];
      if (r.skipped) parts.push(`${r.skipped} already local`);
      if (r.errors.length) parts.push(`${r.errors.length} errors`);
      undoResult = parts.join(" · ");
      error = r.errors.length ? r.errors.slice(0, 3).join("; ") : null;
    } catch (e) {
      error = String(e);
    } finally {
      undoing = false;
    }
  }
</script>

{#if setupComplete === null}
  <main><div class="blank"><p class="quiet">Loading…</p></div></main>
{:else if !setupComplete}
  <Setup onfinish={finishSetup} />
{:else}
  <main>
    <header>
      <div class="path">
        {#if source}
          <span class="src">{source}</span>
          <span class="arrow">→</span>
          <span class="dst">{cfg.user}@{cfg.host}:{cfg.library_root}</span>
        {:else}
          <span class="src">No folder loaded</span>
        {/if}
      </div>

      <div class="right">
        {#if plan}
          <span class="pill ok">{counts.ready} ok</span>
          <span class="pill needs">{counts.needs} needs you</span>
          <span class="pill contrib">{counts.contrib} not on mb</span>
          {#if counts.already}
            <span class="pill already">{counts.already} already there</span>
          {/if}
        {/if}
        {#if error}<span class="err">{error}</span>{/if}
        <button onclick={pickFolder} disabled={scanning}>
          {scanning ? "Reading tags…" : "Open folder"}
        </button>
      </div>
    </header>

    <div class="body">
      {#if plan}
        <div class="treewrap">
          <div class="filterbar">
            <input
              type="text"
              bind:value={filter}
              placeholder="Filter artists, albums, tracks"
              aria-label="Filter"
            />
            <label class="only">
              <input type="checkbox" bind:checked={problemsOnly} />
              Only problems
            </label>
            {#if filter}
              <button
                class="clearf"
                onclick={() => (filter = "")}
                aria-label="Clear filter">×</button
              >
            {/if}
          </div>
          <div class="treescroll">
            <Tree {plan} bind:selected bind:checked {filter} {problemsOnly} />
          </div>
        </div>
        {#if searchTarget}
          <ReleaseSearch
            album={searchTarget}
            onpick={applyRelease}
            onclose={() => (searchingAlbum = null)}
          />
        {:else if dryReport}
          <DryRunPanel
            report={dryReport}
            onclose={() => (dryReport = null)}
            onproceed={() => {
              dryReport = null;
              startMove();
            }}
          />
        {:else if showSettings}
          <Settings
            bind:cfg
            bind:extras
            bind:deleteSource
            bind:transliterate
            bind:skipDuplicates
            bind:compression
            bind:nameLanguage
            {encoderAvailable}
            onclose={() => (showSettings = false)}
            onchange={persist}
          />
        {:else}
          <Inspector
            {plan}
            {selected}
            onedit={handleEdit}
            onsearch={(id) => (searchingAlbum = id)}
          />
        {/if}
      {:else}
        <div class="blank">
          <h1>Point it at a folder.</h1>
          <p>
            Sift reads the tags that are already there, shows you the library it
            would build, and lets you fix anything it got wrong before a single
            byte moves.
          </p>
          <button class="go" onclick={pickFolder}>Open folder</button>
        </div>
      {/if}
    </div>

    {#if checkedAlbums.length && !progress}
      <BulkEdit
        albums={checkedAlbums}
        busy={bulkBusy}
        onapply={applyBulk}
        onclear={() => (checked = new Set())}
      />
    {/if}

    {#if progress}
      <ProgressView
        {progress}
        onundo={undoMove}
        ondismiss={dismissProgress}
        oncancel={cancelMove}
        {undoing}
        {undoResult}
        {cancelling}
      />
    {:else if plan}
      <footer>
        <div class="fl">
          <!-- Settings is a setup-once thing. It gets a dim corner, not header
             weight, which belongs to the source→destination path. -->
          <button
            class="gear"
            onclick={() => (showSettings = !showSettings)}
            aria-label="Settings"
          >
            ⚙
          </button>
          <span class="summary">
            {movable} to send · {bytes(totalBytes)}{counts.already
              ? ` · ${counts.already} skipped`
              : ""} · {deleteSource ? "move" : "copy"}{indexing
              ? " · indexing server…"
              : ""}
          </span>
        </div>
        <div class="fr">
          {#if verifyProgress || lyricsProgress}
            <span class="summary">{verifyProgress ?? lyricsProgress}</span>
          {:else if verifyResult || lyricsResult}
            <span class="summary">{verifyResult ?? lyricsResult}</span>
          {/if}
          <button
            onclick={verifyMetadata}
            disabled={verifyBusy || !plan.albums.length}
          >
            {verifyBusy ? "Checking…" : "Check databases"}
          </button>
          <button onclick={fetchLyrics} disabled={lyricsBusy || !movable}>
            {lyricsBusy ? "Fetching…" : "Get lyrics"}
          </button>
          <button onclick={runDryRun} disabled={dryBusy || !movable}>
            {dryBusy ? "Checking…" : "Dry run"}
          </button>
          <button class="go" onclick={startMove}>Move {movable} ready</button>
        </div>
      </footer>
    {/if}
  </main>
{/if}

<style>
  main {
    display: flex;
    flex-direction: column;
    height: 100%;
  }

  header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
    padding: 8px 12px;
    border-bottom: 1px solid var(--line);
    background: var(--void-1);
  }

  .path {
    font-family: var(--mono);
    font-size: 11px;
    color: var(--fg-dim);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .src {
    color: var(--fg-faint);
  }

  .arrow {
    color: var(--purple);
    margin: 0 6px;
  }

  .dst {
    color: var(--cyan);
  }

  .right {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .pill {
    font-family: var(--mono);
    font-size: 10.5px;
    padding: 2px 7px;
    border-radius: var(--r);
    border: 1px solid;
  }

  .err {
    font-size: 11px;
    color: var(--magenta);
    max-width: 320px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .pill.ok {
    color: var(--cyan);
    border-color: var(--cyan-dim);
  }

  .pill.needs {
    color: var(--magenta);
    border-color: var(--magenta-dim);
  }

  .pill.contrib {
    color: var(--purple);
    border-color: var(--purple-dim);
  }

  .pill.already {
    color: var(--fg-faint);
    border-color: var(--line);
  }

  .quiet {
    color: var(--fg-faint);
    font-size: 12.5px;
  }

  .body {
    display: flex;
    flex: 1;
    min-height: 0;
  }

  .treewrap {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }

  .treescroll {
    flex: 1;
    min-height: 0;
  }

  .filterbar {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 8px;
    border-bottom: 1px solid var(--line);
  }

  .filterbar input[type="text"] {
    flex: 1;
    font-size: 11.5px;
    padding: 4px 7px;
  }

  .only {
    display: flex;
    align-items: center;
    gap: 5px;
    font-size: 11px;
    color: var(--fg-dim);
    white-space: nowrap;
    cursor: pointer;
  }

  .clearf {
    border: none;
    color: var(--fg-faint);
    padding: 0 5px;
    font-size: 14px;
  }

  .blank {
    margin: auto;
    max-width: 380px;
    text-align: center;
    padding: 24px;
  }

  .blank h1 {
    font-size: 18px;
    font-weight: 500;
    margin: 0 0 8px;
  }

  .blank p {
    font-size: 12.5px;
    line-height: 1.65;
    color: var(--fg-dim);
    margin: 0 0 16px;
  }

  footer {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 8px 12px;
    border-top: 1px solid var(--line);
    background: var(--void-1);
  }

  .fl,
  .fr {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .gear {
    border: none;
    color: var(--fg-faint);
    padding: 2px 6px;
    font-size: 14px;
  }

  .gear:hover {
    background: none;
    color: var(--purple);
  }

  .summary {
    font-family: var(--mono);
    font-size: 10.5px;
    color: var(--fg-faint);
  }
</style>
