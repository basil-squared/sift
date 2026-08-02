<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { openUrl } from "@tauri-apps/plugin-opener";
  import {
    bytes,
    type Preflight,
    type ServerConfig,
    type TailscaleStatus,
  } from "./types";

  let { onfinish }: { onfinish: (cfg: ServerConfig) => void } = $props();

  // Four steps, and the user is told which one they're on. A wizard that
  // doesn't show its length feels endless.
  let step = $state(0);
  let tsKey = $state<string | null>(null);

  // The network step only appears when the setup code carries a Tailscale key.
  // Someone on the same LAN doesn't need it and shouldn't be shown it.
  const STEPS = $derived(
    tsKey
      ? ["Welcome", "Setup code", "Network", "Your key", "Test"]
      : ["Welcome", "Setup code", "Your key", "Test"],
  );
  const KEY_STEP = $derived(tsKey ? 3 : 2);
  const TEST_STEP = $derived(tsKey ? 4 : 3);

  let code = $state("");
  let cfg = $state<ServerConfig | null>(null);
  let manual = $state(false);

  let ts = $state<TailscaleStatus | null>(null);
  let tsBusy = $state<string | null>(null);

  async function checkTailscale() {
    ts = await invoke<TailscaleStatus>("tailscale_status");
  }

  async function installTailscale() {
    tsBusy = "Downloading Tailscale…";
    error = null;
    try {
      const r = await invoke<{ installed: boolean; openUrl: string | null }>(
        "tailscale_install",
      );
      if (r.openUrl) {
        await openUrl(r.openUrl);
        error =
          "Finish installing Tailscale in the window that opened, then click Check again.";
      }
      await checkTailscale();
    } catch (e) {
      error = String(e);
    } finally {
      tsBusy = null;
    }
  }

  async function joinNetwork() {
    if (!tsKey) return;
    tsBusy = "Joining the network…";
    error = null;
    try {
      ts = await invoke<TailscaleStatus>("tailscale_connect", {
        authKey: tsKey,
      });
    } catch (e) {
      error = String(e);
    } finally {
      tsBusy = null;
    }
  }

  let key = $state<{ path: string; public: string; created: boolean } | null>(
    null,
  );
  let copied = $state(false);

  let testing = $state(false);
  let preflight = $state<Preflight | null>(null);
  let error = $state<string | null>(null);

  async function applyCode() {
    error = null;
    try {
      const decoded = await invoke<{
        server: ServerConfig;
        tailscaleKey: string | null;
      }>("decode_setup_code", { code });
      cfg = decoded.server;
      tsKey = decoded.tailscaleKey;
      if (decoded.tailscaleKey) await checkTailscale();
      step = 2;
    } catch (e) {
      error = String(e);
    }
  }

  function startManual() {
    manual = true;
    cfg = {
      host: "",
      port: 22,
      user: "",
      key_path: null,
      library_root: "/mnt/media/music",
      permissions: "group_write",
    };
  }

  async function makeKey() {
    error = null;
    try {
      const made = await invoke<{
        path: string;
        public: string;
        created: boolean;
      }>("create_ssh_key");
      key = made;
      if (cfg) cfg.key_path = made.path;
    } catch (e) {
      error = String(e);
    }
  }

  async function copyKey() {
    if (!key) return;
    await navigator.clipboard.writeText(key.public);
    copied = true;
    setTimeout(() => (copied = false), 1600);
  }

  async function test() {
    if (!cfg) return;
    testing = true;
    error = null;
    preflight = null;
    try {
      preflight = await invoke<Preflight>("test_connection", { cfg });
    } catch (e) {
      // Raw SSH errors are useless to someone who has never used a terminal.
      const raw = String(e);
      if (raw.includes("authentication")) {
        error =
          "The server didn't accept your key yet. Make sure whoever runs it has added the line you copied, then try again.";
      } else if (
        raw.includes("Connection refused") ||
        raw.includes("timed out")
      ) {
        error =
          "Couldn't reach the server. Check you're connected to the same network or VPN, then try again.";
      } else {
        error = raw;
      }
    } finally {
      testing = false;
    }
  }

  const ready = $derived(preflight !== null && preflight.library_root_writable);
