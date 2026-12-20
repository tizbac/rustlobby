// Shared content script source (copied to chromium/firefox).
(function () {
  const api = globalThis.browser || globalThis.chrome;
  if (!api || !api.runtime) return;
  const PAGE_SOURCE = "rustlobby-page";
  const EXT_SOURCE = "rustlobby-extension";
  window.addEventListener("message", (event) => {
    if (event.source !== window) return;
    const data = event.data;
    if (!data || data.source !== PAGE_SOURCE || typeof data.payload !== "string") return;
    let parsed;
    try { parsed = JSON.parse(data.payload); } catch (_) { return; }
    if (parsed && parsed.kind === "ping") {
      window.postMessage({ source: EXT_SOURCE, payload: JSON.stringify({ kind: "bridge_pong" }) }, "*");
      return;
    }
    try { api.runtime.sendMessage({ source: PAGE_SOURCE, payload: parsed }); } catch (_) {}
  });
  api.runtime.onMessage.addListener((msg) => {
    if (!msg || msg.source !== "rustlobby-bg") return;
    window.postMessage({ source: EXT_SOURCE, payload: JSON.stringify(msg.payload) }, "*");
  });
  // Let pages that load later know the extension is present.
  window.postMessage({ source: EXT_SOURCE, payload: JSON.stringify({ kind: "bridge_ready" }) }, "*");
})();
