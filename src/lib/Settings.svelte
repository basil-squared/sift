<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import {
    bytes,
    COMPRESSION_MODES,
    type Compression,
    type Permissions,
    type RecentMove,
    type NameLanguage,
    type Preflight,
    type ServerConfig,
  } from "./types";

  let {
    cfg = $bindable(),
    extras = $bindable(),
    deleteSource = $bindable(),
    transliterate = $bindable(),
    skipDuplicates = $bindable(),
    compression = $bindable(),
    nameLanguage = $bindable(),
    encoderAvailable = true,
    onclose,
    onchange,
  }: {
    cfg: ServerConfig;
    extras: string[];
    deleteSource: boolean;
    transliterate: boolean;
    skipDuplicates: boolean;
    compression: Compression;
    nameLanguage: NameLanguage;
    encoderAvailable?: boolean;
    onclose: () => void;
    onchange: () => void;
  } = $props();

  let setupCode = $state<string | null>(null);
  let codeCopied = $state(false);
  let tsAuthKey = $state("");

  let moves = $state<RecentMove[] | null>(null);
  let undoingPath = $state<string | null>(null);

  // The undo logs were always written; nothing read them, so dismissing the
  // move summary made undo unreachable. This is the way back.
  async function loadMoves() {
    moves = await invoke<RecentMove[]>("recent_moves");
  }

  async function undoOne(path: string) {
    undoingPath = path;
    try {
      await invoke("undo_move", { logPath: path, cfg });
      await loadMoves();
    } finally {
      undoingPath = null;
    }
  }

  const lossySelected = $derived(
    COMPRESSION_MODES.find((m) => m.id === compression)?.lossy ?? false,
  );

  // Lets whoever set this up hand the whole configuration to someone else as
  // one line, instead of dictating four fields over text message.
  async function shareSetup() {
    setupCode = await invoke<string>("encode_setup_code", {
      cfg,
      authKey: tsAuthKey.trim() || null,
    });
    await navigator.clipboard.writeText(setupCode);
    codeCopied = true;
    setTimeout(() => (codeCopied = false), 1800);
  }

  let preflight = $state<Preflight | null>(null);
  let testing = $state(false);
  let error = $state<string | null>(null);
  let newExt = $state("");

  // Presets always show the octal they resolve to. A preset you can't read
  // is a preset you can't debug when Jellyfin shows an empty library.
  const PERMS: {
    id: Permissions;
    label: string;
    modes: string;
    danger?: boolean;
  }[] = [
    { id: "read_only", label: "Read-only for the server", modes: "755 / 644" },
    { id: "group_write", label: "Group can write", modes: "775 / 664" },
    {
      id: "world_write",
      label: "Anyone can write",
      modes: "777 \u00b7 anything on your LAN can delete this",
      danger: true,
    },
  ];

  async function test() {
    testing = true;
    error = null;
    try {
      preflight = await invoke<Preflight>("test_connection", { cfg });
    } catch (e) {
      error = String(e);
      preflight = null;
    } finally {
      testing = false;
    }
  }

  function addExt() {
    const e = newExt.trim().replace(/^\./, "").toLowerCase();
    if (e && !extras.includes(e)) extras = [...extras, e];
    newExt = "";
  }
</script>