</script>

<div class="wrap">
  <div class="card">
    <ol class="steps" aria-label="Setup progress">
      {#each STEPS as s, i}
        <li class:on={i === step} class:done={i < step}>{s}</li>
      {/each}
    </ol>

    {#if step === 0}
      <h1>Let's get you set up.</h1>
      <p>
        Sift copies music from this computer to a media server, sorting it into
        folders along the way. Setup takes about two minutes and you'll only do
        it once.
      </p>
      <p class="quiet">
        You'll need a setup code from whoever runs the server.
      </p>
      <div class="row">
        <button class="go" onclick={() => (step = 1)}>Start</button>
      </div>
    {:else if step === 1}
      <h1>Paste your setup code</h1>
      <p>
        It's a single line starting with <code>SIFT-</code>. It holds no
        passwords.
      </p>
      <input
        type="text"
        bind:value={code}
        placeholder="SIFT-eyJoIjoi…"
        onkeydown={(e) => e.key === "Enter" && applyCode()}
      />
      {#if error}<p class="bad">{error}</p>{/if}
      <div class="row">
        <button class="go" onclick={applyCode} disabled={!code.trim()}
          >Continue</button
        >
        <button
          class="ghost"
          onclick={() => {
            startManual();
            step = KEY_STEP;
          }}
        >
          I don't have a code
        </button>
      </div>
    {:else if tsKey && step === 2}
      <h1>Join the network</h1>
      <p>
        The media server isn't on the public internet. Tailscale is what lets
        this computer reach it — a small program that makes a private link
        between your machines.
      </p>
      <p class="quiet">
        You won't need to make an account or sign in to anything.
      </p>

      {#if ts && ts.connected}
        <ul class="checks">
          <li class="good">
            Connected to the network{ts.name ? ` as ${ts.name}` : ""}
          </li>
        </ul>
        <div class="row">
          <button class="go" onclick={() => (step = KEY_STEP)}>Continue</button>
        </div>
      {:else if ts && ts.installed}
        <p class="quiet">Tailscale is installed but not connected yet.</p>
        <div class="row">
          <button class="go" onclick={joinNetwork} disabled={tsBusy !== null}>
            {tsBusy ?? "Join the network"}
          </button>
        </div>
      {:else}
        <p class="quiet">Tailscale isn't installed on this computer yet.</p>
        <div class="row">
          <button
            class="go"
            onclick={installTailscale}
            disabled={tsBusy !== null}
          >
            {tsBusy ?? "Install Tailscale"}
          </button>
          <button class="ghost" onclick={checkTailscale}>Check again</button>
        </div>
        <p class="quiet">
          Windows will ask for permission to install it. That prompt is expected
          — click Yes.
        </p>
      {/if}
      {#if error}<p class="bad">{error}</p>{/if}
    {:else if step === KEY_STEP}
      <h1>Create your key</h1>
      <p>
        This is how the server knows it's you — like a house key, but for
        computers. Sift makes it for you; it never leaves this machine.
      </p>

      {#if manual && cfg}
        <div class="fields">
          <label
            ><span>Server address</span><input
              type="text"
              bind:value={cfg.host}
              placeholder="media.example.com"
            /></label
          >
          <label
            ><span>Username</span><input
              type="text"
              bind:value={cfg.user}
              placeholder="sift"
            /></label
          >
          <label
            ><span>Music folder on the server</span><input
              type="text"
              bind:value={cfg.library_root}
            /></label
          >
        </div>
      {/if}

      {#if !key}
        <div class="row">
          <button class="go" onclick={makeKey}>Create my key</button>
        </div>
      {:else}
        <p class="ok">
          {key.created
            ? "Key created."
            : "You already had a key — using that one."}
        </p>
        <p>
          Send this line to whoever runs the server. They'll add it, then you
          can continue.
        </p>
        <div class="keybox">{key.public}</div>
        <div class="row">
          <button onclick={copyKey}
            >{copied ? "Copied" : "Copy this line"}</button
          >
          <button class="go" onclick={() => (step = TEST_STEP)}
            >They've added it</button
          >
        </div>
      {/if}
      {#if error}<p class="bad">{error}</p>{/if}
    {:else if step === TEST_STEP}
      <h1>Let's check it works</h1>
      {#if cfg}
        <p class="quiet">Connecting to {cfg.user}@{cfg.host}</p>
      {/if}

      {#if !preflight}
        <div class="row">
          <button class="go" onclick={test} disabled={testing}>
            {testing ? "Checking…" : "Test the connection"}
          </button>
        </div>
      {:else}
        <ul class="checks">
          <li class="good">Connected to the server</li>
          <li
            class:good={preflight.library_root_writable}
            class:bad={!preflight.library_root_writable}
          >
            {preflight.library_root_writable
              ? "Sift can save music there"
              : "Sift can't write to the music folder — ask for it to be shared with your account"}
          </li>
          <li class="good">{bytes(preflight.free_bytes)} free</li>
        </ul>
        {#if ready}
          <div class="row">
            <button class="go" onclick={() => cfg && onfinish(cfg)}
              >All done — start using Sift</button
            >
          </div>
        {:else}
          <div class="row"><button onclick={test}>Try again</button></div>
        {/if}
      {/if}
      {#if error}<p class="bad">{error}</p>{/if}
    {/if}
  </div>
</div>

<style>
  .wrap {
    display: grid;
    place-items: center;
    height: 100%;
    padding: 24px;
    overflow-y: auto;
  }

  .card {
    width: 100%;
    max-width: 460px;
  }

  /* Numbered because setup genuinely is a sequence — the number tells you how
     much is left, which is the one thing people want to know. */
  .steps {
    display: flex;
    gap: 6px;
    list-style: none;
    padding: 0;
    margin: 0 0 22px;
    counter-reset: s;
    font-family: var(--mono);
    font-size: 10.5px;
  }

  .steps li {
    counter-increment: s;
    color: var(--fg-faint);
    border-top: 2px solid var(--line);
    padding-top: 6px;
    flex: 1;
  }

  .steps li::before {
    content: counter(s) " ";
    opacity: 0.6;
  }

  .steps li.on {
    color: var(--magenta);
    border-color: var(--magenta);
  }

  .steps li.done {
    color: var(--cyan);
    border-color: var(--cyan-dim);
  }

  h1 {
    font-size: 20px;
    font-weight: 500;
    margin: 0 0 10px;
    letter-spacing: -0.01em;
  }

  p {
    font-size: 13.5px;
    line-height: 1.6;
    color: var(--fg-dim);
    margin: 0 0 12px;
  }

  .quiet {
    color: var(--fg-faint);
    font-size: 12.5px;
  }

  .ok {
    color: var(--cyan);
  }

  .bad {
    color: var(--magenta);
    font-size: 12.5px;
  }

  code {
    font-family: var(--mono);
    color: var(--cyan);
  }

  .row {
    display: flex;
    gap: 8px;
    align-items: center;
    margin-top: 16px;
  }

  .row button {
    font-size: 13px;
    padding: 7px 14px;
  }

  .ghost {
    border-color: transparent;
    color: var(--fg-faint);
  }

  /* The public key is the one thing they must move to another human, so it
     gets the most visual weight on the page. */
  .keybox {
    font-family: var(--mono);
    font-size: 11px;
    line-height: 1.6;
    word-break: break-all;
    background: var(--void-0);
    border: 1px solid var(--purple-dim);
    border-radius: var(--r);
    padding: 10px 12px;
    color: var(--fg);
    user-select: all;
  }

  .fields label {
    display: block;
    margin-bottom: 10px;
  }

  .fields span {
    display: block;
    font-size: 11.5px;
    color: var(--fg-faint);
    margin-bottom: 4px;
  }

  .checks {
    list-style: none;
    padding: 0;
    margin: 6px 0 0;
    font-size: 13px;
    line-height: 2;
  }

  .checks li::before {
    display: inline-block;
    width: 18px;
    font-family: var(--mono);
  }

  .checks li.good {
    color: var(--fg-dim);
  }

  .checks li.good::before {
    content: "\2713";
    color: var(--cyan);
  }

  .checks li.bad::before {
    content: "\0021";
    color: var(--magenta);
  }
</style>
