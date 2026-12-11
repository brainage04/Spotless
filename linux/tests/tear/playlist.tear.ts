import { choice, expect, test, type Choice } from "@anomaly/tear/mbt";
import { playlist, type Action } from "./host";

export default test<Action, { appended: number }, { playlist: typeof playlist }>({
  id: "spotless-concurrent-playlist",
  maxSteps: 10,
  concurrency: 2,
  hosts: { playlist },
  state: () => ({ appended: 0 }),
  choices(): Choice<Action>[] {
    return [
      choice<Action>({ op: "append", track: "Music/a.opus" }, 2),
      choice<Action>({ op: "append", track: "Music/b.opus" }, 2),
      choice<Action>({ op: "restart" }),
    ];
  },
  act(w, action) {
    if (action.op === "append") w.state.appended += 1;
    w.hosts.playlist.send(action);
  },
  check(w) {
    const snapshot = w.snapshots.playlist;
    expect(snapshot.tracks.length, "all-successful-appends-survive").toEqual(w.state.appended);
    expect(snapshot.count, "summary-count-matches-reader").toEqual(snapshot.tracks.length);
    expect(snapshot.first, "summary-order-matches-reader").toEqual(snapshot.tracks);
  },
});
