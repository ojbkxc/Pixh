// Executed in a temporary directory with a separate copy of Pixh's state module.
import assert from "node:assert/strict";
import {SessionManager} from "@earendil-works/pi-coding-agent";
import {piSessionPreview} from "./state.mjs";

const session = SessionManager.inMemory();
const message = content => session.appendMessage({role:"user",content,timestamp:Date.now()});
const root = message("shared");
session.appendModelChange("fixture","test");
const first = message([{type:"text",text:"left"}]);
session.branch(root);
const second = message("right");
const summary = session.appendCompaction("summary",second,42);
const file = [session.getHeader(), ...session.getEntries()].map(row=>JSON.stringify(row)).join("\n");
const projection = piSessionPreview(file);
assert.ok(projection,"Pixh could not read the upstream session");
assert.deepEqual(projection.leaves,[first,summary]);
assert.deepEqual(projection.branch(first).map(row=>row.body),["shared","left"]);
assert.deepEqual(projection.branch(summary).map(row=>row.body),["shared","right","summary"]);
console.log("Verified pi session format",session.getHeader().version,"including forks and compaction");
