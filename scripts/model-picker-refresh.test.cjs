const test = require("node:test");
const assert = require("node:assert/strict");
const { createModelPickerRefreshController } = require("../ui/model-picker-refresh.js");

function harness() {
  const listeners = new Map();
  const timers = new Map();
  let nextTimer = 1;
  const document = {
    hidden: false,
    addEventListener(name, listener) { listeners.set(name, listener); },
    removeEventListener(name) { listeners.delete(name); },
  };
  const state = { open: true, modelTab: true, refreshes: 0, renders: 0 };
  const controller = createModelPickerRefreshController({
    document,
    isOpen: () => state.open,
    isModelTab: () => state.modelTab,
    refresh: async () => { state.refreshes += 1; },
    render: () => { state.renders += 1; },
    intervalMs: 12000,
    setIntervalFn(callback, delay) {
      assert.equal(delay, 12000);
      const id = nextTimer++;
      timers.set(id, callback);
      return id;
    },
    clearIntervalFn(id) { timers.delete(id); },
  });
  return {
    controller,
    document,
    state,
    tick() { for (const callback of [...timers.values()]) callback(); },
    visibilityChange() { listeners.get("visibilitychange")?.(); },
    timerCount() { return timers.size; },
    listenerCount() { return listeners.size; },
  };
}

test("refreshes and renders the open model picker periodically", async () => {
  const h = harness();
  h.controller.start();
  h.tick();
  await new Promise(setImmediate);
  assert.equal(h.state.refreshes, 1);
  assert.equal(h.state.renders, 1);
  h.controller.stop();
});

test("refreshes on app resume, but not while hidden, closed, or on the combo tab", async () => {
  const h = harness();
  h.controller.start();
  h.document.hidden = true;
  h.visibilityChange();
  h.tick();
  h.state.open = false;
  h.document.hidden = false;
  h.visibilityChange();
  h.state.open = true;
  h.state.modelTab = false;
  h.tick();
  assert.equal(h.state.refreshes, 0);
  h.state.modelTab = true;
  h.visibilityChange();
  await new Promise(setImmediate);
  assert.equal(h.state.refreshes, 1);
  assert.equal(h.state.renders, 1);
  h.controller.stop();
});

test("stopping the picker cancels its timer and prevents a late refresh render", async () => {
  let finishRefresh;
  const h = harness();
  const controller = createModelPickerRefreshController({
    document: h.document,
    isOpen: () => h.state.open,
    isModelTab: () => h.state.modelTab,
    refresh: () => new Promise((resolve) => { finishRefresh = resolve; }),
    render: () => { h.state.renders += 1; },
    setIntervalFn: (callback) => { h.callback = callback; return 1; },
    clearIntervalFn: () => { h.cleared = true; },
  });
  controller.start();
  const pending = controller.refreshNow();
  controller.stop();
  finishRefresh();
  await pending;
  assert.equal(h.state.renders, 0);
  assert.equal(h.cleared, true);
});

test("does not overlap a slow refresh", async () => {
  let finishRefresh;
  let refreshes = 0;
  const h = harness();
  const controller = createModelPickerRefreshController({
    document: h.document,
    isOpen: () => h.state.open,
    isModelTab: () => h.state.modelTab,
    refresh: () => { refreshes += 1; return new Promise((resolve) => { finishRefresh = resolve; }); },
    render() {},
    setIntervalFn: () => 1,
    clearIntervalFn() {},
  });
  controller.start();
  const first = controller.refreshNow();
  await controller.refreshNow();
  assert.equal(refreshes, 1);
  finishRefresh();
  await first;
  controller.stop();
});
