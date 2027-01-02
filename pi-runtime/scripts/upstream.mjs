#!/usr/bin/env node
/**
 * Track the upstream pi SDK used by Pixh.
 *
 * Every `@earendil-works/pi-*` package is a direct, exact dependency and all of
 * them move together. `--check` is read-only and reports drift. `--update`
 * installs the latest published line with npm so package-lock.json remains the
 * byte-level install authority; it never edits a lockfile by hand.
 */
import { spawnSync } from "node:child_process";
import { appendFile, readFile } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

export const SCOPE = "@earendil-works/";
export const REGISTRY = "https://registry.npmjs.org/";
export const rootDir = dirname(dirname(fileURLToPath(import.meta.url)));
const VERSION_PATTERN = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;

export function normalizeVersion(value) {
  if (typeof value !== "string") throw new Error("version must be a string");
  const normalized = value.trim().replace(/^v/i, "");
  if (!VERSION_PATTERN.test(normalized)) throw new Error(`invalid version: ${value}`);
  return normalized;
}

function versionParts(value) {
  const normalized = normalizeVersion(value);
  const [withoutBuild] = normalized.split("+");
  const [core, prerelease = ""] = withoutBuild.split("-");
  const numbers = core.split(".").map(Number);
  return { normalized, numbers, prerelease: prerelease ? prerelease.split(".") : [] };
}

export function compareVersions(left, right) {
  const a = versionParts(left);
  const b = versionParts(right);
  for (let index = 0; index < 3; index += 1) {
    if (a.numbers[index] !== b.numbers[index]) return a.numbers[index] < b.numbers[index] ? -1 : 1;
  }
  if (a.prerelease.length === 0 && b.prerelease.length === 0) return 0;
  if (a.prerelease.length === 0) return 1;
  if (b.prerelease.length === 0) return -1;
  for (let index = 0; index < Math.max(a.prerelease.length, b.prerelease.length); index += 1) {
    const l = a.prerelease[index];
    const r = b.prerelease[index];
    if (l === undefined) return -1;
    if (r === undefined) return 1;
    if (l === r) continue;
    const lNumeric = /^\d+$/.test(l);
    const rNumeric = /^\d+$/.test(r);
    if (lNumeric && rNumeric) return Number(l) < Number(r) ? -1 : 1;
    if (lNumeric !== rNumeric) return lNumeric ? -1 : 1;
    return l < r ? -1 : 1;
  }
  return 0;
}

/**
 * Return every integrity problem instead of stopping at the first. The lock
 * may contain no nested or extra `@earendil-works/*` copies: a split closure
 * is exactly how an older client ends up mixing incompatible pi packages.
 */
export function inspectPinned(pkg, lock) {
  const problems = [];
  if (!pkg || typeof pkg !== "object" || Array.isArray(pkg)) {
    return { names: [], version: null, problems: ["package.json must be an object"] };
  }
  if (pkg.private !== true) problems.push("package.json must remain private");
  const dependencies = pkg.dependencies && typeof pkg.dependencies === "object" ? pkg.dependencies : {};
  const names = Object.keys(dependencies).filter((name) => name.startsWith(SCOPE)).sort();
  if (names.length === 0) problems.push("no @earendil-works/* dependencies declared");
  const versions = new Set();
  for (const name of names) {
    const declared = dependencies[name];
    let version;
    try {
      version = normalizeVersion(declared);
    } catch {
      problems.push(`${name} must be exact, not ${declared}`);
      continue;
    }
    if (declared !== version) problems.push(`${name} must be exact, not ${declared}`);
    versions.add(version);
  }
  if (versions.size > 1) problems.push("all pi packages must share one version");
  const version = versions.size === 1 ? [...versions][0] : null;
  if (!lock || typeof lock !== "object" || !lock.packages || typeof lock.packages !== "object") {
    problems.push("package-lock.json must contain a packages map");
    return { names, version, problems };
  }
  const packages = lock.packages;
  for (const name of names) {
    const declared = dependencies[name];
    if (packages[""]?.dependencies?.[name] !== declared) {
      problems.push(`lock root does not pin ${name} at ${declared}`);
    }
    const entry = packages[`node_modules/${name}`];
    if (!entry) problems.push(`lock is missing node_modules/${name}`);
    else if (entry.version !== declared) problems.push(`lock version drift for ${name}`);
  }
  for (const [path, entry] of Object.entries(packages)) {
    const marker = path.lastIndexOf("node_modules/");
    if (marker < 0) continue;
    const name = path.slice(marker + "node_modules/".length);
    if (!name.startsWith(SCOPE)) continue;
    if (path !== `node_modules/${name}`) problems.push(`nested pi package copy at ${path}`);
    if (!names.includes(name)) problems.push(`transitive pi package is not pinned directly: ${name}`);
    if (version && entry?.version !== version) problems.push(`mixed pi package version at ${path}`);
  }
  return { names, version, problems };
}

