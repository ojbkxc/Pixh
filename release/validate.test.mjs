import { readFileSync } from "node:fs";
import { test } from "node:test";
import assert from "node:assert/strict";
import { validateIdentity, validateCandidate } from "./validate.mjs";
const identity = JSON.parse(readFileSync(new URL("./identity.json", import.meta.url), "utf8"));
const version = identity.version;
const tag = "v" + version;
const sourceCommit = "a".repeat(40);
const candidate = {
  schemaVersion:1,version,tag,sourceCommit,target:"windows-x64",
  asset:`Pixh-${version}-windows-x64.exe`,bytes:1,sha256:"b".repeat(64)
};
test("canonical planned release matches identity in Pixh, publication disabled", () => {
  assert.deepEqual(validateIdentity(identity), {
    version,tag,
    targets:["windows-x64","linux-x64","macos-x64","macos-arm64"],publication:"disabled"
  });
});
test("rejects foreign repo, identity, noncanonical versions and active publication", () => {
  for (const patch of [
    {repository:"ojbkxc/pi-agent-desktop"}, {appIdentifier:"other"},
    {product:"PIXH"}, {dataNamespace:"PIXH"},
    {version:"v1.0.1"}, {version:"01.0.1"}, {version:"1.0.65536"}, {version:"0.0.0"},
    {targets:["macos-x64"]}, {artifactExtensions:{}}, {artifactExtensions:{...identity.artifactExtensions,"windows-x64":"../exe"}}, {publication:{...identity.publication,signingEnabled:true}},
    {publication:{...identity.publication,updateEndpoint:"https://example.invalid/latest.json"}},
    {publication:{...identity.publication,updaterPublicKey:"not-a-public-key"}},
    {privateKey:"sentinel"}
  ]) assert.throws(() => validateIdentity({...identity,...patch}));
});
test("exact target record is only shape-checked", () => {
  assert.deepEqual(validateCandidate(identity,candidate,sourceCommit),
    {status:"shape-checked-not-verified",target:"windows-x64",publication:"disabled"});
});
test("rejects wrong source, version, tag, cross-architecture, filename traversal and claims", () => {
  for (const patch of [
    {sourceCommit:"b".repeat(40)}, {version:"1.0.0"}, {tag:"v1.0.1-windows-x64"},
    {target:"macos-arm64"}, {asset:`../Pixh-${version}-windows-x64.exe`}, {asset:`PIXH-${version}-windows-x64.exe`},
    {bytes:0}, {sha256:"not-a-hash"}, {accepted:true}, {signed:true}
  ]) assert.throws(() => validateCandidate(identity,{...candidate,...patch},sourceCommit));
  assert.throws(() => validateCandidate(identity,candidate,"main"));
});
