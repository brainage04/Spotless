import { choice, expect, test, type Choice } from "@anomaly/tear/mbt";
import { playlist, type Action, type Snapshot } from "./host";

function snapshot(value: unknown): Snapshot {
  if (typeof value !== "object" || value === null || !("tracks" in value) || !("before" in value)
    || !("count" in value) || !("first" in value)
    || !Array.isArray(value.tracks) || !value.tracks.every(x => typeof x === "string")
    || !Array.isArray(value.before) || !value.before.every(x => typeof x === "string")
    || typeof value.count !== "number" || !Array.isArray(value.first) || !value.first.every(x => typeof x === "string")) {
    throw new Error("Invalid edit reply");
  }
  return { tracks: value.tracks, before: value.before, count: value.count, first: value.first };
}
export default test<Action, Record<string, never>, { playlist: typeof playlist }>({
  id: "spotless-playlist-edit-relations",
  maxSteps: 10,
  hosts: { playlist },
  state: () => ({}),
  choices(w): Choice<Action>[] {
    const tracks = w.snapshots.playlist.tracks;
    return [
      choice<Action>({ op: "like", track: "Music/a.opus" }, 2),
      choice<Action>({ op: "like", track: "Music/b.opus" }, 2),
      choice<Action>({ op: "unlike", track: "Music/a.opus" }),
      choice<Action>({ op: "unlike", track: "Music/b.opus" }),
      choice<Action>({ op: "move", from: 0, to: Math.max(0, tracks.length - 1) }),
      choice<Action>({ op: "remove", index: 0 }),
      choice<Action>({ op: "restart" }),
    ];
  },
  act(w, action) { w.hosts.playlist.send(action); },
  reply(_w, sent, value) {
    const { tracks, before } = snapshot(value);
    const action = sent.action;
    if (action.op === "like") {
      expect(tracks.filter(t => t === action.track).length, "like-is-idempotent").toEqual(1);
      expect(tracks.length, "like-preserves-other-entries").toEqual(before.length + (before.includes(action.track) ? 0 : 1));
      if (!before.includes(action.track)) expect(tracks[0], "new-like-is-first").toEqual(action.track);
    } else if (action.op === "unlike") {
      expect(tracks.includes(action.track), "unlike-removes-track").toEqual(false);
      expect(tracks.length, "unlike-preserves-other-entries").toEqual(before.filter(t => t !== action.track).length);
    } else if (action.op === "remove") {
      expect(tracks, "remove-preserves-relative-order").toEqual(before.filter((_, index) => index !== action.index));
    } else if (action.op === "move") {
      expect([...tracks].sort(), "move-preserves-membership").toEqual([...before].sort());
      if (action.from < before.length && action.to < before.length) expect(tracks[action.to], "move-reaches-destination").toEqual(before[action.from]);
    } else if (action.op === "restart") {
      expect(tracks, "process-restart-preserves-order").toEqual(before);
    }
  },
  check(w) {
    const value = w.snapshots.playlist;
    expect(new Set(value.tracks).size, "likes-remain-unique").toEqual(value.tracks.length);
    expect(value.count, "edit-summary-count").toEqual(value.tracks.length);
    expect(value.first, "edit-summary-order").toEqual(value.tracks);
  },
});
