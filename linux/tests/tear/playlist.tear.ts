import { choice, expect, test, type Choice } from "@anomaly/tear/mbt";
import { playlist, type Action } from "./host";

export default test<Action, { counts: Record<string, number> }, { playlist: typeof playlist }>({
  id: "spotless-concurrent-playlist",
  maxSteps: 10,
  concurrency: 2,
  hosts: { playlist },
  state: () => ({ counts: {} }),
  choices(): Choice<Action>[] {
    return [
      choice<Action>({ op: "append", track: "Music/a.opus" }, 2),
      choice<Action>({ op: "append", track: "Music/b.opus" }, 2),
      choice<Action>({ op: "observe" }),
    ];
  },
  act(w, action) {
    if (action.op === "append") w.state.counts[action.track] = (w.state.counts[action.track] ?? 0) + 1;
    w.hosts.playlist.send(action);
  },
  check(w) {
    const snapshot = w.snapshots.playlist;
    expect(snapshot.tracks.length, "all-successful-appends-survive").toEqual(Object.values(w.state.counts).reduce((sum, count) => sum + count, 0));
    for (const [track, count] of Object.entries(w.state.counts)) {
      expect(snapshot.tracks.filter(entry => entry === track).length, "every-track-append-survives").toEqual(count);
    }
    expect(snapshot.count, "summary-count-matches-reader").toEqual(snapshot.tracks.length);
    expect(snapshot.first, "summary-order-matches-reader").toEqual(snapshot.tracks);
  },
});
