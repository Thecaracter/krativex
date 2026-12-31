(function (root) {
  function createModelPickerRefreshController({
    document,
    isOpen,
    isModelTab,
    refresh,
    render,
    intervalMs = 15000,
    setIntervalFn = setInterval,
    clearIntervalFn = clearInterval,
  }) {
    let active = false;
    let inFlight = false;
    let generation = 0;
    let timer = null;

    function canRefresh() {
      return active && !document.hidden && isOpen() && isModelTab();
    }

    async function refreshNow() {
      if (!canRefresh() || inFlight) return;
      inFlight = true;
      const currentGeneration = generation;
      try {
        await refresh();
        if (currentGeneration === generation && canRefresh()) render();
      } finally {
        inFlight = false;
      }
    }

    function onVisibilityChange() {
      if (!document.hidden) void refreshNow();
    }

    return {
      start() {
        if (active) return;
        active = true;
        generation += 1;
        document.addEventListener("visibilitychange", onVisibilityChange);
        timer = setIntervalFn(() => { void refreshNow(); }, intervalMs);
      },
      stop() {
        if (!active) return;
        active = false;
        generation += 1;
        document.removeEventListener("visibilitychange", onVisibilityChange);
        if (timer !== null) clearIntervalFn(timer);
        timer = null;
      },
      refreshNow,
    };
  }

  root.ModelPickerRefresh = { createModelPickerRefreshController };
  if (typeof module !== "undefined" && module.exports) {
    module.exports = { createModelPickerRefreshController };
  }
})(globalThis);
