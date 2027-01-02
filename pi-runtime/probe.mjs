#!/usr/bin/env node
/** Load every pinned upstream pi package from the actual installed tree. */
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { readPinned, rootDir } from "./scripts/upstream.mjs";

const pinned = await readPinned(rootDir);
const loaded = {};
for (const name of pinned.names) {
  const manifest = JSON.parse(await readFile(join(rootDir, "node_modules", name, "package.json"), "utf8"));
  if (manifest.name !== name || manifest.version !== pinned.version) {
    throw new Error(`installed package identity mismatch for ${name}`);
  }
  await import(name);
  loaded[name] = manifest.version;
}
console.log(JSON.stringify({ schema: "pixh-upstream-pi-probe-v1", version: pinned.version, loaded }, null, 2));
