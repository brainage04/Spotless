import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { host } from "@anomaly/tear/mbt";
import { fileURLToPath } from "node:url";

export type Action =
  | { op: "append" | "like" | "unlike"; track: string }
  | { op: "move"; from: number; to: number }
  | { op: "remove"; index: number }
  | { op: "observe" | "create" };
export interface Snapshot { tracks: string[]; count: number; first: string[]; before: string[] }
interface App { root: string; binary: string }
const binary = fileURLToPath(new URL(".build/adapter", import.meta.url));
function strings(value: unknown): value is string[] {
  return Array.isArray(value) && value.every(item => typeof item === "string");
}
export async function invoke(app: App, action: Action): Promise<Snapshot> {
  const child = Bun.spawn([app.binary, app.root, JSON.stringify(action)], { stdout: "pipe", stderr: "pipe" });
  const [text, error, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited]);
  if (code !== 0) throw new Error(`Spotless adapter exited ${code}: ${error}`);
  const value: unknown = JSON.parse(text);
  if (typeof value !== "object" || value === null || !("tracks" in value) || !("count" in value) || !("first" in value) || !("before" in value)
    || !strings(value.tracks) || typeof value.count !== "number" || !strings(value.first) || !strings(value.before)) {
    throw new Error("Invalid Spotless playlist snapshot");
  }
  return { tracks: value.tracks, count: value.count, first: value.first, before: value.before };
}
export const playlist = host<App, Action, Snapshot, Snapshot>({
  async open() {
    const app = { root: mkdtempSync(join(tmpdir(), "spotless-tear-")), binary };
    try { await invoke(app, { op: "create" }); return app; }
    catch (error) { rmSync(app.root, { recursive: true }); throw error; }
  },
  act: invoke,
  observe: app => invoke(app, { op: "observe" }),
  close: app => rmSync(app.root, { recursive: true }),
});

export function processHost<A extends { op: string }, S>(mode: "queue" | "library", parse: (value: unknown) => S) {
  return host({
    async open() {
      const root = mkdtempSync(join(tmpdir(), "spotless-tear-"));
      let opened = false;
      let stop: (() => Promise<void>) | undefined;
      try {
        const child = Bun.spawn([binary, root, mode], { stdin: "pipe", stdout: "pipe", stderr: "pipe" });
        stop = async () => { child.kill(); await child.exited; };
        const reader = child.stdout.pipeThrough(new TextDecoderStream()).getReader();
        const errors = new Response(child.stderr).text();
        let buffered = "";
        async function send(action: A | { op: "observe" }) {
          child.stdin.write(`${JSON.stringify(action)}\n`);
          child.stdin.flush();
          while (!buffered.includes("\n")) {
            const chunk = await reader.read();
            if (chunk.done) throw new Error(`Rust ${mode} host exited: ${await errors}`);
            buffered += chunk.value;
          }
          const end = buffered.indexOf("\n");
          const value: unknown = JSON.parse(buffered.slice(0, end));
          buffered = buffered.slice(end + 1);
          if (typeof value !== "object" || value === null || !("before" in value) || !("after" in value)) throw new Error("Invalid Rust host reply");
          return { before: parse(value.before), after: parse(value.after) };
        }
        opened = true;
        return { root, child, reader, errors, send };
      } finally {
        if (!opened) {
          try { await stop?.(); }
          finally { rmSync(root, { recursive: true, force: true }); }
        }
      }
    },
    act: (app, action: A) => app.send(action),
    observe: async app => (await app.send({ op: "observe" })).after,
    async close(app) {
      try {
        app.child.stdin.end();
        const code = await app.child.exited;
        if (code !== 0) throw new Error(`Rust ${mode} host exited ${code}: ${await app.errors}`);
      } finally {
        app.reader.releaseLock();
        rmSync(app.root, { recursive: true, force: true });
      }
    },
  });
}
