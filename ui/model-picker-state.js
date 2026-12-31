(function (root) {
  "use strict";

  function applyModelRefresh(previousModels, result) {
    if (result && result.ok === true && Array.isArray(result.models)) {
      return { models: result.models, error: "" };
    }
    const error = result && result.error;
    return {
      models: Array.isArray(previousModels) ? previousModels : [],
      error: error && error.message ? error.message : String(error || "Daftar model gagal dimuat.")
    };
  }

  root.ModelPickerState = { applyModelRefresh };
  if (typeof module !== "undefined" && module.exports) {
    module.exports = { applyModelRefresh };
  }
})(globalThis);
