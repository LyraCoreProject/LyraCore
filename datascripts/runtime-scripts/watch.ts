import { buildPackageScripts } from "./build-scripts.ts";

for await (const line of console) {
  if (!line) continue;
  try {
    await buildPackageScripts(JSON.parse(line));
    console.log("built");
  } catch (cause) {
    console.error(cause instanceof Error ? cause.message : String(cause));
    console.log("refused");
  }
  Bun.gc(true);
}
