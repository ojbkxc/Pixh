import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { resolve } from "node:path";

// Offline validation only. Never reads credentials, builds, signs, or publishes.
const keys = (value, expected) => value !== null && typeof value === "object" &&
  !Array.isArray(value) && Object.keys(value).sort().join("\0") === expected.slice().sort().join("\0");
const fail = (code) => { throw new Error(code); };
const versionPattern = /^(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)$/;
const commitPattern = /^[a-f0-9]{40}$/;
const targets = ["windows-x64","linux-x64","macos-x64","macos-arm64"];
export function validateIdentity(identity) {
  if (!keys(identity, ["schemaVersion","product","repository","version","appIdentifier","executable","dataNamespace","targets","publication","artifactExtensions"]) ||
      identity.schemaVersion !== 1 || identity.product !== "PIXH" || identity.repository !== "ojbkxc/PIXH" ||
      identity.appIdentifier !== "com.ojbkxc.pixh" || identity.executable !== "pixh" || identity.dataNamespace !== "PIXH") fail("identity-mismatch");
  if (typeof identity.version !== "string" || !versionPattern.test(identity.version) ||
      identity.version === "0.0.0" || identity.version.split(".").some(n => Number(n) > 65535)) fail("invalid-version");
  if (!Array.isArray(identity.targets) || JSON.stringify(identity.targets) !== JSON.stringify(targets)) fail("target-mismatch");
  if (!keys(identity.artifactExtensions, targets) ||
      !targets.every(t => {
        const ext = identity.artifactExtensions[t];
        return t.startsWith("windows-") ? ext === "exe" || ext === "msi" : t.startsWith("linux-") ? ext === "deb" : ext === "dmg";
      })) fail("artifact-format-mismatch");
  const p = identity.publication;
  if (!keys(p, ["state","updateEndpoint","updaterPublicKey","signingEnabled"]) ||
      p.state !== "disabled" || p.updateEndpoint !== null || p.updaterPublicKey !== null || p.signingEnabled !== false) fail("publication-not-disabled");
  return { version: identity.version, tag: "v" + identity.version, targets: [...targets], publication: "disabled" };
}

// A local candidate record has only build provenance, never acceptance or signing claims.
// The nonzero asset size and SHA-256 are shape checks, not verification of real bytes.
export function validateCandidate(identity, candidate, expectedCommit) {
  const release = validateIdentity(identity);
  if (typeof expectedCommit !== "string" || !commitPattern.test(expectedCommit)) fail("invalid-expected-source");
  if (!keys(candidate, ["schemaVersion","version","tag","sourceCommit","target","asset","bytes","sha256"]) ||
      candidate.schemaVersion !== 1 || candidate.version !== release.version || candidate.tag !== release.tag ||
      candidate.sourceCommit !== expectedCommit || !release.targets.includes(candidate.target)) fail("candidate-identity-mismatch");
  if (candidate.asset !== `PIXH-${release.version}-${candidate.target}.${identity.artifactExtensions[candidate.target]}` ||
      !Number.isSafeInteger(candidate.bytes) || candidate.bytes <= 0 ||
      typeof candidate.sha256 !== "string" || !/^[a-f0-9]{64}$/.test(candidate.sha256)) fail("invalid-candidate-asset");
  return { status:"shape-checked-not-verified", target:candidate.target, publication:"disabled" };
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    if (process.argv.length !== 2) fail("unexpected-arguments");
    const identity = JSON.parse(readFileSync(new URL("./identity.json", import.meta.url), "utf8"));
    console.log(JSON.stringify(validateIdentity(identity)));
  } catch {
    console.error("invalid-or-unreadable-release-identity");
    process.exitCode = 1;
  }
}
