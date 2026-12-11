import { choice, expect, test, type Choice } from "@anomaly/tear/mbt";
import { processHost } from "./host";

type Action =
  | { op: "put"; track: string; data: string }
  | { op: "erase" | "conflict"; track: string }
  | { op: "rescan" | "switch" | "switch-busy" | "reopen" };
interface Track { path: string; title: string; artist: string; album: string; size: number; cover: unknown }
interface Snapshot { tracks: Track[]; cold: Track[]; likes: string[]; copy: boolean; root: boolean }
function track(v: unknown): v is Track {
  return typeof v === "object" && v !== null && "path" in v && typeof v.path === "string" && "title" in v && typeof v.title === "string"
    && "artist" in v && typeof v.artist === "string" && "album" in v && typeof v.album === "string" && "size" in v && typeof v.size === "number" && "cover" in v;
}
function snapshot(v: unknown): Snapshot {
  if (typeof v !== "object" || v === null || !("tracks" in v) || !Array.isArray(v.tracks) || !v.tracks.every(track)
    || !("cold" in v) || !Array.isArray(v.cold) || !v.cold.every(track) || !("likes" in v) || !Array.isArray(v.likes) || !v.likes.every(t => typeof t === "string")
    || !("copy" in v) || typeof v.copy !== "boolean" || !("root" in v) || typeof v.root !== "boolean") throw new Error("Invalid library snapshot");
  return { tracks: v.tracks, cold: v.cold, likes: v.likes, copy: v.copy, root: v.root };
}
const library = processHost<Action, Snapshot>("library", snapshot);
export default test<Action, Record<string, never>, { library: typeof library }>({
  id: "spotless-library-cache-sync",
  maxSteps: 16,
  hosts: { library },
  state: () => ({}),
  choices(): Choice<Action>[] {
    return [
      choice<Action>({ op: "put", track: "song.mp3", data: "short" }, 2),
      choice<Action>({ op: "put", track: "song.mp3", data: "a longer replacement" }),
      choice<Action>({ op: "put", track: "other.mp3", data: "another track" }),
      choice<Action>({ op: "put", track: "cover.jpg", data: "cover fixture" }),
      choice<Action>({ op: "erase", track: "cover.jpg" }),
      choice<Action>({ op: "erase", track: "song.mp3" }),
      choice<Action>({ op: "rescan" }), choice<Action>({ op: "switch" }),
      choice<Action>({ op: "switch-busy" }), choice<Action>({ op: "reopen" }),
      choice<Action>({ op: "conflict", track: "song.mp3" }),
      choice<Action>({ op: "conflict", track: "other.mp3" }),
    ];
  },
  act(w, a) { w.hosts.library.send(a); },
  reply(_w, sent, value) {
    if (typeof value !== "object" || value === null || !("before" in value) || !("after" in value)) throw new Error("Invalid library reply");
    const before = snapshot(value.before), after = snapshot(value.after), a = sent.action;
    if (a.op === "put" && a.track.endsWith(".mp3")) {
      expect(after.tracks.find(t => t.path === a.track)?.size, "replacement-file-reaches-cache").toEqual(new TextEncoder().encode(a.data).length);
    }
    if (a.op === "erase") expect(after.tracks.some(t => t.path === a.track), "deleted-file-leaves-cache").toEqual(false);
    if (a.op === "reopen" || a.op === "rescan") expect(after, "rescan-and-cache-reopen-preserve-library").toEqual(before);
    if (a.op === "conflict") {
      expect(after.copy, "merged-conflict-copy-is-consumed").toEqual(false);
      expect(after.likes.includes(a.track), "incoming-conflict-track-survives").toEqual(true);
    }
  },
  check(w) {
    const s = w.snapshots.library;
    expect(s.tracks, "warm-cache-equals-cold-scan").toEqual(s.cold);
    expect(s.root, "store-follows-current-root").toEqual(true);
    expect(new Set(s.tracks.map(t => t.path)).size, "library-paths-are-unique").toEqual(s.tracks.length);
  },
});
