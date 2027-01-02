import test from "node:test";
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
const read = path => readFileSync(new URL(path, import.meta.url), "utf8");
test("explicit C5 project worker ACL is main-only and absent from ordinary overlay", () => {
  const capability = JSON.parse(read("./src-tauri/capabilities/pixh-project-worker-product.json"));
  const ordinary = JSON.parse(read("./src-tauri/tauri.project-product-overlay.json"));
  const worker = JSON.parse(read("./src-tauri/tauri.project-worker-product-overlay.json"));
  assert.deepEqual(capability.windows, ["main"]);
  assert.deepEqual(capability.permissions, [
    "allow-get-project-task-setup","allow-send-project-task","allow-cancel-project-task",
    "allow-read-project-task-status","allow-read-project-task-result",
    "allow-read-project-task-link","allow-review-project-task-result"
  ]);
  assert.deepEqual(worker.build, ordinary.build);
  assert.deepEqual(worker.app.security.capabilities,
    [...ordinary.app.security.capabilities, capability.identifier]);
  assert.ok(!ordinary.app.security.capabilities.includes(capability.identifier));
  const build=read("./src-tauri/build.rs"), main=read("./src-tauri/src/main.rs");
  assert.match(build,/CARGO_FEATURE_NATIVE_PROJECT_WORKER_PRODUCT/);
  assert.match(build,/include_str!\("tauri.project-worker-product-overlay.json"\)/);
  assert.match(main,/command === 'send_project_task' \? \['workspaceId','workspaceEpoch','expectedRevision','taskId'\]/);
  assert.match(main,/command === 'read_project_task_result' \? \['workspaceId','workspaceEpoch','expectedRevision','runId'\]/);
  const scope=main.slice(main.indexOf("fn project_worker_bridge("),main.indexOf("#[cfg(feature = \"native-smoke\")]",main.indexOf("fn project_worker_bridge(")));
  assert.match(scope,/command === 'read_project_task_link' \? \['workspaceId','workspaceEpoch','expectedRevision','taskId'\]/);
  assert.match(scope,/command === 'review_project_task_result' \? \['workspaceId','workspaceEpoch','expectedRevision','taskId','runId','resultId','decision'\]/);
  for(const forbidden of ["'approved'","'grantId'","'rootPath'","'credential'","'toolArguments'"]) assert.ok(!scope.includes(forbidden));
});