export async function readPinned(root = rootDir) {
  const [packageJson, lock] = await Promise.all([
    readFile(join(root, "package.json"), "utf8").then(JSON.parse),
    readFile(join(root, "package-lock.json"), "utf8").then(JSON.parse),
  ]);
  const state = inspectPinned(packageJson, lock);
  if (state.problems.length > 0) throw new Error(`invalid upstream pi pins: ${state.problems.join("; ")}`);
  return { ...state, packageJson, lock };
}

export async function fetchLatestVersion(name, { fetchImpl = globalThis.fetch } = {}) {
  if (typeof name !== "string" || !name.startsWith(SCOPE)) throw new Error("not an upstream pi package");
  if (typeof fetchImpl !== "function") throw new Error("fetch is unavailable");
  const response = await fetchImpl(`${REGISTRY}${encodeURIComponent(name)}`, {
    headers: { accept: "application/json", "user-agent": "pixh-upstream-pi-check" },
    signal: AbortSignal.timeout(20_000),
  });
  if (!response.ok) throw new Error(`registry refused ${name}: HTTP ${response.status}`);
  const metadata = await response.json();
  return normalizeVersion(metadata?.["dist-tags"]?.latest);
}

export async function checkForUpdates({ pinned, fetchLatest = fetchLatestVersion } = {}) {
  const local = pinned ?? (await readPinned());
  const observed = await Promise.all(local.names.map(async (name) => [name, await fetchLatest(name)]));
  const distinct = new Set(observed.map(([, version]) => version));
  if (distinct.size !== 1) {
    throw new Error(`upstream pi packages disagree on latest: ${observed.map(([name, version]) => `${name}@${version}`).join(", ")}`);
  }
  const upstreamVersion = [...distinct][0];
  const comparison = compareVersions(upstreamVersion, local.version);
  return {
    schema: "pixh-upstream-pi-check-v1",
    localVersion: local.version,
    upstreamVersion,
    packages: local.names,
    updateAvailable: comparison > 0,
    status: comparison > 0 ? "update-available" : comparison === 0 ? "current" : "local-ahead",
  };
}

export async function writeGithubOutput(result, path) {
  if (!path) return;
  await appendFile(
    path,
    [
      `local_version=${result.localVersion}`,
      `upstream_version=${result.upstreamVersion}`,
      `update_available=${result.updateAvailable}`,
      `pi_packages=${result.packages.join(" ")}`,
      "",
    ].join("\n"),
  );
}

export function installExact(version, names, { cwd = rootDir, spawnImpl = spawnSync, env = process.env } = {}) {
  const specs = names.map((name) => `${name}@${version}`);
  const npmCli = env.npm_execpath;
  const command = npmCli ? process.execPath : process.platform === "win32" ? "npm.cmd" : "npm";
  const args = npmCli ? [npmCli, "install", "--save-exact", ...specs] : ["install", "--save-exact", ...specs];
  const result = spawnImpl(command, args, {
    cwd,
    env,
    stdio: "inherit",
    shell: !npmCli && process.platform === "win32",
  });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`npm install failed with status ${result.status}`);
}

export async function main(argv = process.argv.slice(2)) {
  if (argv.includes("--help") || argv.includes("-h")) {
    console.log("usage: node pi-runtime/scripts/upstream.mjs --check | --update");
    return 0;
  }
  const mode = argv.includes("--update") ? "update" : argv.includes("--check") ? "check" : null;
  if (!mode || argv.some((value) => !["--check", "--update"].includes(value))) {
    throw new Error("usage: node pi-runtime/scripts/upstream.mjs --check | --update");
  }
  const pinned = await readPinned();
  const result = await checkForUpdates({ pinned });
  if (mode === "check") {
    await writeGithubOutput(result, process.env.GITHUB_OUTPUT);
    console.log(JSON.stringify(result, null, 2));
    return 0;
  }
  if (!result.updateAvailable) {
    console.log(JSON.stringify({ ...result, updated: false }, null, 2));
    return 0;
  }
  installExact(result.upstreamVersion, result.packages);
  const verified = await readPinned();
  if (verified.version !== result.upstreamVersion) {
    throw new Error(`installed pi version ${verified.version} does not match ${result.upstreamVersion}`);
  }
  console.log(JSON.stringify({ ...result, updated: true, verifiedVersion: verified.version }, null, 2));
  return 0;
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    process.exitCode = await main();
  } catch (error) {
    console.error(`upstream-pi: ${error instanceof Error ? error.message : "unknown failure"}`);
    process.exitCode = 1;
  }
}
