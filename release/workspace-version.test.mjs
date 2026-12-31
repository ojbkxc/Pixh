import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

test("workspace version matches canonical release identity", () => {
  const identity = JSON.parse(readFileSync(new URL("./identity.json", import.meta.url), "utf8"));
  const manifest = readFileSync(new URL("../Cargo.toml", import.meta.url), "utf8");
  const pkg = manifest.split("[workspace.package]")[1];
  assert.ok(pkg, "workspace package table is required");
  const match = pkg.match(/^version = "([^"]+)"$/m);
  assert.equal(match?.[1], identity.version);
  for (const name of ["pixh-core", "pixh-host", "pixh-package", "pixh-provider", "plugin-contract", "plugin-package", "language-service"]) {
    const contents = readFileSync(new URL(`../crates/${name}/Cargo.toml`, import.meta.url), "utf8");
    assert.match(contents, /^version\.workspace = true$/m);
  }
});
