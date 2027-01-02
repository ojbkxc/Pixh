import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import test from "node:test";
import {
  SCOPE,
  checkForUpdates,
  compareVersions,
  installExact,
  inspectPinned,
  normalizeVersion,
  readPinned,
  rootDir,
} from "../scripts/upstream.mjs";

const EXPECTED = [
  "pi-agent-core",
  "pi-ai",
  "pi-codemode",
  "pi-coding-agent",
  "pi-mcp",
  "pi-schema",
  "pi-telemetry",
  "pi-tui",
].map((name) => `${SCOPE}${name}`);

test("every bundled upstream pi package is direct, exact and locked together", async () => {
  const pinned = await readPinned();
  assert.deepEqual(pinned.names, EXPECTED);
  assert.equal(pinned.problems.length, 0);
  assert.match(pinned.version, /^\d+\.\d+\.\d+$/);
  const lock = JSON.parse(await readFile(join(rootDir, "package-lock.json"), "utf8"));
  const scoped = Object.entries(lock.packages).filter(([path]) => {
    const marker = path.lastIndexOf("node_modules/");
    return marker >= 0 && path.slice(marker + "node_modules/".length).startsWith(SCOPE);
  });
  assert.equal(scoped.length, EXPECTED.length, "no nested or extra pi copies");
  for (const [path, entry] of scoped) {
    assert.equal(path, `node_modules/${path.slice("node_modules/".length)}`);
    assert.equal(path, `node_modules/${EXPECTED.find((name) => path === `node_modules/${name}`)}`);
    assert.equal(entry.version, pinned.version);
  }
});

test("pin inspection rejects ranges, drift, missing and nested pi packages", async () => {
  const pinned = await readPinned();
  const clone = (value) => structuredClone(value);

  const ranged = clone(pinned.packageJson);
  ranged.dependencies[`${SCOPE}pi-ai`] = `^${pinned.version}`;
  assert.ok(inspectPinned(ranged, pinned.lock).problems.some((value) => value.includes("must be exact")));

  const mixed = clone(pinned.packageJson);
  mixed.dependencies[`${SCOPE}pi-ai`] = "1.0.0";
  assert.ok(inspectPinned(mixed, pinned.lock).problems.some((value) => value.includes("share one version")));

  const missing = clone(pinned.lock);
  delete missing.packages[`node_modules/${SCOPE}pi-tui`];
  assert.ok(inspectPinned(pinned.packageJson, missing).problems.some((value) => value.includes("missing")));

  const drift = clone(pinned.lock);
  drift.packages[`node_modules/${SCOPE}pi-ai`].version = "0.0.1";
  assert.ok(inspectPinned(pinned.packageJson, drift).problems.some((value) => value.includes("drift")));

  const nested = clone(pinned.lock);
  nested.packages[`node_modules/${SCOPE}pi-coding-agent/node_modules/${SCOPE}pi-ai`] = {
    name: `${SCOPE}pi-ai`,
    version: pinned.version,
  };
  assert.ok(inspectPinned(pinned.packageJson, nested).problems.some((value) => value.includes("nested")));

  const extra = clone(pinned.lock);
  extra.packages[`node_modules/${SCOPE}pi-unknown`] = { name: `${SCOPE}pi-unknown`, version: pinned.version };
  assert.ok(inspectPinned(pinned.packageJson, extra).problems.some((value) => value.includes("not pinned directly")));
});

test("version ordering handles stable and prerelease releases", () => {
  assert.equal(normalizeVersion("v1.12.0"), "1.12.0");
  assert.equal(compareVersions("1.12.0", "1.10.0"), 1);
  assert.equal(compareVersions("1.12.0", "1.12.0"), 0);
  assert.equal(compareVersions("1.12.0-rc.1", "1.12.0"), -1);
  assert.equal(compareVersions("1.12.0-rc.2", "1.12.0-rc.10"), -1);
  assert.throws(() => normalizeVersion("^1.12.0"));
});

test("update check requires one lockstep upstream version and reports direction", async () => {
  const pinned = await readPinned();
  const latest = async () => "99.0.0";
  const available = await checkForUpdates({ pinned, fetchLatest: latest });
  assert.equal(available.status, "update-available");
  assert.equal(available.updateAvailable, true);
  assert.equal(available.localVersion, pinned.version);
  assert.equal(available.upstreamVersion, "99.0.0");
  assert.deepEqual(available.packages, EXPECTED);

  const current = await checkForUpdates({ pinned, fetchLatest: async () => pinned.version });
  assert.equal(current.status, "current");
  assert.equal(current.updateAvailable, false);

  const ahead = await checkForUpdates({ pinned, fetchLatest: async () => "0.0.1" });
  assert.equal(ahead.status, "local-ahead");
  assert.equal(ahead.updateAvailable, false);

  let index = 0;
  const mixed = async () => (index++ === 0 ? "2.0.0" : "2.0.1");
  await assert.rejects(() => checkForUpdates({ pinned, fetchLatest: mixed }), /disagree on latest/);
  await assert.rejects(() => checkForUpdates({ pinned, fetchLatest: async () => "latest" }), /invalid version/);
});

test("exact update invokes npm install --save-exact for every scoped package", () => {
  const calls = [];
  const spawnImpl = (command, args, options) => {
    calls.push({ command, args, options });
    return { status: 0 };
  };
  installExact("2.3.4", EXPECTED, { cwd: "C:/pinned", spawnImpl, env: { npm_execpath: "C:/npm-cli.js" } });
  assert.equal(calls.length, 1);
  assert.deepEqual(calls[0].args, ["C:/npm-cli.js", "install", "--save-exact", ...EXPECTED.map((name) => `${name}@2.3.4`)]);
  assert.equal(calls[0].options.cwd, "C:/pinned");
  assert.equal(calls[0].options.shell, false);
  assert.throws(
    () => installExact("2.3.4", EXPECTED, { spawnImpl: () => ({ status: 7 }), env: {} }),
    /npm install failed with status 7/,
  );
});
