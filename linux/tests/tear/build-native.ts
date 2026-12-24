import { copyFileSync, mkdirSync } from "node:fs";
import { fileURLToPath } from "node:url";

process.chdir(fileURLToPath(new URL(".", import.meta.url)));
mkdirSync(".build", { recursive: true });
const child = Bun.spawn(["cargo", "test", "--manifest-path", "native/Cargo.toml", "--locked", "--test", "adapter", "--no-run", "--message-format=json"], { stdout: "pipe", stderr: "inherit" });
const [output, code] = await Promise.all([new Response(child.stdout).text(), child.exited]);
if (code !== 0) throw new Error(`Rust adapter build failed with exit ${code}`);
let executable: string | undefined;
for (const line of output.trim().split("\n")) {
  const value: unknown = JSON.parse(line);
  if (typeof value === "object" && value !== null && "reason" in value && value.reason === "compiler-artifact"
    && "executable" in value && typeof value.executable === "string") {
    if (executable !== undefined) throw new Error("Rust build reported multiple adapter executables");
    executable = value.executable;
  }
}
if (executable === undefined) throw new Error("Rust build did not report an adapter executable");
copyFileSync(executable, ".build/adapter");
