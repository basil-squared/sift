// Mirrors crates/sift-core/src/model.rs. If you change one, change the other —
// serde and these declarations are the only contract between the halves.

export type Source = "tag" | "fallback" | "folder_name" | "edited" | "missing";

export interface Provenanced<T> {
  value: T;
  source: Source;
}

export type Status = "ready" | "needs_you" | "contributable" | "already_there";

export type Issue =
  | { kind: "no_album_artist" }
  | { kind: "no_album_title" }
  | { kind: "not_in_music_brainz" }
  | { kind: "no_cover_art" }
  | { kind: "mixed_formats"; formats: string[] }
  | { kind: "destination_exists"; path: string }
  | { kind: "incomplete_tracklist"; present: number; expected: number }
  | { kind: "already_on_server"; matched: number; total: number }
  | { kind: "partially_on_server"; matched: number; total: number }
  | { kind: "music_brainz_edition_mismatch"; local: number; remote: number };

export interface Track {
  id: string;
  source_path: string;
  size_bytes: number;
  title: Provenanced<string>;
  artist: string | null;
  album_artist: Provenanced<string>;
  album: Provenanced<string>;
  year: number | null;
  track_no: number | null;
  track_total: number | null;
  disc_no: number | null;
  disc_total: number | null;
  duration_secs: number | null;
  codec: string;
  bitrate_kbps: number | null;
  has_embedded_art: boolean;
  musicbrainz_album_id: string | null;
  already_present: boolean;
  dest_rel: string | null;
}

export interface Album {
  id: string;
  album_artist: Provenanced<string>;
  title: Provenanced<string>;
  year: number | null;
  musicbrainz_album_id: string | null;
  tracks: Track[];
  extras: string[];
  lyric_dests: string[];
  checked: boolean;
  issues: Issue[];
  status: Status;
  total_bytes: number;
  dest_rel: string;
}

export interface Plan {
  source_root: string;
  library_root: string;
  albums: Album[];
  orphans: Track[];
}

export type Permissions = "read_only" | "group_write" | "world_write";

export interface ServerConfig {
  host: string;
  port: number;
  user: string;
  key_path: string | null;
  library_root: string;
  permissions: Permissions;
}

export interface Preflight {
  media_group: string | null;
  root_is_setgid: boolean;
  can_chown: boolean;
  free_bytes: number;
  library_root_writable: boolean;
}

export type Progress =
  | { phase: "connecting" }
  | { phase: "creating_folders"; total: number }
  | {
      phase: "moving";
      file_name: string;
      files_done: number;
      files_total: number;
      bytes_done: number;
      bytes_total: number;
      bytes_per_sec: number;
    }
  | { phase: "finalizing" }
  | {
      phase: "done";
      albums_moved: number;
      failures: { source: string; reason: string }[];
      undo_log: string;
      elapsed_secs: number;
      cancelled: boolean;
    };

// Provenance is the whole point of the UI, so the labels live next to the type
// rather than being invented at each call site.
export const SOURCE_LABEL: Record<Source, string> = {
  tag: "",
  fallback: "from artist tag",
  folder_name: "from folder name",
  edited: "you set this",
  missing: "missing",
};

export function bytes(n: number): string {
  if (n < 1024) return `${n} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v < 10 ? v.toFixed(1) : Math.round(v)} ${units[i]}`;
}

export function duration(secs: number | null): string {
  if (secs === null) return "—";
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return `${m}:${String(s).padStart(2, "0")}`;
}

export function issueText(i: Issue): string {
  switch (i.kind) {
    case "no_album_artist":
      return "No album artist. Nothing in the tags or the folder name to go on.";
    case "no_album_title":
      return "No album title. Nothing in the tags or the folder name to go on.";
    case "not_in_music_brainz":
      return "No MusicBrainz release matches this. Your tags look complete — you have everything needed to add it.";
    case "no_cover_art":
      return "No cover art. Jellyfin will show a blank tile.";
    case "mixed_formats":
      return `Mixed formats in one album: ${i.formats.join(", ")}. Usually two rips merged by accident.`;
    case "destination_exists":
      return `Something already lives at ${i.path}.`;
    case "incomplete_tracklist":
      return `${i.present} of ${i.expected} tracks. The rip may be incomplete.`;
    case "already_on_server":
      return `All ${i.total} tracks are already on the server. Nothing to send.`;
    case "partially_on_server":
      return `${i.matched} of ${i.total} tracks are already there. Only the rest will be sent.`;
    case "music_brainz_edition_mismatch":
      return `MusicBrainz has this release with ${i.remote} tracks, but you have ${i.local}. Probably a different edition.`;
  }
}

export interface RemoteIndex {
  files: Record<string, number>;
  ledger: Record<string, number>;
}

export interface AppConfig {
  server: ServerConfig;
  extras: string[];
  deleteSource: boolean;
  transliterate: boolean;
  skipDuplicates: boolean;
  compression: Compression;
  nameLanguage: NameLanguage;
  setupComplete: boolean;
}

export interface TailscaleStatus {
  installed: boolean;
  connected: boolean;
  ip: string | null;
  name: string | null;
  detail: string | null;
}

export type Compression = "none" | "flacReencode" | "opusHigh" | "opusSmall";

// Measured against FLAC-at-default on realistic audio, so the UI can state
// what each option actually buys instead of implying they're comparable.
export const COMPRESSION_MODES: {
  id: Compression;
  label: string;
  detail: string;
  lossy: boolean;
}[] = [
  {
    id: "none",
    label: "Off",
    detail: "upload exactly what's on disk",
    lossy: false,
  },
  {
    id: "flacReencode",
    label: "Best lossless",
    detail: "FLAC -8 · ~99% of original · no quality loss",
    lossy: false,
  },
  {
    id: "opusHigh",
    label: "Some lossy",
    detail: "Opus 160k · ~15% of original · transparent to most ears",
    lossy: true,
  },
  {
    id: "opusSmall",
    label: "Minimal space",
    detail: "Opus 96k · ~9% of original · audible on good headphones",
    lossy: true,
  },
];

export type NameLanguage = "asTagged" | "romaji" | "english" | "japanese";

export interface DryRunReport {
  albums: number;
  files: number;
  sourceBytes: number;
  estimatedBytes: number;
  freeBytes: number;
  enoughSpace: boolean;
  libraryWritable: boolean;
  encoderReady: boolean;
  collisions: string[];
  resumableBytes: number;
  warnings: string[];
}

export interface RecentMove {
  path: string;
  when: string;
  files: number;
  bytes: number;
}
