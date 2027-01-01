const test = require("node:test");
const assert = require("node:assert/strict");

global.window = global;
const { getState, poseForState, setState } = require("../ui/companion-3d.js");

test("companion maps chat states to deterministic poses", () => {
  assert.deepEqual(poseForState("idle", 1, false), { moving: false, bob: 0, yaw: 0 });
  assert.equal(poseForState("composing", 0, false).yaw, -0.12);
  assert.notEqual(poseForState("composing", 1, false).yaw, poseForState("composing", 2, false).yaw);
  assert.equal(poseForState("waiting", 0, false).moving, true);
  assert.equal(poseForState("generating", 0, false).moving, true);
  assert.equal(poseForState("success", 1, false).moving, false);
  assert.equal(poseForState("error", 1, false).moving, false);
  assert.equal(poseForState("cancelled", 1, false).moving, false);
});

test("reduced motion keeps the companion still for every chat state", () => {
  for (const state of ["idle", "composing", "waiting", "generating", "success", "error", "cancelled"]) {
    assert.deepEqual(poseForState(state, 2, true), { moving: false, bob: 0, yaw: 0 }, state);
  }
});

test("state setter exposes the actual chat state", () => {
  setState("cancelled");
  assert.equal(getState(), "cancelled");
});

test("active chat states animate while terminal states settle", () => {
  for (const state of ["composing", "waiting", "generating"]) {
    assert.equal(poseForState(state, 1, false).moving, true, state);
  }
  for (const state of ["idle", "success", "error", "cancelled"]) {
    assert.equal(poseForState(state, 1, false).moving, false, state);
  }
});
