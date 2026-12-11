import { assert, choice, expect, test, type Choice } from "@anomaly/tear/mbt";
import { processHost } from "./host";

type Action =
  | { op: "context" | "next" | "previous" | "repeat" | "restart" }
  | { op: "enqueue" | "play-next" | "delete"; track: string }
  | { op: "jump" | "remove"; index: number }
  | { op: "move"; from: number; to: number };
interface Item { path: string; user: boolean }
interface Snapshot { items: Item[]; current: number | null; path: string | null; repeat: "Off" | "All" | "One"; user: number }
function item(v: unknown): v is Item {
  return typeof v === "object" && v !== null && "path" in v && typeof v.path === "string" && "user" in v && typeof v.user === "boolean";
}
function snapshot(v: unknown): Snapshot {
  if (typeof v !== "object" || v === null || !("items" in v) || !Array.isArray(v.items) || !v.items.every(item)
    || !("current" in v) || !(v.current === null || Number.isInteger(v.current)) || !("path" in v) || !(v.path === null || typeof v.path === "string")
    || !("repeat" in v) || !(v.repeat === "Off" || v.repeat === "All" || v.repeat === "One") || !("user" in v) || typeof v.user !== "number") throw new Error("Invalid queue snapshot");
  if (!(v.current === null || typeof v.current === "number")) throw new Error("Invalid queue index");
  return { items: v.items, current: v.current, path: v.path, repeat: v.repeat, user: v.user };
}
const queue = processHost<Action, Snapshot>("queue", snapshot);
export default test<Action, Record<string, never>, { queue: typeof queue }>({
  id: "spotless-queue-playback-order",
  maxSteps: 16,
  hosts: { queue },
  state: () => ({}),
  choices(w): Choice<Action>[] {
    const len = w.snapshots.queue.items.length;
    return [
      choice<Action>({ op: "context" }),
      choice<Action>({ op: "enqueue", track: "user.wav" }),
      choice<Action>({ op: "play-next", track: "next.wav" }),
      choice<Action>({ op: "next" }), choice<Action>({ op: "previous" }),
      choice<Action>({ op: "repeat" }), choice<Action>({ op: "restart" }),
      choice<Action>({ op: "jump", index: Math.max(0, len - 1) }),
      choice<Action>({ op: "remove", index: 0 }), choice<Action>({ op: "remove", index: Math.max(0, len - 1) }),
      choice<Action>({ op: "move", from: 1, to: Math.max(0, len - 1) }),
      choice<Action>({ op: "delete", track: "a.wav" }),
      choice<Action>({ op: "delete", track: w.snapshots.queue.path ?? "a.wav" }),
    ];
  },
  act(w, a) { w.hosts.queue.send(a); },
  reply(_w, sent, value) {
    if (typeof value !== "object" || value === null || !("before" in value) || !("after" in value)) throw new Error("Invalid queue reply");
    const before = snapshot(value.before), after = snapshot(value.after), a = sent.action;
    const cur = before.current;
    if (a.op === "restart") expect(after, "queue-restart-preserves-state").toEqual(before);
    if (a.op === "context") {
      const pending = before.items.slice(cur === null ? 0 : cur + 1).filter(item => item.user);
      expect(after.items, "context-preserves-pending-user-order").toEqual([
        { path: "a.wav", user: false }, ...pending,
        { path: "b.wav", user: false }, { path: "c.wav", user: false },
      ]);
      expect(after.current, "new-context-starts-at-selected-entry").toEqual(0);
    }
    if (a.op === "repeat") {
      const next = before.repeat === "Off" ? "All" : before.repeat === "All" ? "One" : "Off";
      expect(after.repeat, "repeat-cycles-without-reordering").toEqual(next);
      expect(after.items, "repeat-preserves-queue").toEqual(before.items);
    }
    if (a.op === "next") {
      const target = cur === null ? null : cur + 1 < before.items.length ? cur + 1 : before.repeat !== "Off" ? 0 : cur;
      expect(after.current, "next-follows-queue-order").toEqual(target);
      expect(after.items, "next-preserves-queue").toEqual(before.items);
    }
    if (a.op === "previous") {
      const target = cur === null ? null : cur > 0 ? cur - 1 : before.repeat === "All" && before.items.length > 1 ? before.items.length - 1 : cur;
      expect(after.current, "previous-follows-queue-order").toEqual(target);
    }
    if (a.op === "enqueue" || a.op === "play-next") {
      let at = cur === null ? 0 : cur + 1;
      if (a.op === "enqueue" && cur !== null) {
        while (at < before.items.length && before.items[at]?.user) at += 1;
      }
      const expected = cur === null ? [] : [...before.items];
      expected.splice(at, 0, { path: a.track, user: true });
      expect(after.items, "user-insertion-respects-playback-order").toEqual(expected);
      expect(after.current, "insertion-preserves-current-index").toEqual(cur ?? 0);
      expect(after.path, "insertion-preserves-playing-track").toEqual(cur === null ? a.track : before.path);
    }
    if (a.op === "jump") expect(after.current, "jump-selects-valid-entry").toEqual(a.index < before.items.length ? a.index : cur);
    if (a.op === "remove") {
      expect(after.items, "remove-keeps-current-and-relative-order").toEqual(cur === null || a.index === cur ? before.items : before.items.filter((_, i) => i !== a.index));
      expect(after.path, "remove-preserves-playing-track").toEqual(before.path);
      const removed = cur !== null && a.index !== cur && a.index < before.items.length;
      expect(after.current, "remove-adjusts-current-index").toEqual(cur !== null && removed && a.index < cur ? cur - 1 : cur);
    }
    if (a.op === "delete") {
      const kept = before.items.map((item, index) => ({ item, index })).filter(({ item }) => item.path !== a.track);
      expect(after.items, "deleted-path-leaves-queue").toEqual(kept.map(({ item }) => item));
      let target: number | null = null;
      if (cur !== null) {
        const next = kept.findIndex(({ index }) => before.path === a.track ? index > cur : index === cur);
        target = next >= 0 ? next : before.path === a.track && before.repeat === "All" && kept.length > 0 ? 0 : null;
      }
      expect(after.current, "deleted-current-advances-or-wraps").toEqual(target);
      expect(after.path, "deletion-selects-expected-track").toEqual(target === null ? null : kept[target]?.item.path);
    }
    if (a.op === "move") {
      const expected = [...before.items];
      if (cur !== null && a.from > cur && a.to > cur && a.from < expected.length && a.to < expected.length) {
        const entry = expected.splice(a.from, 1)[0];
        if (!entry) throw new Error("Missing generated queue entry");
        expected.splice(a.to, 0, entry);
      }
      expect(after.items, "move-respects-current-boundary-and-order").toEqual(expected);
    }
  },
  check(w) {
    const s = w.snapshots.queue;
    assert(s.current === null || s.current >= 0 && s.current < s.items.length, "current-index-in-range");
    expect(s.path, "current-path-matches-entry").toEqual(s.current === null ? null : s.items[s.current]?.path);
  },
});
