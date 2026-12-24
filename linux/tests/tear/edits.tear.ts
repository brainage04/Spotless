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
export default test<Action, { tracks: string[]; before: string[] }, { playlist: typeof playlist }>({
  id: "spotless-playlist-edit-relations",
  maxSteps: 10,
  hosts: { playlist },
  state: () => ({ tracks: [], before: [] }),
  choices(w): Choice<Action>[] {
    const tracks = w.state.tracks;
    return [
      choice<Action>({ op: "like", track: "Music/a.opus" }, 2),
      choice<Action>({ op: "like", track: "Music/b.opus" }, 2),
      choice<Action>({ op: "like", track: "Music/c.opus" }),
      choice<Action>({ op: "append", track: "Music/d.opus" }),
      choice<Action>({ op: "unlike", track: "Music/a.opus" }),
      choice<Action>({ op: "unlike", track: "Music/b.opus" }),
      choice<Action>({ op: "move", from: 0, to: Math.max(0, tracks.length - 1) }),
      choice<Action>({ op: "remove", index: Math.floor(tracks.length / 2) }),
      choice<Action>({ op: "move", from: Math.max(0, tracks.length - 1), to: 1 }),
      choice<Action>({ op: "observe" }),
    ];
  },
  act(w, action) {
    w.state.before = [...w.state.tracks];
    const tracks = w.state.tracks;
    switch (action.op) {
      case "append": tracks.push(action.track); break;
      case "like": if (!tracks.includes(action.track)) tracks.unshift(action.track); break;
      case "unlike": w.state.tracks = tracks.filter(track => track !== action.track); break;
      case "remove": if (action.index < tracks.length) tracks.splice(action.index, 1); break;
      case "move":
        if (action.from < tracks.length && action.to < tracks.length) {
          const entry = tracks.splice(action.from, 1)[0];
          if (entry === undefined) throw new Error("Missing expected playlist entry");
          tracks.splice(action.to, 0, entry);
        }
        break;
      case "observe": break;
      case "create": throw new Error("Create is not an edit-model action");
    }
    w.hosts.playlist.send(action);
  },
  reply(w, sent, value) {
    const { tracks, before } = snapshot(value);
    expect(before, "previous-step-survives-new-process").toEqual(w.state.before);
    expect(tracks, "playlist-transition-matches-request").toEqual(w.state.tracks);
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
    } else if (action.op === "observe") {
      expect(tracks, "fresh-process-preserves-model-order").toEqual(w.state.tracks);
    }
  },
  check(w) {
    const value = w.snapshots.playlist;
    expect(value.tracks, "persisted-playlist-matches-model").toEqual(w.state.tracks);
    expect(value.count, "edit-summary-count").toEqual(value.tracks.length);
    expect(value.first, "edit-summary-order").toEqual(value.tracks);
  },
});
