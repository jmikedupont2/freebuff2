// ipfs-public — serve the published IPFS files from Cloudflare Workers assets.
// GET /ipfs/<cid> returns the file bytes with the published content type.
// With format=raw or Accept: application/vnd.ipld.raw it is a trustless raw
// gateway response (our files are raw CIDs, so the bytes are the block).
// GET / and /api/list return the list of published CIDs.
// CORS is open so browser IPFS clients and checkers can read blocks.
// The same Worker also serves the Kant relay under /relay/ (same origin as
// the loader and the IPFS files, so browsers need no cross-origin request).
import { handleRelay, Room } from "./relay.js";
export { Room };

// A warm isolate must not keep an old manifest after a new deploy.
const MANIFEST_TTL_MS = 15000;
const EMPTY_RAW_CID = "bafkqaaa";
const RAW_TYPE = "application/vnd.ipld.raw";
const CHAT_DEFAULT_RELAY = "/relay";
let manifestCache = null;
let manifestAt = 0;

// Disk-usage tile: the Worker instantiates the Rust/WASM module
// (/disk-usage.wasm) and uses it as the server-side renderer over the JSON
// snapshot (/disk-usage-data.json) produced by the native zos-disk-usage binary.
const DISK_USAGE_TTL_MS = 15000;
const duTextEncoder = new TextEncoder();
const duTextDecoder = new TextDecoder();
let duExports = null;
let duWasmPromise = null;
let duData = null;
let duDataAt = 0;

async function ensureDiskUsageWasm(env) {
  if (duExports) return duExports;
  if (!duWasmPromise) {
    duWasmPromise = (async () => {
      const res = await env.ASSETS.fetch("https://assets.local/disk-usage.wasm");
      if (!res.ok) throw new Error(`disk-usage.wasm missing (HTTP ${res.status})`);
      const { instance } = await WebAssembly.instantiate(await res.arrayBuffer(), {});
      duExports = instance.exports;
      return duExports;
    })();
  }
  try {
    return await duWasmPromise;
  } catch (err) {
    duWasmPromise = null;
    throw err;
  }
}

async function diskUsageData(env) {
  const now = Date.now();
  if (duData && now - duDataAt < DISK_USAGE_TTL_MS) return duData;
  const res = await env.ASSETS.fetch("https://assets.local/disk-usage-data.json");
  if (!res.ok) return new Uint8Array(0);
  duData = new Uint8Array(await res.arrayBuffer());
  duDataAt = now;
  return duData;
}

function duAlloc(ex, bytes) {
  const len = Math.max(bytes.length, 1);
  const ptr = Number(ex.disk_usage_alloc(len));
  new Uint8Array(ex.memory.buffer, ptr, bytes.length).set(bytes);
  return [ptr, len];
}

function duRead(ex, ptr) {
  if (!ptr) return "";
  const total = Number(new DataView(ex.memory.buffer).getBigUint64(ptr, true));
  const payloadLen = Math.max(total - 8, 0);
  const text = duTextDecoder.decode(new Uint8Array(ex.memory.buffer, ptr + 8, payloadLen));
  ex.disk_usage_free(ptr, total);
  return text;
}

async function diskUsageTile(request, env, url) {
  try {
    const ex = await ensureDiskUsageWasm(env);
    const dataBytes = await diskUsageData(env);
    const reqBytes = duTextEncoder.encode(JSON.stringify({
      query: {
        q: url.searchParams.get("q") || "",
        tab: url.searchParams.get("tab") || "all",
        fresh: url.searchParams.get("fresh") || "",
      },
    }));
    const [rp, rAlloc] = duAlloc(ex, reqBytes);
    const [dp, dAlloc] = duAlloc(ex, dataBytes);
    const out = duRead(ex, ex.disk_usage_response(rp, reqBytes.length, dp, dataBytes.length));
    ex.disk_usage_free(rp, rAlloc);
    ex.disk_usage_free(dp, dAlloc);
    const parsed = JSON.parse(out);
    const h = cors(new Headers(parsed.headers || {}));
    h.set("Content-Type", parsed.content_type || "text/html; charset=utf-8");
    h.set("Cache-Control", "no-cache");
    return new Response(request.method === "HEAD" ? null : (parsed.body || ""), {
      status: parsed.status || 200,
      headers: h,
    });
  } catch (err) {
    // Workers disallows dynamic WebAssembly code generation in some runtimes.
    // Fall back to the static page, which renders the same Rust/WASM module in
    // the browser from /disk-usage-data.json.
    const fallback = await env.ASSETS.fetch(new Request(new URL("/disk-usage.html", url.origin).toString()));
    if (fallback.ok) {
      const h = cors(new Headers({ "Content-Type": "text/html; charset=utf-8", "Cache-Control": "no-cache" }));
      return new Response(request.method === "HEAD" ? null : fallback.body, { status: 200, headers: h });
    }
    return new Response(`disk usage tile failed: ${err}\n`, {
      status: 500,
      headers: cors(new Headers({ "Content-Type": "text/plain; charset=utf-8", "Cache-Control": "no-cache" })),
    });
  }
}