<div class="drawer">
  <header>
    <h2>Settings</h2>
    <button onclick={onclose} aria-label="Close settings">×</button>
  </header>

  <section>
    <span class="lbl">server</span>
    <div class="split">
      <input type="text" bind:value={cfg.user} placeholder="user" />
      <input type="text" bind:value={cfg.host} placeholder="10.0.0.4" />
      <input type="number" bind:value={cfg.port} style="width: 62px" />
    </div>
    <!-- Empty means "look in the usual places"; binding null directly would
         put the literal string "null" in the field. -->
    <input
      type="text"
      value={cfg.key_path ?? ""}
      placeholder="~/.ssh/id_ed25519 (blank to autodetect)"
      onchange={(e) => (cfg.key_path = e.currentTarget.value.trim() || null)}
    />
    <div class="testrow">
      <button onclick={test} disabled={testing}
        >{testing ? "Checking…" : "Test connection"}</button
      >
      {#if error}<span class="bad">{error}</span>{/if}
    </div>
  </section>

  <!-- Preflight exists because the most common failure is a successful
       transfer that Jellyfin still can't read. Surface it before the move. -->
  {#if preflight}
    <section class="pre">
      <div>
        <span>free space</span><span>{bytes(preflight.free_bytes)}</span>
      </div>
      <div>
        <span>library root</span>
        <span class:bad={!preflight.library_root_writable}>
          {preflight.library_root_writable ? "writable" : "not writable"}
        </span>
      </div>
      <div>
        <span>media group</span>
        <span class:warn={!preflight.media_group}
          >{preflight.media_group ?? "not found"}</span
        >
      </div>
      {#if !preflight.root_is_setgid && !preflight.can_chown}
        <p class="note">
          Your user can't chown and the library root isn't setgid, so moved
          files will keep your group. Run <code
            >chmod g+s {cfg.library_root}</code
          > on the server once and new files inherit the right group automatically
          — no root needed after that.
        </p>
      {/if}
    </section>
  {/if}

  <section>
    <span class="lbl">library root</span>
    <input type="text" bind:value={cfg.library_root} />
  </section>

  <section>
    <span class="lbl">permissions after move</span>
    {#each PERMS as p}
      <label
        class="perm"
        class:danger={p.danger}
        class:on={cfg.permissions === p.id}
      >
        <input type="radio" bind:group={cfg.permissions} value={p.id} />
        <span>
          <span class="pl">{p.label}</span>
          <span class="pm">{p.modes}</span>
        </span>
      </label>
    {/each}
  </section>

  <section>
    <span class="lbl">bring along</span>
    <div class="chips">
      {#each extras as e}
        <button
          class="chip"
          onclick={() => (extras = extras.filter((x) => x !== e))}
        >
          .{e} ×
        </button>
      {/each}
      <input
        type="text"
        class="chipin"
        bind:value={newExt}
        placeholder="+ ext"
        onkeydown={(e) => e.key === "Enter" && addExt()}
      />
    </div>
  </section>

  <section>
    <span class="lbl">compression before upload</span>
    {#each COMPRESSION_MODES as m}
      <label
        class="perm"
        class:on={compression === m.id}
        class:danger={m.lossy}
      >
        <input type="radio" bind:group={compression} value={m.id} {onchange} />
        <span>
          <span class="pl">{m.label}</span>
          <span class="pm">{m.detail}</span>
        </span>
      </label>
    {/each}
    {#if !encoderAvailable && compression !== "none"}
      <p class="note">
        ffmpeg isn't installed, so nothing will be re-encoded and files will
        upload as-is. Install it or set this to Off.
      </p>
    {/if}
    <!-- The interlock. Lossy + delete-source destroys the only lossless copy,
         and no amount of undo brings it back, so the two can't both be on. -->
    {#if lossySelected && deleteSource}
      <p class="note danger">
        This would replace your lossless files with lossy copies and then delete
        the originals. Turn off "Delete source after verify" below, or pick a
        lossless mode.
      </p>
    {/if}
  </section>

  <section class="toggles">
    <label>
      <input type="checkbox" bind:checked={skipDuplicates} {onchange} />
      Skip files already on the server
    </label>
    <label class:blocked={lossySelected}>
      <input
        type="checkbox"
        bind:checked={deleteSource}
        disabled={lossySelected}
        {onchange}
      />
      Delete source after verify{lossySelected
        ? " (unavailable with lossy compression)"
        : ""}
    </label>
    <label
      ><input type="checkbox" bind:checked={transliterate} {onchange} /> Transliterate
      unicode to ASCII</label
    >
  </section>

  <section>
    <span class="lbl">name language for folders</span>
    <select bind:value={nameLanguage} {onchange}>
      <option value="asTagged">As tagged</option>
      <option value="romaji">Romaji</option>
      <option value="english">English</option>
      <option value="japanese">Japanese</option>
    </select>
    <p class="hint">
      Applied when you press "Check databases". Names come from VocaDB's curated
      translations, not transliteration — so 初音ミク becomes Hatsune Miku
      rather than a character-by-character guess. Albums with no translation on
      file are left alone.
    </p>
  </section>

  <section>
    <span class="lbl">recent moves</span>
    {#if moves === null}
      <button onclick={loadMoves} style="width:100%">Show recent moves</button>
    {:else if moves.length === 0}
      <p class="hint">No moves recorded yet.</p>
    {:else}
      <ul class="moves">
        {#each moves as m}
          <li>
            <span class="when">{m.when}</span>
            <span class="what">{m.files} files · {bytes(m.bytes)}</span>
            <button
              class="undo"
              onclick={() => undoOne(m.path)}
              disabled={undoingPath !== null}
            >
              {undoingPath === m.path ? "…" : "undo"}
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  </section>

  <section>
    <span class="lbl">share this setup</span>
    <input
      type="text"
      bind:value={tsAuthKey}
      placeholder="tskey-… (optional)"
      style="margin-bottom:6px"
    />
    <p class="hint" style="margin:0 0 8px">
      Paste a Tailscale auth key to include network setup. Make it single-use
      and untagged — tagged keys are for servers and would replace the identity
      on their device.
      <a
        href="https://login.tailscale.com/admin/settings/keys"
        target="_blank"
        rel="noreferrer">Generate one</a
      >
    </p>
    <button onclick={shareSetup} style="width:100%">
      {codeCopied ? "Copied to clipboard" : "Copy setup code for someone else"}
    </button>
    {#if setupCode}
      <div class="code">{setupCode}</div>
      <p class="hint" class:warn={tsAuthKey.trim().length > 0}>
        {#if tsAuthKey.trim()}
          This code contains a network key — treat it like a password. Send it
          privately, and use a single-use key so it stops working once they've
          joined.
        {:else}
          Send this to anyone else who should use Sift with this server. It
          contains no password — they'll still create their own key.
        {/if}
      </p>
    {/if}
  </section>
</div>

<style>
  .drawer {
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

  header button {
    border: none;
    color: var(--fg-dim);
    font-size: 16px;
    line-height: 1;
    padding: 2px 6px;
  }

  section {
    margin-bottom: 14px;
  }

  .lbl {
    display: block;
    font-size: 10.5px;
    color: var(--fg-faint);
    margin-bottom: 4px;
  }

  .split {
    display: flex;
    gap: 5px;
    margin-bottom: 5px;
  }

  .testrow {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-top: 6px;
  }

  .bad {
    color: var(--magenta);
    font-size: 11px;
  }

  .warn {
    color: var(--amber);
  }

  .pre {
    font-family: var(--mono);
    font-size: 11px;
    background: var(--void-2);
    border-radius: var(--r);
    padding: 8px 10px;
  }

  .pre div {
    display: flex;
    justify-content: space-between;
    color: var(--fg-dim);
  }

  .pre div span:first-child {
    color: var(--fg-faint);
  }

  .note.danger {
    color: var(--magenta);
  }

  .toggles label.blocked {
    opacity: 0.5;
  }

  .note {
    font-family: var(--sans);
    font-size: 11px;
    line-height: 1.55;
    color: var(--amber);
    margin: 8px 0 0;
  }

  .note code {
    font-family: var(--mono);
    color: var(--fg);
  }

  .perm {
    display: flex;
    gap: 8px;
    align-items: flex-start;
    padding: 7px 8px;
    border: 1px solid var(--line);
    border-radius: var(--r);
    margin-bottom: 5px;
    cursor: pointer;
  }

  .perm.on {
    border-color: var(--purple);
    background: var(--void-2);
  }

  /* The dangerous option is tinted always, not only when selected — you
     should have to read a consequence before picking it. */
  .perm.danger {
    border-color: var(--magenta-dim);
  }

  .perm.danger .pl,
  .perm.danger .pm {
    color: var(--magenta);
  }

  .pl {
    display: block;
    font-size: 12px;
  }

  .pm {
    display: block;
    font-family: var(--mono);
    font-size: 10.5px;
    color: var(--fg-faint);
  }

  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }

  .chip {
    font-family: var(--mono);
    font-size: 10.5px;
    padding: 2px 6px;
    border-color: var(--cyan-dim);
    color: var(--cyan);
  }

  .chipin {
    width: 62px;
    font-size: 10.5px;
    padding: 2px 6px;
  }

  .code {
    font-family: var(--mono);
    font-size: 10px;
    word-break: break-all;
    background: var(--void-0);
    border: 1px solid var(--purple-dim);
    border-radius: var(--r);
    padding: 8px;
    margin-top: 6px;
    user-select: all;
    line-height: 1.5;
  }

  select {
    width: 100%;
    font-family: var(--sans);
    font-size: 12px;
    color: var(--fg);
    background: var(--void-0);
    border: 1px solid var(--line);
    border-radius: var(--r);
    padding: 5px 7px;
  }

  .moves {
    list-style: none;
    padding: 0;
    margin: 0;
    font-family: var(--mono);
    font-size: 10.5px;
  }

  .moves li {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 3px 0;
    border-bottom: 1px solid var(--line);
  }

  .when {
    color: var(--fg-dim);
    white-space: nowrap;
  }

  .what {
    color: var(--fg-faint);
    flex: 1;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .undo {
    font-size: 10px;
    padding: 1px 6px;
    border-color: var(--magenta-dim);
    color: var(--magenta);
  }

  .hint a {
    color: var(--cyan);
  }

  .hint.warn {
    color: var(--amber);
  }

  .hint {
    font-size: 11px;
    color: var(--fg-faint);
    line-height: 1.5;
    margin: 6px 0 0;
  }

  .toggles label {
    display: flex;
    align-items: center;
    gap: 7px;
    font-size: 12px;
    color: var(--fg-dim);
    margin-bottom: 6px;
    cursor: pointer;
  }
</style>
