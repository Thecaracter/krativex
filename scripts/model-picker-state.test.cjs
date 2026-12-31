const test = require("node:test");
const assert = require("node:assert/strict");
const { applyModelRefresh } = require("../ui/model-picker-state.js");

test("failed refresh keeps the last exact model IDs and exposes an actionable error", () => {
  const previous = [{ id: "vendor/custom/model-v3", name: "Custom model" }];
  const state = applyModelRefresh(previous, { ok: false, error: new Error("Gateway timeout") });

  assert.equal(state.models, previous);
  assert.equal(state.models[0].id, "vendor/custom/model-v3");
  assert.equal(state.error, "Gateway timeout");
});

test("successful empty refresh clears stale models and the prior error", () => {
  const state = applyModelRefresh([{ id: "stale/model" }], { ok: true, models: [] });

  assert.deepEqual(state, { models: [], error: "" });
});

test("successful refresh replaces stale data and clears the prior error", () => {
  const state = applyModelRefresh(
    [{ id: "stale/model" }],
    { ok: true, models: [{ id: "openai/new-model", provider: "openai" }] }
  );

  assert.deepEqual(state, {
    models: [{ id: "openai/new-model", provider: "openai" }],
    error: ""
  });
});