async function manifest(env) {
  const now = Date.now();
  if (manifestCache && now - manifestAt < MANIFEST_TTL_MS) return manifestCache;
  const res = await env.ASSETS.fetch("https://assets.local/manifest.json");
  if (!res.ok) return manifestCache || {};
  manifestCache = await res.json();
  manifestAt = now;
  return manifestCache;
}

function cors(headers) {
  headers.set("Access-Control-Allow-Origin", "*");
  headers.set("Access-Control-Allow-Methods", "GET, HEAD, OPTIONS");
  headers.set("Access-Control-Allow-Headers", "Accept, Range, Content-Type");
  headers.set("Access-Control-Expose-Headers", "Content-Length, Content-Range, ETag, X-Ipfs-Roots, X-Ipfs-Sha256, X-Ipfs-Cid, X-Ipfs-Bytes");
  return headers;
}

function json(status, obj) {
  return Response.json(obj, { status, headers: cors(new Headers({ "Cache-Control": "no-store" })) });
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (url.pathname === "/relay" || url.pathname.startsWith("/relay/")) {
      return handleRelay(request, env);
    }
    if (url.pathname === "/favicon.ico") {
      return new Response(null, { status: 204, headers: cors(new Headers({ "Cache-Control": "public, max-age=86400" })) });
    }
    if (request.method === "OPTIONS") {
      return new Response(null, { status: 204, headers: cors(new Headers({ "Access-Control-Max-Age": "86400" })) });
    }
    if (request.method !== "GET" && request.method !== "HEAD") {
      return new Response("method not allowed\n", {
        status: 405,
        headers: cors(new Headers({ "Content-Type": "text/plain" })),
      });
    }
    if (url.pathname === "/chat" || url.pathname === "/chat/" || url.pathname === "/chat.html") {
      const res = await env.ASSETS.fetch(new Request(new URL("/chat.html", url.origin).toString()));
      if (!res.ok) {
        return new Response("chat asset missing\n", { status: 404, headers: cors(new Headers({ "Content-Type": "text/plain" })) });
      }
      let body = await res.text();
      body = body.replace('window.CHAT_DEFAULT_RELAY = "__DEFAULT_RELAY__";', `window.CHAT_DEFAULT_RELAY = "${CHAT_DEFAULT_RELAY}";`);
      const h = cors(new Headers({ "Content-Type": "text/html; charset=utf-8", "Cache-Control": "no-cache" }));
      return new Response(request.method === "HEAD" ? null : body, { status: 200, headers: h });
    }
    if (url.pathname === "/chat.js" || url.pathname === "/ipfs-core.wasm") {
      const assetPath = url.pathname;
      const res = await env.ASSETS.fetch(new Request(new URL(assetPath, url.origin).toString()));
      if (!res.ok) {
        return new Response("chat asset missing\n", { status: 404, headers: cors(new Headers({ "Content-Type": "text/plain" })) });
      }
      const h = cors(new Headers(res.headers));
      h.set("Content-Type", assetPath.endsWith(".wasm") ? "application/wasm" : "text/javascript; charset=utf-8");
      h.set("Cache-Control", "no-cache");
      return new Response(request.method === "HEAD" ? null : res.body, { status: 200, headers: h });
    }
    if (url.pathname === "/tile/disk-usage" || url.pathname === "/tile/disk-usage/") {
      return diskUsageTile(request, env, url);
    }
    if (
      url.pathname === "/disk-usage" || url.pathname === "/disk-usage/" ||
      url.pathname === "/disk-usage.html" || url.pathname === "/disk-usage.js" ||
      url.pathname === "/disk-usage.wasm" || url.pathname === "/disk-usage-data.json"
    ) {
      const assetPath = url.pathname === "/disk-usage" || url.pathname === "/disk-usage/" ? "/disk-usage.html" : url.pathname;
      const res = await env.ASSETS.fetch(new Request(new URL(assetPath, url.origin).toString()));
      if (!res.ok) {
        return new Response("disk usage asset missing\n", { status: 404, headers: cors(new Headers({ "Content-Type": "text/plain" })) });
      }
      const h = cors(new Headers(res.headers));
      h.set(
        "Content-Type",
        assetPath.endsWith(".wasm") ? "application/wasm" :
          assetPath.endsWith(".js") ? "text/javascript; charset=utf-8" :
            assetPath.endsWith(".json") ? "application/json; charset=utf-8" : "text/html; charset=utf-8"
      );
      h.set("Cache-Control", assetPath.endsWith(".json") ? "no-store" : "no-cache");
      return new Response(request.method === "HEAD" ? null : res.body, { status: 200, headers: h });
    }
    if (url.pathname === "/tiles" || url.pathname === "/tiles/" || url.pathname === "/tiles.html") {
      const res = await env.ASSETS.fetch(new Request(new URL("/paste-tiles/index.html", url.origin).toString()));
      if (!res.ok) {
        return new Response("paste tile index missing\n", { status: 404, headers: cors(new Headers({ "Content-Type": "text/plain" })) });
      }
      const h = cors(new Headers(res.headers));
      h.set("Content-Type", "text/html; charset=utf-8");
      h.set("Cache-Control", "no-cache");
      return new Response(request.method === "HEAD" ? null : res.body, { status: 200, headers: h });
    }
    const pasteTile = url.pathname.match(/^\/(?:tile|tiles)\/([a-z0-9][a-z0-9-]{0,62})(?:\/(index\.html|tile\.json|report\.md))?\/?$/);
    if (pasteTile) {
      const slug = pasteTile[1];
      const file = pasteTile[2] || "index.html";
      const res = await env.ASSETS.fetch(new Request(new URL(`/paste-tiles/${slug}/${file}`, url.origin).toString()));
      if (!res.ok) {
        return new Response("paste tile not found\n", { status: 404, headers: cors(new Headers({ "Content-Type": "text/plain" })) });
      }
      const h = cors(new Headers(res.headers));
      h.set("Content-Type", file.endsWith(".json") ? "application/json; charset=utf-8" : file.endsWith(".md") ? "text/markdown; charset=utf-8" : "text/html; charset=utf-8");
      h.set("Cache-Control", "no-cache");
      return new Response(request.method === "HEAD" ? null : res.body, { status: 200, headers: h });
    }
    if (url.pathname === "/paste-tiles.json") {
      const res = await env.ASSETS.fetch(new Request(new URL("/paste-tiles.json", url.origin).toString()));
      if (!res.ok) {
        return new Response("paste tile index missing\n", { status: 404, headers: cors(new Headers({ "Content-Type": "text/plain" })) });
      }
      const h = cors(new Headers(res.headers));
      h.set("Content-Type", "application/json; charset=utf-8");
      h.set("Cache-Control", "no-store");
      return new Response(request.method === "HEAD" ? null : res.body, { status: 200, headers: h });
    }
    if (url.pathname === "/repo-manager" || url.pathname === "/repo-manager/" || url.pathname === "/repo-manager.html") {
      const res = await env.ASSETS.fetch(new Request(new URL("/repo-manager.html", url.origin).toString()));
      if (!res.ok) {
        return new Response("repo manager page missing\n", { status: 404, headers: cors(new Headers({ "Content-Type": "text/plain" })) });
      }
      const h = cors(new Headers(res.headers));
      h.set("Content-Type", "text/html; charset=utf-8");
      h.set("Cache-Control", "no-cache");
      return new Response(request.method === "HEAD" ? null : res.body, { status: 200, headers: h });
    }
    if (url.pathname === "/REPO_MANAGER.md") {
      const res = await env.ASSETS.fetch(new Request(new URL("/REPO_MANAGER.md", url.origin).toString()));
      if (!res.ok) {
        return new Response("repo manager docs missing\n", { status: 404, headers: cors(new Headers({ "Content-Type": "text/plain" })) });
      }
      const h = cors(new Headers(res.headers));
      h.set("Content-Type", "text/markdown; charset=utf-8");
      h.set("Cache-Control", "no-cache");
      return new Response(request.method === "HEAD" ? null : res.body, { status: 200, headers: h });
    }
    if (url.pathname === "/selfhost" || url.pathname === "/selfhost.html" || url.pathname === "/app") {
      const res = await env.ASSETS.fetch(new Request(new URL("/selfhost.html", url.origin).toString()));
      if (!res.ok) {
        return new Response("selfhost asset missing\n", { status: 404, headers: cors(new Headers({ "Content-Type": "text/plain" })) });
      }
      const h = cors(new Headers(res.headers));
      h.set("Content-Type", "text/html; charset=utf-8");
      h.set("Cache-Control", "no-cache");
      return new Response(request.method === "HEAD" ? null : res.body, { status: 200, headers: h });
    }
    if (url.pathname === "/selfhost.js" || url.pathname === "/selfhost-data.json") {
      const assetPath = url.pathname;
      const res = await env.ASSETS.fetch(new Request(new URL(assetPath, url.origin).toString()));
      if (!res.ok) {
        return new Response("selfhost asset missing\n", { status: 404, headers: cors(new Headers({ "Content-Type": "text/plain" })) });
      }
      const h = cors(new Headers(res.headers));
      h.set("Content-Type", assetPath.endsWith(".json") ? "application/json; charset=utf-8" : "text/javascript; charset=utf-8");
      h.set("Cache-Control", "no-cache");
      return new Response(request.method === "HEAD" ? null : res.body, { status: 200, headers: h });
    }
    if (url.pathname.startsWith("/selfhost-files/")) {
      const name = url.pathname.slice("/selfhost-files/".length);
      if (!name || name.includes("..") || !/^[A-Za-z0-9._-]+$/.test(name)) {
        return new Response("selfhost file not found\n", { status: 404, headers: cors(new Headers({ "Content-Type": "text/plain" })) });
      }
      const res = await env.ASSETS.fetch(new Request(new URL(`/selfhost-files/${name}`, url.origin).toString()));
      if (!res.ok) {
        return new Response("selfhost file missing\n", { status: 404, headers: cors(new Headers({ "Content-Type": "text/plain" })) });
      }
      const h = cors(new Headers(res.headers));
      h.set("Content-Type", name.endsWith(".gz") ? "application/gzip" : name.endsWith(".md") ? "text/markdown; charset=utf-8" : "application/octet-stream");
      h.set("Cache-Control", "public, max-age=3600");
      return new Response(request.method === "HEAD" ? null : res.body, { status: 200, headers: h });
    }
    if (url.pathname === "/loader-sw.js") {
      const res = await env.ASSETS.fetch(new Request(new URL("/loader-sw.js", url.origin).toString()));
      if (!res.ok) {
        return new Response("loader-sw asset missing\n", { status: 404, headers: cors(new Headers({ "Content-Type": "text/plain" })) });
      }
      const h = cors(new Headers(res.headers));
      h.set("Content-Type", "text/javascript; charset=utf-8");
      h.set("Cache-Control", "no-cache");
      return new Response(request.method === "HEAD" ? null : res.body, { status: 200, headers: h });
    }
    if (url.pathname === "/loader" || url.pathname === "/loader/" || url.pathname === "/loader.html" || url.pathname === "/loader.js") {
      const assetPath = url.pathname.endsWith(".js") ? "/loader.js" : "/loader.html";
      const res = await env.ASSETS.fetch(new Request(new URL(assetPath, url.origin).toString()));
      if (!res.ok) {
        return new Response("loader asset missing\n", { status: 404, headers: cors(new Headers({ "Content-Type": "text/plain" })) });
      }
      const h = cors(new Headers(res.headers));
      h.set("Content-Type", assetPath.endsWith(".js") ? "text/javascript; charset=utf-8" : "text/html; charset=utf-8");
      h.set("Cache-Control", "no-cache");
      return new Response(request.method === "HEAD" ? null : res.body, { status: 200, headers: h });
    }
    if (url.pathname === "/aggregator" || url.pathname === "/aggregator/" || url.pathname === "/index.html") {
      const res = await env.ASSETS.fetch(new Request(new URL("/aggregator.html", url.origin).toString()));
      if (!res.ok) {
        return new Response("aggregator asset missing\n", { status: 404, headers: cors(new Headers({ "Content-Type": "text/plain" })) });
      }
      const h = cors(new Headers(res.headers));
      h.set("Content-Type", "text/html; charset=utf-8");
      h.set("Cache-Control", "no-cache");
      return new Response(request.method === "HEAD" ? null : res.body, { status: 200, headers: h });
    }
    if (url.pathname === "/report" || url.pathname === "/report/" || url.pathname === "/report.html") {
      const res = await env.ASSETS.fetch(new Request(new URL("/report.html", url.origin).toString()));
      if (!res.ok) {
        return new Response("deployment report asset missing\n", { status: 404, headers: cors(new Headers({ "Content-Type": "text/plain" })) });
      }
      const h = cors(new Headers(res.headers));
      h.set("Content-Type", "text/html; charset=utf-8");
      h.set("Cache-Control", "no-cache");
      return new Response(request.method === "HEAD" ? null : res.body, { status: 200, headers: h });
    }
    if (url.pathname === "/artifacts.json" || url.pathname === "/api/artifacts") {
      const res = await env.ASSETS.fetch(new Request(new URL("/artifacts.json", url.origin).toString()));
      if (!res.ok) {
        return new Response("artifacts registry missing\n", { status: 404, headers: cors(new Headers({ "Content-Type": "text/plain" })) });
      }
      const h = cors(new Headers(res.headers));
      h.set("Content-Type", "application/json; charset=utf-8");
      h.set("Cache-Control", "no-store");
      return new Response(request.method === "HEAD" ? null : res.body, { status: 200, headers: h });
    }
    if (url.pathname.startsWith("/nix/")) {
      const nixName = url.pathname.slice("/nix/".length);
      if (!/^[A-Za-z0-9._-]+\.nix$/.test(nixName)) {
        return new Response("nix file not found\n", { status: 404, headers: cors(new Headers({ "Content-Type": "text/plain" })) });
      }
      const res = await env.ASSETS.fetch(new Request(new URL(`/nix/${nixName}`, url.origin).toString()));
      if (!res.ok) {
        return new Response("nix asset missing\n", { status: 404, headers: cors(new Headers({ "Content-Type": "text/plain" })) });
      }
      const h = cors(new Headers(res.headers));
      h.set("Content-Type", "text/plain; charset=utf-8");
      h.set("Cache-Control", "no-cache");
      return new Response(request.method === "HEAD" ? null : res.body, { status: 200, headers: h });
    }
    if (url.pathname === "/" || url.pathname === "/api/list") {
      const man = await manifest(env);
      const cids = Object.keys(man);
      return Response.json(
        { service: "zos ipfs public", count: cids.length, cids },
        { headers: cors(new Headers({ "Cache-Control": "no-store" })) }
      );
    }
    const m = url.pathname.match(/^\/ipfs\/([A-Za-z0-9]+)\/?$/);
    if (!m) {
      return new Response("not found: GET /ipfs/<cid>\n", {
        status: 404,
        headers: cors(new Headers({ "Content-Type": "text/plain" })),
      });
    }
    const cid = m[1];
    const wantsRaw =
      url.searchParams.get("format") === "raw" ||
      (request.headers.get("Accept") || "").includes(RAW_TYPE);
    if (cid === EMPTY_RAW_CID) {
      const h = cors(new Headers({ "Content-Type": RAW_TYPE, "Cache-Control": "public, max-age=31536000, immutable", "X-Ipfs-Roots": cid, "ETag": `"${cid}"` }));
      return new Response(request.method === "HEAD" ? null : new Uint8Array(0), { status: 200, headers: h });
    }
    const man = await manifest(env);
    const meta = man[cid];
    if (!meta) {
      return json(404, { error: "cid is not published here", cid });
    }
    const res = await env.ASSETS.fetch(new Request(new URL(`/files/${cid}`, url.origin).toString()));
    if (!res.ok) {
      return json(500, { error: "published but file missing in assets", cid });
    }
    const h = cors(new Headers());
    h.set("Content-Type", wantsRaw ? RAW_TYPE : (meta.type || "application/octet-stream"));
    h.set("Content-Length", String(meta.bytes));
    h.set("Cache-Control", "public, max-age=31536000, immutable");
    h.set("ETag", `"${cid}"`);
    h.set("X-Ipfs-Roots", cid);
    h.set("X-Ipfs-Cid", cid);
    h.set("X-Ipfs-Bytes", String(meta.bytes));
    h.set("X-Content-Type-Options", "nosniff");
    if (meta.sha256) h.set("X-Ipfs-Sha256", meta.sha256);
    return new Response(request.method === "HEAD" ? null : res.body, { status: 200, headers: h });
  },
};
