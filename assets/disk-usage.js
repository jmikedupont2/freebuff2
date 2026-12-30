// Cloudflare static client for the Rust/WASM disk-usage tile.
// Loads `disk-usage.wasm` (the same module the Worker instantiates) and
// renders the page in the browser from the JSON snapshot `disk-usage-data.json`.
// The native `zos-disk-usage` binary/plugin queries Postgres and makes that snapshot.
(function () {
  "use strict";

  const textEncoder = new TextEncoder();
  const textDecoder = new TextDecoder();
  const core = { exports: null, promise: null };
  const WASM_URL =
    (typeof window !== "undefined" && window.DISK_USAGE_WASM) || "/disk-usage.wasm";
  const DATA_URL =
    (typeof window !== "undefined" && window.DISK_USAGE_DATA) || "/disk-usage-data.json";

  async function ensureWasm() {
    if (core.exports) return core.exports;
    if (!core.promise) {
      core.promise = (async () => {
        const res = await fetch(WASM_URL);
        if (!res.ok) throw new Error(`cannot load ${WASM_URL} (HTTP ${res.status})`);
        const { instance } = await WebAssembly.instantiate(await res.arrayBuffer(), {});
        core.exports = instance.exports;
        return core.exports;
      })();
    }
    return core.promise;
  }

  function alloc(ex, bytes) {
    const len = Math.max(bytes.length, 1);
    const ptr = Number(ex.disk_usage_alloc(len));
    new Uint8Array(ex.memory.buffer, ptr, bytes.length).set(bytes);
    return [ptr, len];
  }

  function freeInput(ex, ptr, allocLen) {
    ex.disk_usage_free(ptr, allocLen);
  }

  function readResult(ex, ptr) {
    if (!ptr) return "";
    const total = Number(new DataView(ex.memory.buffer).getBigUint64(ptr, true));
    const payloadLen = Math.max(total - 8, 0);
    const text = textDecoder.decode(new Uint8Array(ex.memory.buffer, ptr + 8, payloadLen));
    ex.disk_usage_free(ptr, total);
    return text;
  }

  async function renderFromSnapshot(dataText, q, tab) {
    const ex = await ensureWasm();
    const dataBytes = textEncoder.encode(String(dataText));
    const qBytes = textEncoder.encode(String(q || ""));
    const tabBytes = textEncoder.encode(String(tab || "all"));
    const [dp, dAlloc] = alloc(ex, dataBytes);
    const [qp, qAlloc] = alloc(ex, qBytes);
    const [tp, tAlloc] = alloc(ex, tabBytes);
    const out = readResult(
      ex,
      ex.disk_usage_render(dp, dataBytes.length, qp, qBytes.length, tp, tabBytes.length)
    );
    freeInput(ex, dp, dAlloc);
    freeInput(ex, qp, qAlloc);
    freeInput(ex, tp, tAlloc);
    return out;
  }

  async function responseFromSnapshot(requestText, dataText) {
    const ex = await ensureWasm();
    const reqBytes = textEncoder.encode(String(requestText));
    const dataBytes = textEncoder.encode(String(dataText || ""));
    const [rp, rAlloc] = alloc(ex, reqBytes);
    const [dp, dAlloc] = alloc(ex, dataBytes);
    const out = readResult(
      ex,
      ex.disk_usage_response(rp, reqBytes.length, dp, dataBytes.length)
    );
    freeInput(ex, rp, rAlloc);
    freeInput(ex, dp, dAlloc);
    if (!out) return null;
    try { return JSON.parse(out); } catch { return null; }
  }

  async function boot() {
    const params = new URLSearchParams(window.location.search);
    const q = params.get("q") || "";
    let tab = params.get("tab") || "all";
    if (tab === "git") tab = "projects";
    const fresh = ["1", "true", "yes", "on"].includes((params.get("fresh") || "").toLowerCase());
    const url = fresh ? `${DATA_URL}${DATA_URL.includes("?") ? "&" : "?"}t=${Date.now()}` : DATA_URL;
    const dataRes = await fetch(url, { cache: "no-store" });
    if (!dataRes.ok) throw new Error(`cannot load ${url} (HTTP ${dataRes.status})`);
    const dataText = await dataRes.text();
    const html = await renderFromSnapshot(dataText, q, tab);
    document.open();
    document.write(html);
    document.close();
  }

  if (typeof module !== "undefined" && module.exports) {
    module.exports = { ensureWasm, renderFromSnapshot, responseFromSnapshot };
  }
  if (typeof document === "undefined") return;
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", () => boot().catch(showError));
  } else {
    boot().catch(showError);
  }
  function showError(err) {
    document.body.replaceChildren();
    const p = document.createElement("p");
    p.textContent = `disk usage tile failed: ${err}`;
    document.body.append(p);
  }
})();
