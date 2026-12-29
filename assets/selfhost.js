// selfhost.js — single-page self-hosted board for freebuff2.
//
// Static page state lives in localStorage and can be shared in the URL
// fragment. When a relay is configured it also syncs through the existing
// Kant relay HTTP API (/room/<room>): chat lines use the Rust/WASM kzchat
// protocol, while issues/comments/likes are JSON state events posted as lines.
// Nothing here needs a custom backend.
(function () {
  "use strict";

  const SCRIPT_SRC = (typeof document !== "undefined" && document.currentScript && document.currentScript.src) || "";
  const SCRIPT_BASE = SCRIPT_SRC ? new URL(".", SCRIPT_SRC).href : (typeof location !== "undefined" ? new URL("./", location.href).href : "");

  const LIMITS = {
    name: 64,
    issueTitle: 200,
    issueBody: 5000,
    commentBody: 3000,
    chatText: 4000,
  };
  const STORE_KEY = "freebuff2_selfhost_state_v1";
  const PROFILE_KEY = "freebuff2_selfhost_profile_v1";
  const REPO_PREFS_KEY = "freebuff2_selfhost_repo_prefs_v1";

  function str(value) {
    return typeof value === "string" ? value : value == null ? "" : String(value);
  }

  function cleanText(value, max) {
    return str(value).replace(/\u0000/g, "").trim().slice(0, max);
  }

  function num(value) {
    const n = Number(value);
    return Number.isFinite(n) && n > 0 ? n : 0;
  }

  function newId(prefix) {
    if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
      return `${prefix}-${crypto.randomUUID()}`;
    }
    return `${prefix}-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
  }

  function emptyDoc() {
    return { issues: {}, comments: {}, chat: {}, likes: {} };
  }

  function applyEvent(doc, event) {
    if (!event || event.fb2 !== 1 || typeof event.kind !== "string" || !event.value || typeof event.value !== "object") {
      return false;
    }
    const value = event.value;
    if (event.kind === "issue" || event.kind === "comment" || event.kind === "chat") {
      const id = str(value.id);
      if (!id) return false;
      const bucket = event.kind === "issue" ? doc.issues : event.kind === "comment" ? doc.comments : doc.chat;
      if (bucket[id]) return false;
      if (event.kind === "issue") {
        const title = cleanText(value.title, LIMITS.issueTitle);
        if (!title) return false;
        bucket[id] = {
          id,
          peer: cleanText(value.peer, 128),
          author: cleanText(value.author, LIMITS.name) || "guest",
          title,
          body: cleanText(value.body, LIMITS.issueBody),
          at: num(value.at),
        };
      } else if (event.kind === "comment") {
        const body = cleanText(value.body, LIMITS.commentBody);
        if (!body) return false;
        bucket[id] = {
          id,
          peer: cleanText(value.peer, 128),
          author: cleanText(value.author, LIMITS.name) || "guest",
          issueId: value.issueId ? cleanText(value.issueId, 128) : null,
          body,
          at: num(value.at),
        };
      } else {
        const text = cleanText(value.text, LIMITS.chatText);
        if (!text) return false;
        bucket[id] = {
          id,
          peer: cleanText(value.peer, 128),
          author: cleanText(value.author, LIMITS.name) || "guest",
          text,
          seq: str(value.seq),
          at: num(value.at),
        };
      }
      return true;
    }
    if (event.kind === "like") {
      const key = cleanText(value.key, 256);
      const peer = cleanText(value.peer, 128);
      if (!key || !peer) return false;
      const at = num(value.at);
      const on = Boolean(value.on);
      if (!doc.likes || typeof doc.likes !== "object") doc.likes = {};
      const target = doc.likes[key] || (doc.likes[key] = {});
      const prev = target[peer];
      if (prev && prev.at > at) return false;
      if (prev && prev.at === at && Boolean(prev.on) === on) return false;
      target[peer] = { on, at };
      return true;
    }
    return false;
  }

  function mergeDocs(target, source) {
    if (!source || typeof source !== "object") return false;
    let changed = false;
    for (const kind of ["issue", "comment", "chat"]) {
      const bucketName = kind === "issue" ? "issues" : kind === "comment" ? "comments" : "chat";
      const bucket = source[bucketName];
      if (!bucket || typeof bucket !== "object") continue;
      for (const value of Object.values(bucket)) {
        if (applyEvent(target, { fb2: 1, kind, value })) changed = true;
      }
    }
    if (source.likes && typeof source.likes === "object") {
      for (const [key, peers] of Object.entries(source.likes)) {
        if (!peers || typeof peers !== "object") continue;
        for (const [peer, rec] of Object.entries(peers)) {
          if (!rec || typeof rec !== "object") continue;
          if (applyEvent(target, { fb2: 1, kind: "like", value: { key, peer, on: Boolean(rec.on), at: num(rec.at) } })) {
            changed = true;
          }
        }
      }
    }
    return changed;
  }

  function bytesToB64url(bytes) {
    let binary = "";
    for (let i = 0; i < bytes.length; i += 0x8000) {
      binary += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
    }
    return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
  }

  function b64urlToBytes(text) {
    const padded = text.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - (text.length % 4)) % 4);
    const binary = atob(padded);
    const out = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i);
    return out;
  }

  async function encodeShare(payload) {
    const bytes = new TextEncoder().encode(JSON.stringify(payload));
    if (typeof CompressionStream !== "undefined") {
      try {
        const stream = new Blob([bytes]).stream().pipeThrough(new CompressionStream("deflate-raw"));
        const compressed = new Uint8Array(await new Response(stream).arrayBuffer());
        return "z." + bytesToB64url(compressed);
      } catch {}
    }
    return "j." + bytesToB64url(bytes);
  }

  async function decodeShare(text) {
    const dot = text.indexOf(".");
    const kind = dot > 0 ? text.slice(0, dot) : "j";
    const body = dot > 0 ? text.slice(dot + 1) : text;
    let bytes = b64urlToBytes(body);
    if (kind === "z") {
      if (typeof DecompressionStream === "undefined") throw new Error("this browser cannot decompress the shared state");
      const stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream("deflate-raw"));
      bytes = new Uint8Array(await new Response(stream).arrayBuffer());
    }
    return JSON.parse(new TextDecoder().decode(bytes));
  }

  // ---------------------------------------------------------- WASM protocol core

  const core = { exports: null, promise: null };
  const textEncoder = new TextEncoder();
  const textDecoder = new TextDecoder();

  async function ensureCore() {
    if (core.exports) return core.exports;
    if (!core.promise) {
      core.promise = (async () => {
        const url = SCRIPT_BASE + "ipfs-core.wasm";
        const res = await fetch(url);
        if (!res.ok) throw new Error(`cannot load ${url} (HTTP ${res.status})`);
        const { instance } = await WebAssembly.instantiate(await res.arrayBuffer(), {});
        core.exports = instance.exports;
        return core.exports;
      })();
    }
    return core.promise;
  }

  function alloc(ex, bytes) {
    const len = Math.max(bytes.length, 1);
    const ptr = Number(ex.core_alloc(len));
    new Uint8Array(ex.memory.buffer, ptr, bytes.length).set(bytes);
    return [ptr, len, bytes.length];
  }

  function readResult(ex, ptr) {
    if (!ptr) return "";
    const total = Number(new DataView(ex.memory.buffer).getBigUint64(ptr, true));
    const payloadLen = Math.max(total - 8, 0);
    const text = textDecoder.decode(new Uint8Array(ex.memory.buffer, ptr + 8, payloadLen));
    ex.core_free(ptr, total);
    return text;
  }

  async function coreEncodeChat(room, sender, seq, text) {
    const ex = await ensureCore();
    const roomBytes = textEncoder.encode(String(room));
    const senderBytes = textEncoder.encode(String(sender));
    const bodyBytes = textEncoder.encode(String(text));
    const [rp, rAlloc] = alloc(ex, roomBytes);
    const [sp, sAlloc] = alloc(ex, senderBytes);
    const [bp, bAlloc] = alloc(ex, bodyBytes);
    try {
      return readResult(ex, ex.core_encode_chat(rp, roomBytes.length, sp, senderBytes.length, BigInt(seq), bp, bodyBytes.length));
    } finally {
      ex.core_free(rp, rAlloc);
      ex.core_free(sp, sAlloc);
      ex.core_free(bp, bAlloc);
    }
  }

  async function coreParseRoomLine(line, room) {
    const ex = await ensureCore();
    const lineBytes = textEncoder.encode(String(line));
    const roomBytes = textEncoder.encode(String(room || ""));
    const [lp, lAlloc] = alloc(ex, lineBytes);
    const [rp, rAlloc] = alloc(ex, roomBytes);
    const out = readResult(ex, ex.core_parse_room_line(lp, lineBytes.length, rp, roomBytes.length));
    ex.core_free(lp, lAlloc);
    ex.core_free(rp, rAlloc);
    if (!out) return null;
    try { return JSON.parse(out); } catch { return null; }
  }

  if (typeof module !== "undefined" && module.exports) {
    module.exports = { emptyDoc, applyEvent, mergeDocs, encodeShare, decodeShare, cleanText, num };
  }
  if (typeof document === "undefined") return;

  // --------------------------------------------------------------------- state

  const $ = (id) => document.getElementById(id);
  const state = {
    data: null,
    dataError: "",
    doc: emptyDoc(),
    profile: { peer: newId("peer"), name: "" },
    relay: "",
    room: "",
    invite: "",
    cursor: 0,
    outbox: [],
    syncTimer: null,
    syncSession: 0,
    syncOn: false,
    syncFailures: 0,
    activeTab: "code",
    selectedFile: null,
    fileFilter: "",
  };
  let flushing = null;

  function el(tag, attrs = {}, ...children) {
    const node = document.createElement(tag);
    for (const [key, value] of Object.entries(attrs || {})) {
      if (value === null || value === undefined || value === false) continue;
      if (key === "class") node.className = value;
      else if (key === "text") node.textContent = value;
      else if (key.startsWith("on") && typeof value === "function") node.addEventListener(key.slice(2), value);
      else if (key === "disabled" || key === "hidden") node[key] = Boolean(value);
      else node.setAttribute(key, value === true ? "" : String(value));
    }
    for (const child of children.flat()) {
      if (child === null || child === undefined) continue;
      node.append(child instanceof Node ? child : document.createTextNode(String(child)));
    }
    return node;
  }

  // ------------------------------------------------------------ local repo manager

  const repoState = {
    loaded: false,
    loading: false,
    available: false,
    error: "",
    data: null,
    selected: null,
    busy: false,
    notice: "",
    actionError: "",
    patterns: "",
    minMb: 10,
    scan: null,
  };

  function loadRepoPrefs() {
    try {
      const raw = JSON.parse(localStorage.getItem(REPO_PREFS_KEY) || "null");
      if (raw && typeof raw === "object") {
        if (typeof raw.patterns === "string") repoState.patterns = raw.patterns;
        const mb = Number(raw.minMb);
        if (Number.isFinite(mb) && mb >= 0) repoState.minMb = mb;
      }
    } catch {}
  }

  function saveRepoPrefs() {
    try {
      localStorage.setItem(REPO_PREFS_KEY, JSON.stringify({ patterns: repoState.patterns, minMb: repoState.minMb }));
    } catch {}
  }

  function fmtBytes(value) {
    let n = Number(value) || 0;
    const units = ["B", "KiB", "MiB", "GiB", "TiB"];
    let unit = 0;
    while (n >= 1024 && unit < units.length - 1) { n /= 1024; unit += 1; }
    return `${unit ? n.toFixed(1) : Math.round(n)} ${units[unit]}`;
  }

  async function repoApi(path, options = {}) {
    const init = { cache: "no-store", ...options };
    if (options.body) init.headers = { "Content-Type": "application/json" };
    const res = await fetch("/api/repos" + path, init);
    let data = null;
    try { data = await res.json(); } catch {}
    if (!res.ok || !data || data.ok !== true) {
      throw new Error((data && data.error) || `repo API HTTP ${res.status}`);
    }
    return data;
  }

  function selectedRepo() {
    const repos = (repoState.data && Array.isArray(repoState.data.repos)) ? repoState.data.repos : [];
    return repos.find((repo) => repo.path === repoState.selected) || null;
  }

  function updateRepoInState(repo) {
    if (!repo || !repoState.data || !Array.isArray(repoState.data.repos)) return;
    repoState.data = {
      ...repoState.data,
      repos: repoState.data.repos.map((item) => item.path === repo.path ? repo : item),
    };
  }

  async function loadRepos() {
    if (repoState.loading) return;
    repoState.loading = true;
    repoState.actionError = "";
    repoState.scan = null;
    renderRepos();
    try {
      const data = await repoApi("");
      repoState.data = data;
      repoState.available = true;
      repoState.error = "";
      const repos = Array.isArray(data.repos) ? data.repos : [];
      if (!repoState.patterns.trim() && data.defaults && Array.isArray(data.defaults.prune_patterns)) {
        repoState.patterns = data.defaults.prune_patterns.join("\n");
      }
      if (!repoState.selected || !repos.some((repo) => repo.path === repoState.selected)) {
        repoState.selected = repos.length ? repos[0].path : null;
      }
    } catch (error) {
      repoState.available = false;
      repoState.error = error.message;
      repoState.data = null;
    }
    repoState.loaded = true;
    repoState.loading = false;
    renderRepos();
  }

  async function runRepoAction(path, payload, successMessage) {
    if (repoState.busy) return;
    repoState.busy = true;
    repoState.notice = "";
    repoState.actionError = "";
    renderRepos();
    try {
      const out = await repoApi(path, { method: "POST", body: JSON.stringify(payload) });
      if (out.repo && typeof out.repo === "object") updateRepoInState(out.repo);
      if (path === "/scan") {
        repoState.scan = out;
        repoState.notice = `Scanned ${Number(out.scanned || 0).toLocaleString()} ignored file(s): ${Number(out.total_matches || 0).toLocaleString()} match(es), ${fmtBytes(out.total_bytes)} total.`;
      } else if (path === "/prune") {
        repoState.scan = null;
        repoState.notice = out.output || "Pruned matching ignored files.";
      } else {
        repoState.notice = out.output || successMessage || "Done.";
      }
    } catch (error) {
      repoState.actionError = error.message;
    }
    repoState.busy = false;
    renderRepos();
  }

  function repoActionButton(label, cls, handler, disabled) {
    const btn = el("button", { type: "button", class: cls || "small secondary", disabled: Boolean(disabled || repoState.busy) }, label);
    btn.addEventListener("click", handler);
    return btn;
  }

  function renderRepos() {
    const box = $("repos-view");
    const status = $("repos-status");
    if (!box || !status) return;
    box.replaceChildren();
    if (!repoState.loaded) {
      status.textContent = repoState.loading ? "Loading local repositories…" : "Checking local repository backend…";
      return;
    }
    if (!repoState.available) {
      status.textContent = "Local repository backend not available on this origin.";
      const card = el("div", { class: "card" },
        el("h2", {}, "Repo management runs locally"),
        el("p", {}, "The Pages/Worker copy is static. Start the native server and open the board from it to fetch, measure, prune, and manage branches/worktrees:"),
        el("pre", {}, "tools/build-wasm.sh\ncargo build --release --bin ipfs-public\ntarget/release/ipfs-public serve --assets-dir cloudflare/assets --repos-dir ~/projects\n# open http://127.0.0.1:8788/selfhost"),
        el("p", { class: "muted" }, `Backend check: ${repoState.error || "unavailable"}`),
        el("div", { class: "actions" }, repoActionButton("Retry", "secondary", () => loadRepos())));
      box.append(card);
      return;
    }
    const data = repoState.data || {};
    const repos = Array.isArray(data.repos) ? data.repos : [];
    status.textContent = `${repos.length} repositor${repos.length === 1 ? "y" : "ies"} under local management · worktrees: ${str(data.worktrees_dir) || "—"}`;

    const toolbar = el("div", { class: "card" });
    toolbar.append(el("div", { class: "actions" },
      repoActionButton("Refresh repos", "secondary", () => loadRepos()),
      el("span", { class: "muted" }, "Local native server only. Mutations are same-origin and never delete tracked files.")));
    box.append(toolbar);

    if (!repos.length) {
      box.append(el("div", { class: "card" }, el("p", { class: "empty" }, "No git repositories found under the configured --repos-dir directories.")));
    }
    const grid = el("div", { class: "repo-grid" });
    for (const repo of repos) {
      const active = repo.path === repoState.selected;
      const dirty = Number(repo.dirty_count || 0);
      const card = el("button", { type: "button", class: "repo-card" + (active ? " active" : ""), title: repo.path },
        el("strong", {}, str(repo.name) || repo.path),
        el("span", { class: "meta" }, `${str(repo.branch) || "detached@" + str(repo.head)} · ${str(repo.head)}`),
        el("span", { class: "meta" }, `${dirty ? dirty + " dirty" : "clean"} · ${fmtBytes(repo.size_bytes)} · .git ${fmtBytes(repo.git_bytes)}`),
        el("span", { class: "meta" }, `${(repo.branches || []).length} branches · ${(repo.worktrees || []).length} worktrees`),
        el("span", { class: "meta" }, repo.path));
      card.addEventListener("click", () => {
        if (repoState.selected === repo.path) return;
        repoState.selected = repo.path;
        repoState.notice = "";
        repoState.actionError = "";
        repoState.scan = null;
        renderRepos();
      });
      grid.append(card);
    }
    if (repos.length) box.append(grid);

    const repo = selectedRepo();
    if (!repo) return;
    const dirtyCount = Number(repo.dirty_count || 0);

    if (repoState.notice) box.append(el("p", { class: "notice" }, repoState.notice));
    if (repoState.actionError) box.append(el("p", { class: "error" }, repoState.actionError));

    const headCard = el("div", { class: "card" });
    headCard.append(el("h2", {}, str(repo.name)));
    headCard.append(el("p", { class: "muted" }, `Path: ${repo.path}`));
    headCard.append(el("p", {}, "Branch: ", el("code", {}, str(repo.branch) || "detached"), " · HEAD ", el("code", {}, str(repo.head)), " · ", dirtyCount ? `${dirtyCount} dirty path(s)` : "clean"));
    headCard.append(el("div", { class: "actions" },
      repoActionButton("Fetch all + prune remotes", "", () => runRepoAction("/fetch", { repo: repo.path })),
      repoActionButton("Refresh repos", "secondary", () => loadRepos()),
      dirtyCount ? repoActionButton("Stash all dirty changes", "secondary", () => runRepoAction("/stash", { repo: repo.path, action: "push" })) : null));
    box.append(headCard);

    const dirtyCard = el("div", { class: "card" });
    dirtyCard.append(el("h2", {}, "Working tree"));
    if (dirtyCount) {
      dirtyCard.append(el("p", { class: "muted" }, `${dirtyCount} changed path(s). Stash to switch branches, or use Stash + switch on a branch below.`));
      const list = el("div", { class: "file-list", style: "max-height:260px" });
      for (const item of repo.dirty || []) {
        list.append(el("div", { class: "branch-row" }, el("code", {}, str(item.code) + " " + str(item.path))));
      }
      dirtyCard.append(list);
    } else {
      dirtyCard.append(el("p", { class: "muted" }, "Clean — no modified, staged, or untracked files."));
    }
    box.append(dirtyCard);

    const branchCard = el("div", { class: "card" });
    branchCard.append(el("h2", {}, `Branches (${(repo.branches || []).length})`));
    const branchList = el("div", {});
    for (const branch of repo.branches || []) {
      const row = el("div", { class: "branch-row" });
      const info = el("div", {});
      info.append(el("code", {}, str(branch.name)), " ", branch.current ? el("span", { class: "pill ok" }, "current") : null, " ",
        el("span", { class: "meta" }, `${str(branch.head)}${branch.upstream ? " → " + branch.upstream : ""}${branch.track ? " " + branch.track : ""}`));
      const actions = el("div", { class: "branch-actions" });
      if (!branch.current) {
        actions.append(repoActionButton("Switch", "small secondary", () => runRepoAction("/branches", { repo: repo.path, action: "switch", branch: branch.name })));
        if (dirtyCount) {
          actions.append(repoActionButton("Stash + switch", "small secondary", () => runRepoAction("/branches", { repo: repo.path, action: "switch", branch: branch.name, stash: true })));
        }
        actions.append(repoActionButton("Delete", "small danger", () => {
          if (window.confirm(`Delete local branch ${branch.name}? This uses git branch -d and refuses unmerged branches.`)) {
            runRepoAction("/branches", { repo: repo.path, action: "delete", branch: branch.name });
          }
        }));
      }
      row.append(info, actions);
      branchList.append(row);
    }
    branchCard.append(branchList);
    const createRow = el("div", { class: "inline-fields" });
    const newBranch = el("label", {}, "New branch from current HEAD", el("input", { placeholder: "feature/my-change", autocomplete: "off" }));
    const createBtn = el("button", { type: "button", disabled: repoState.busy }, "Create & switch");
    createBtn.addEventListener("click", () => {
      const branch = newBranch.querySelector("input").value.trim();
      if (!branch) return;
      runRepoAction("/branches", { repo: repo.path, action: "create", branch });
    });
    createRow.append(newBranch, createBtn);
    branchCard.append(createRow);
    const remoteBranches = Array.isArray(repo.remote_branches) ? repo.remote_branches : [];
    if (remoteBranches.length) {
      const details = el("details", {},
        el("summary", {}, `Remote branches (${remoteBranches.length})`),
        el("div", { class: "list" }, ...remoteBranches.slice(0, 80).map((b) => el("div", { class: "meta" }, `${str(b.name)} · ${str(b.head)}`))));
      branchCard.append(details);
    }
    box.append(branchCard);

    const stashCard = el("div", { class: "card" });
    stashCard.append(el("h2", {}, `Stashes (${(repo.stashes || []).length})`));
    if (!(repo.stashes || []).length) stashCard.append(el("p", { class: "muted" }, "No stashes."));
    for (const stash of repo.stashes || []) {
      const row = el("div", { class: "branch-row" });
      row.append(el("div", {}, el("code", {}, str(stash.ref)), " ", el("span", { class: "meta" }, `${str(stash.subject)} · ${str(stash.when)}`)),
        el("div", { class: "branch-actions" },
          repoActionButton("Pop", "small secondary", () => runRepoAction("/stash", { repo: repo.path, action: "pop", index: stash.index })),
          repoActionButton("Drop", "small danger", () => {
            if (window.confirm(`Drop ${stash.ref}?`)) runRepoAction("/stash", { repo: repo.path, action: "drop", index: stash.index });
          })));
      stashCard.append(row);
    }
    box.append(stashCard);

    const wtCard = el("div", { class: "card" });
    const worktrees = Array.isArray(repo.worktrees) ? repo.worktrees : [];
    wtCard.append(el("h2", {}, `Worktrees (${worktrees.length})`));
    for (const wt of worktrees) {
      const row = el("div", { class: "branch-row" });
      const info = el("div", {},
        el("code", {}, str(wt.path)), " ",
        el("span", { class: "pill" + (wt.dirty_count ? " err" : " ok") }, wt.dirty_count ? `${wt.dirty_count} dirty` : "clean"),
        wt.current ? el("span", { class: "pill ok" }, "main worktree") : null,
        wt.prunable ? el("span", { class: "pill err" }, "prunable") : null,
        el("div", { class: "meta" }, `${str(wt.branch) || (wt.detached ? "detached" : "bare")} · ${str(wt.head)}`));
      const actions = el("div", { class: "branch-actions" });
      if (!wt.current) {
        actions.append(repoActionButton("Remove", "small danger", () => {
          if (window.confirm(`Remove worktree at ${wt.path}? Git refuses dirty worktrees.`)) {
            runRepoAction("/worktrees", { repo: repo.path, action: "remove", path: wt.path });
          }
        }));
      }
      row.append(info, actions);
      wtCard.append(row);
    }
    wtCard.append(el("div", { class: "actions" },
      repoActionButton("Prune stale worktree metadata", "secondary", () => runRepoAction("/worktrees", { repo: repo.path, action: "prune" }))));
    const wtRow = el("div", { class: "inline-fields" });
    const wtName = el("label", {}, "Worktree folder name", el("input", { placeholder: "feature-x", autocomplete: "off" }));
    const wtBranch = el("label", {}, "Branch (existing or new)", el("input", { placeholder: "feature/x", autocomplete: "off" }));
    const wtBtn = el("button", { type: "button", disabled: repoState.busy }, "Add worktree");
    wtBtn.addEventListener("click", () => {
      const name = wtName.querySelector("input").value.trim();
      const branch = wtBranch.querySelector("input").value.trim();
      if (!name || !branch) return;
      runRepoAction("/worktrees", { repo: repo.path, action: "add", name, branch });
    });
    wtRow.append(wtName, wtBranch, wtBtn);
    wtCard.append(wtRow);
    wtCard.append(el("p", { class: "muted" }, `New worktrees are created under ${str(data.worktrees_dir) || "the configured worktrees dir"}. If the branch exists it is checked out; otherwise it is created with -b.`));
    box.append(wtCard);

    const pruneCard = el("div", { class: "card" });
    pruneCard.append(el("h2", {}, "Prune large ignored files"));
    pruneCard.append(el("p", { class: "muted" }, "Scans untracked/ignored paths only (git ls-files --others --ignored). Tracked files are never deleted. Patterns are one per line or comma-separated; * ? ** are supported, and a pattern without / matches the basename."));
    const patternsLabel = el("label", {}, "Patterns", el("textarea", { placeholder: "target/**\npublish/work/**\n*.iso" }));
    const patternsInput = patternsLabel.querySelector("textarea");
    patternsInput.value = repoState.patterns;
    patternsInput.addEventListener("input", () => { repoState.patterns = patternsInput.value; saveRepoPrefs(); });
    const minLabel = el("label", {}, "Min size (MiB)", el("input", { type: "number", min: "0", step: "1", style: "max-width:140px" }));
    const minInput = minLabel.querySelector("input");
    minInput.value = String(repoState.minMb);
    minInput.addEventListener("input", () => {
      const value = Number(minInput.value);
      if (Number.isFinite(value) && value >= 0) { repoState.minMb = value; saveRepoPrefs(); }
    });
    const prunePayload = () => ({ repo: repo.path, patterns: repoState.patterns, min_bytes: Math.round(Number(repoState.minMb || 0) * 1024 * 1024) });
    const scanBtn = el("button", { type: "button", disabled: repoState.busy }, "Scan ignored large files");
    scanBtn.addEventListener("click", () => runRepoAction("/scan", prunePayload()));
    const pruneBtn = el("button", { type: "button", class: "danger", disabled: repoState.busy }, "Prune matching ignored files");
    pruneBtn.addEventListener("click", () => {
      const payload = prunePayload();
      if (!String(payload.patterns || "").trim()) { repoState.actionError = "Enter at least one pattern before pruning."; renderRepos(); return; }
      if (!window.confirm("Delete matching untracked/ignored files above the size threshold? Tracked files are not touched.")) return;
      runRepoAction("/prune", { ...payload, confirm: true });
    });
    pruneCard.append(patternsLabel, minLabel, el("div", { class: "actions" }, scanBtn, pruneBtn));
    if (repoState.scan) {
      const scan = repoState.scan;
      pruneCard.append(el("p", { class: "muted" }, `${Number(scan.total_matches || 0).toLocaleString()} match(es) · ${fmtBytes(scan.total_bytes)} · scanned ${Number(scan.scanned || 0).toLocaleString()} ignored path(s)${scan.truncated ? " · showing largest " + (scan.files || []).length : ""}`));
      if ((scan.files || []).length) {
        const list = el("div", { class: "file-list", style: "max-height:280px" });
        for (const file of (scan.files || []).slice(0, 200)) {
          list.append(el("div", { class: "branch-row" }, el("code", {}, str(file.path)), el("span", { class: "meta" }, fmtBytes(file.bytes))));
        }
        pruneCard.append(list);
        if ((scan.files || []).length > 200) pruneCard.append(el("p", { class: "muted" }, `…and ${(scan.files || []).length - 200} more in this result; narrow patterns for a shorter list.`));
      }
    }
    box.append(pruneCard);
  }

  function loadStore() {
    try {
      const raw = JSON.parse(localStorage.getItem(STORE_KEY) || "null");
      if (raw && typeof raw === "object") {
        if (raw.doc && typeof raw.doc === "object") {
          const doc = emptyDoc();
          mergeDocs(doc, raw.doc);
          state.doc = doc;
        }
        if (typeof raw.relay === "string") state.relay = raw.relay;
        if (typeof raw.room === "string") state.room = raw.room;
        if (typeof raw.invite === "string") state.invite = raw.invite;
        state.cursor = num(raw.cursor);
        if (Array.isArray(raw.outbox)) state.outbox = raw.outbox.filter((x) => x && typeof x.line === "string");
      }
    } catch {}
    try {
      const profile = JSON.parse(localStorage.getItem(PROFILE_KEY) || "null");
      if (profile && typeof profile === "object") {
        if (typeof profile.peer === "string" && profile.peer) state.profile.peer = profile.peer;
        if (typeof profile.name === "string") state.profile.name = profile.name;
      }
    } catch {}
    if (!state.profile.name) state.profile.name = "guest-" + state.profile.peer.slice(-4);
  }

  function saveStore() {
    try {
      localStorage.setItem(STORE_KEY, JSON.stringify({
        v: 1,
        doc: state.doc,
        relay: state.relay,
        room: state.room,
        invite: state.invite,
        cursor: state.cursor,
        outbox: state.outbox.slice(-100),
      }));
    } catch {}
  }

  function saveProfile() {
    try { localStorage.setItem(PROFILE_KEY, JSON.stringify(state.profile)); } catch {}
  }

  function currentName() {
    const name = cleanText($("name").value, LIMITS.name);
    if (name && name !== state.profile.name) {
      state.profile.name = name;
      saveProfile();
    }
    return name || "guest";
  }

  function normalizeRelay(value) {
    let relay = String(value || "").trim().replace(/\/+$/, "");
    if (relay && !/^[a-z][a-z0-9+.-]*:\/\//i.test(relay) && !relay.startsWith("/")) relay = "/" + relay;
    return relay;
  }

  function readSyncInputs() {
    state.relay = normalizeRelay($("relay").value);
    state.room = $("room").value.trim();
    state.invite = $("invite").value.trim();
    saveStore();
  }

  function setSyncStatus(text, cls = "") {
    const status = $("sync-status");
    const pill = $("sync-pill");
    status.textContent = text;
    status.className = "muted " + (cls || "");
    pill.className = "pill" + (cls ? " " + cls : "");
    pill.textContent = cls === "ok" ? "synced" : cls === "err" ? "relay error" : state.relay && state.room ? "local + relay" : "local";
  }

  function hydrateInputs() {
    $("relay").value = state.relay;
    $("room").value = state.room;
    $("invite").value = state.invite;
    $("name").value = state.profile.name;
  }

  function fillDataDefaults() {
    if (!state.data || !state.data.sync) return;
    if (!state.relay) state.relay = normalizeRelay(state.data.sync.relay || "");
    if (!state.room) state.room = str(state.data.sync.room);
    if (!state.invite) state.invite = str(state.data.sync.invite);
  }

  // ------------------------------------------------------------------ rendering

  function timeText(at) {
    return at ? new Date(at).toLocaleString() : "time unknown";
  }

  function likeCount(key) {
    const peers = state.doc.likes && state.doc.likes[key];
    if (!peers) return 0;
    return Object.values(peers).filter((rec) => rec && rec.on).length;
  }

  function likedByMe(key) {
    const peers = state.doc.likes && state.doc.likes[key];
    return Boolean(peers && peers[state.profile.peer] && peers[state.profile.peer].on);
  }

  function likeButton(key) {
    const on = likedByMe(key);
    const btn = el("button", {
      type: "button",
      class: "like-btn" + (on ? " on" : ""),
      "aria-pressed": on ? "true" : "false",
      title: on ? "Remove your like" : "Like this",
    }, `♥ ${likeCount(key)}`);
    btn.addEventListener("click", () => toggleLike(key));
    return btn;
  }

  function toggleLike(key) {
    emitEvent("like", {
      key,
      peer: state.profile.peer,
      on: !likedByMe(key),
      at: Date.now(),
    });
  }

  function renderPageLike() {
    const btn = $("page-like");
    const on = likedByMe("page");
    btn.className = "like-btn" + (on ? " on" : "");
    btn.textContent = `♥ Like this page (${likeCount("page")})`;
    btn.setAttribute("aria-pressed", on ? "true" : "false");
  }

  function renderCode() {
    const list = $("file-list");
    list.replaceChildren();
    if (!state.data) {
      list.append(el("p", { class: "empty" }, state.dataError ? `Could not load selfhost-data.json: ${state.dataError}` : "Loading source…"));
      $("file-head").textContent = "";
      $("file-content").textContent = "";
      return;
    }
    const files = Array.isArray(state.data.files) ? state.data.files : [];
    const filter = state.fileFilter.toLowerCase();
    const filtered = files.filter((file) => str(file.path).toLowerCase().includes(filter));
    if (!state.selectedFile && files.length) {
      state.selectedFile = files.some((f) => f.path === "README.md") ? "README.md" : files[0].path;
    }
    if (!filtered.some((f) => f.path === state.selectedFile) && filtered.length) {
      state.selectedFile = filtered[0].path;
    }
    if (!filtered.length) list.append(el("p", { class: "empty" }, "No matching files."));
    for (const file of filtered) {
      const btn = el("button", {
        type: "button",
        class: file.path === state.selectedFile ? "active" : "",
        title: file.path,
      }, file.path);
      btn.addEventListener("click", () => {
        state.selectedFile = file.path;
        renderCode();
      });
      list.append(btn);
    }
    renderFile();
  }

  function renderFile() {
    const pane = $("file-content");
    const head = $("file-head");
    pane.replaceChildren();
    head.replaceChildren();
    if (!state.data) return;
    const file = (state.data.files || []).find((f) => f.path === state.selectedFile);
    if (!file) {
      head.textContent = "Select a file.";
      return;
    }
    head.append(el("strong", {}, file.path), ` · ${Number(file.bytes || 0).toLocaleString()} bytes`);
    if (file.binary) {
      const link = file.download || file.raw_url || "#";
      head.append(" · binary file · ", el("a", { href: link, target: "_blank", rel: "noopener" }, "download"));
      pane.textContent = "Binary file — content is not embedded in the page. Use the download link above.";
      return;
    }
    if (file.raw_url) {
      head.append(" · ", el("a", { href: file.raw_url, target: "_blank", rel: "noopener" }, "raw"));
    }
    pane.textContent = file.content == null ? "(content unavailable)" : file.content;
  }

  function renderGit() {
    const box = $("git-view");
    box.replaceChildren();
    if (!state.data) {
      box.append(el("p", { class: "empty" }, state.dataError ? `Could not load git data: ${state.dataError}` : "Loading git data…"));
      return;
    }
    const repo = state.data.repo || {};
    const git = state.data.git || {};
    const links = state.data.links || {};
    const card = el("div", { class: "card" });
    card.append(el("h2", {}, "Repository"));
    card.append(el("p", {}, "Remote: ", el("a", { href: repo.url || "#", target: "_blank", rel: "noopener" }, repo.url || "unknown")));
    if (repo.commit) {
      card.append(el("p", {}, "Commit: ", el("a", { href: repo.commit_url || "#", target: "_blank", rel: "noopener" }, el("code", {}, repo.commit))));
    }
    card.append(el("p", { class: "muted" }, `Snapshot generated ${state.data.generated_at || "unknown"}.`));
    const commands = `git clone ${repo.url || "<repo>"}\n# or offline from the bundled archive:\ngit clone selfhost-files/freebuff2-git.bundle freebuff2-bundle`;
    card.append(el("pre", {}, commands));
    box.append(card);

    const filesCard = el("div", { class: "card" });
    filesCard.append(el("h2", {}, "Self-hosted downloads"));
    const bundle = git.bundle || {};
    const archive = git.archive || {};
    const guide = git.guide || {};
    if (bundle.path) {
      filesCard.append(el("p", {},
        el("a", { href: bundle.path, download: "" }, "Git bundle"), ` — ${Number(bundle.bytes || 0).toLocaleString()} bytes · SHA-256 `, el("code", {}, bundle.sha256 || ""), " — clone offline with ",
        el("code", {}, `git clone ${bundle.path} freebuff2-bundle`)));
    }
    if (archive.path) {
      filesCard.append(el("p", {},
        el("a", { href: archive.path, download: "" }, "Source archive (tar.gz)"), ` — ${Number(archive.bytes || 0).toLocaleString()} bytes · SHA-256 `, el("code", {}, archive.sha256 || "")));
    }
    if (guide.path) {
      filesCard.append(el("p", {}, el("a", { href: guide.path }, "Deployment guide"), ` — ${Number(guide.bytes || 0).toLocaleString()} bytes`));
    }
    if (links.report) filesCard.append(el("p", {}, el("a", { href: links.report, target: "_blank", rel: "noopener" }, "Live deployment report")));
    if (links.artifacts) filesCard.append(el("p", {}, el("a", { href: links.artifacts, target: "_blank", rel: "noopener" }, "Artifact registry JSON")));
    if (links.worker) filesCard.append(el("p", {}, el("a", { href: links.worker, target: "_blank", rel: "noopener" }, "Live Worker")));
    if (links.paste_tiles) filesCard.append(el("p", {}, el("a", { href: links.paste_tiles, target: "_blank", rel: "noopener" }, "Paste tiles")));
    box.append(filesCard);

    const logCard = el("div", { class: "card" });
    logCard.append(el("h2", {}, "Recent commits"));
    const log = Array.isArray(git.log) ? git.log : [];
    if (!log.length) logCard.append(el("p", { class: "empty" }, "No git log available."));
    const list = el("div", { class: "list" });
    for (const entry of log) {
      const row = el("div", { class: "item" },
        el("div", { class: "item-head" },
          el("a", { href: entry.url || "#", target: "_blank", rel: "noopener" }, el("code", {}, entry.short || str(entry.hash).slice(0, 12))),
          el("span", { class: "meta" }, `${entry.author || ""} · ${entry.date || ""}`)),
        el("div", { class: "item-body" }, entry.subject || ""));
      list.append(row);
    }
    logCard.append(list);
    box.append(logCard);
  }

  function renderChat() {
    const box = $("chat-list");
    box.replaceChildren();
    const messages = Object.values(state.doc.chat).sort((a, b) => (a.at - b.at) || (Number(a.seq || 0) - Number(b.seq || 0)));
    if (!messages.length) {
      box.append(el("p", { class: "empty" }, "No chat messages yet. Messages are saved locally and sync when the relay is reachable."));
      return;
    }
    for (const msg of messages) {
      const row = el("div", { class: "item" },
        el("div", { class: "item-head" },
          el("strong", {}, msg.author || "guest"),
          el("span", { class: "meta" }, `${msg.seq ? `#${msg.seq} · ` : ""}${timeText(msg.at)}`)),
        el("div", { class: "item-body" }, msg.text),
        likeButton("chat:" + msg.id));
      box.append(row);
    }
  }

  function renderIssues() {
    const box = $("issues-list");
    box.replaceChildren();
    const issues = Object.values(state.doc.issues).sort((a, b) => b.at - a.at);
    if (!issues.length) {
      box.append(el("p", { class: "empty" }, "No issues yet. Open one above."));
      return;
    }
    const comments = Object.values(state.doc.comments);
    for (const issue of issues) {
      const article = el("article", { class: "item issue" });
      article.append(el("div", { class: "item-head" },
        el("h3", {}, issue.title),
        likeButton("issue:" + issue.id)));
      article.append(el("div", { class: "meta" }, `${issue.author} · ${timeText(issue.at)}`));
      if (issue.body) article.append(el("div", { class: "item-body" }, issue.body));

      const issueComments = comments.filter((c) => c.issueId === issue.id).sort((a, b) => a.at - b.at);
      for (const comment of issueComments) {
        article.append(el("div", { class: "comment" },
          el("div", { class: "item-head" },
            el("span", { class: "meta" }, `${comment.author} · ${timeText(comment.at)}`),
            likeButton("comment:" + comment.id)),
          el("div", { class: "item-body" }, comment.body)));
      }

      const form = el("form", { class: "inline" });
      const input = el("input", { maxlength: String(LIMITS.commentBody), placeholder: "Comment on this issue…", autocomplete: "off" });
      const btn = el("button", { type: "submit" }, "Comment");
      form.append(input, btn);
      form.addEventListener("submit", (event) => {
        event.preventDefault();
        const body = cleanText(input.value, LIMITS.commentBody);
        if (!body) return;
        input.value = "";
        emitEvent("comment", {
          id: newId("comment"),
          peer: state.profile.peer,
          author: currentName(),
          issueId: issue.id,
          body,
          at: Date.now(),
        });
      });
      article.append(form);
      box.append(article);
    }
  }

  function renderComments() {
    const box = $("comments-list");
    box.replaceChildren();
    const comments = Object.values(state.doc.comments).sort((a, b) => b.at - a.at);
    if (!comments.length) {
      box.append(el("p", { class: "empty" }, "No comments yet."));
      return;
    }
    for (const comment of comments) {
      let target = "Page comment";
      if (comment.issueId) {
        const issue = state.doc.issues[comment.issueId];
        target = issue ? `Issue: ${issue.title}` : "Issue comment";
      }
      const row = el("div", { class: "item" },
        el("div", { class: "item-head" },
          el("span", { class: "meta" }, `${comment.author} · ${timeText(comment.at)} · ${target}`),
          likeButton("comment:" + comment.id)),
        el("div", { class: "item-body" }, comment.body));
      box.append(row);
    }
  }

  function likeLabel(key) {
    if (key === "page") return "This page";
    const [kind, id] = [key.slice(0, key.indexOf(":")), key.slice(key.indexOf(":") + 1)];
    if (kind === "issue") {
      const issue = state.doc.issues[id];
      return issue ? `Issue: ${issue.title}` : "Issue";
    }
    if (kind === "comment") {
      const comment = state.doc.comments[id];
      return comment ? `Comment by ${comment.author}: ${comment.body.slice(0, 80)}` : "Comment";
    }
    if (kind === "chat") {
      const msg = state.doc.chat[id];
      return msg ? `Chat from ${msg.author}: ${msg.text.slice(0, 80)}` : "Chat message";
    }
    return key;
  }

  function renderLikes() {
    const box = $("likes-list");
    box.replaceChildren();
    const rows = Object.entries(state.doc.likes || {})
      .map(([key]) => ({ key, count: likeCount(key) }))
      .filter((row) => row.count > 0)
      .sort((a, b) => b.count - a.count);
    if (!rows.length) {
      box.append(el("p", { class: "empty" }, "No likes yet. Like the page, an issue, a comment, or a chat message."));
      return;
    }
    for (const row of rows) {
      box.append(el("div", { class: "item" },
        el("div", { class: "item-head" },
          el("span", {}, likeLabel(row.key)),
          likeButton(row.key))));
    }
  }

  function renderDynamic() {
    renderPageLike();
    renderChat();
    renderIssues();
    renderComments();
    renderLikes();
  }

  function renderActive() {
    renderDynamic();
    if (state.activeTab === "code") renderCode();
    if (state.activeTab === "git") renderGit();
    if (state.activeTab === "repos") renderRepos();
  }

  function setTab(name) {
    state.activeTab = name;
    document.querySelectorAll("#tabs [data-tab]").forEach((btn) => {
      btn.classList.toggle("active", btn.dataset.tab === name);
    });
    for (const view of document.querySelectorAll(".view")) {
      view.hidden = view.id !== "view-" + name;
    }
    renderActive();
    if (name === "repos" && !repoState.loaded && !repoState.loading) loadRepos();
  }

  // ------------------------------------------------------------------ relay sync

  function relayUrl() {
    return normalizeRelay(state.relay) || (location.protocol.startsWith("http") ? "/relay" : "");
  }

  function relayHeaders() {
    const headers = { "content-type": "text/plain" };
    if (state.invite) headers["x-kant-invite"] = state.invite;
    return headers;
  }

  async function postLine(line) {
    const base = relayUrl();
    if (!base || !state.room) throw new Error("no relay/room configured");
    const res = await fetch(`${base}/room/${encodeURIComponent(state.room)}`, {
      method: "POST",
      headers: relayHeaders(),
      body: line,
    });
    let body = null;
    try { body = await res.json(); } catch {}
    if (!res.ok || !body || body.ok !== true) {
      throw new Error((body && body.error) || `HTTP ${res.status}`);
    }
    return body;
  }

  async function flushOutbox() {
    if (flushing) return flushing;
    flushing = (async () => {
      if (!state.outbox.length) return;
      if (!relayUrl() || !state.room) {
        setSyncStatus("Saved locally — no relay/room configured.", "");
        return;
      }
      let sent = 0;
      while (state.outbox.length && sent < 20) {
        const item = state.outbox[0];
        try {
          await postLine(item.line);
        } catch (error) {
          setSyncStatus(`Relay unavailable: ${error.message} — saved locally; will retry.`, "err");
          break;
        }
        state.outbox.shift();
        sent += 1;
      }
      if (sent) saveStore();
    })().finally(() => { flushing = null; });
    return flushing;
  }

  function enqueueLine(line, kind) {
    state.outbox.push({ line, kind: kind || "state", at: Date.now() });
    saveStore();
    flushOutbox().catch(() => {});
  }

  function emitEvent(kind, value) {
    const event = { fb2: 1, kind, value };
    applyEvent(state.doc, event);
    enqueueLine(JSON.stringify(event), kind);
    renderActive();
  }

  function chatMessageFromCore(msg, room) {
    const sender = cleanText(msg.sender, LIMITS.name) || "guest";
    const at = num(msg.at);
    const seq = str(msg.seq);
    return {
      id: `kz:${sender}:${seq}:${at || "u"}`,
      peer: "",
      author: sender,
      text: str(msg.text).slice(0, LIMITS.chatText),
      seq,
      at,
      room: str(msg.room) || room,
    };
  }

  async function mergeRelayLines(lines, room) {
    let changed = false;
    for (const raw of lines || []) {
      const line = str(raw).trim();
      if (!line) continue;
      if (line.startsWith("{")) {
        try {
          const event = JSON.parse(line);
          if (applyEvent(state.doc, event)) changed = true;
        } catch {}
        continue;
      }
      try {
        const msg = await coreParseRoomLine(line, room);
        if (msg) {
          const entry = chatMessageFromCore(msg, room);
          if (applyEvent(state.doc, { fb2: 1, kind: "chat", value: entry })) changed = true;
        }
      } catch {}
    }
    return changed;
  }

  async function syncPoll(session, waitSeconds) {
    if (session !== state.syncSession || !state.syncOn) return;
    const base = relayUrl();
    try {
      if (!base || !state.room) throw new Error("enter a relay URL and room");
      const res = await fetch(
        `${base}/room/${encodeURIComponent(state.room)}?cursor=${state.cursor}${waitSeconds ? `&wait=${waitSeconds}` : ""}`,
        { cache: "no-store" }
      );
      if (!res.ok) {
        let detail = "";
        try { detail = (await res.json()).error || ""; } catch {}
        throw new Error(detail || `HTTP ${res.status}`);
      }
      const data = await res.json();
      if (session !== state.syncSession) return;
      if (!data || data.ok !== true) throw new Error((data && data.error) || "relay error");
      if (Number.isFinite(data.cursor)) state.cursor = data.cursor;
      const lines = Array.isArray(data.lines) ? data.lines : [];
      if (lines.length) {
        const changed = await mergeRelayLines(lines, state.room);
        if (changed) renderActive();
      }
      await flushOutbox();
      saveStore();
      state.syncFailures = 0;
      setSyncStatus(`Synced · room ${state.room.slice(0, 12)}… · cursor ${state.cursor}`, "ok");
    } catch (error) {
      if (session !== state.syncSession) return;
      state.syncFailures += 1;
      setSyncStatus(`Relay unavailable: ${error.message} — local state is still saved.`, "err");
    }
    if (session !== state.syncSession || !state.syncOn) return;
    const delay = state.syncFailures
      ? Math.min(2000 * (2 ** Math.min(state.syncFailures, 3)), 15000)
      : 300;
    state.syncTimer = setTimeout(() => syncPoll(session, state.syncFailures ? 0 : 15), delay);
  }

  async function connectRelay(manual) {
    readSyncInputs();
    const session = ++state.syncSession;
    if (state.syncTimer) {
      clearTimeout(state.syncTimer);
      state.syncTimer = null;
    }
    state.syncOn = false;
    state.syncFailures = 0;
    if (!relayUrl() || !state.room) {
      setSyncStatus("Local only — use Share to send state, or enter a relay + room to sync.", "");
      return;
    }
    state.syncOn = true;
    setSyncStatus(manual ? "Connecting to relay…" : "Connecting to relay…", "");
    await syncPoll(session, 0);
  }

  // --------------------------------------------------------------------- share

  async function shareState() {
    readSyncInputs();
    saveStore();
    const payload = { v: 1, doc: state.doc, relay: state.relay, room: state.room };
    let code;
    try {
      code = await encodeShare(payload);
    } catch (error) {
      setSyncStatus(`Could not encode share link: ${error.message}`, "err");
      return;
    }
    const url = new URL(location.href);
    url.hash = "share=" + code;
    const text = url.toString();
    let copied = false;
    if (navigator.clipboard && navigator.clipboard.writeText) {
      try {
        await navigator.clipboard.writeText(text);
        copied = true;
      } catch {}
    }
    if (!copied) window.prompt("Copy this share link", text);
    const long = text.length > 8000 ? ` Link is ${text.length} chars; some chat clients truncate long URLs.` : "";
    setSyncStatus((copied ? "Share link copied." : "Share link ready to copy.") + long, "ok");
  }

  // ----------------------------------------------------------------------- init

  async function sendChat(event) {
    event.preventDefault();
    const input = $("chat-text");
    const text = cleanText(input.value, LIMITS.chatText);
    if (!text) return;
    if (!state.room) {
      setSyncStatus("Set a room ID first so chat lines use the room protocol.", "err");
      return;
    }
    const author = currentName();
    let seq = 1n;
    for (const msg of Object.values(state.doc.chat)) {
      if (msg.author !== author) continue;
      try {
        const value = BigInt(msg.seq || "0");
        if (value >= seq) seq = value + 1n;
      } catch {}
    }
    let line;
    try {
      line = await coreEncodeChat(state.room, author, seq, text);
      if (!line) throw new Error("WASM core returned an empty chat line");
    } catch (error) {
      setSyncStatus(`Chat failed: ${error.message}`, "err");
      return;
    }
    const msg = await coreParseRoomLine(line, state.room);
    if (msg) {
      applyEvent(state.doc, { fb2: 1, kind: "chat", value: chatMessageFromCore(msg, state.room) });
    }
    input.value = "";
    enqueueLine(line, "chat");
    renderActive();
  }

  function bindUi() {
    $("tabs").addEventListener("click", (event) => {
      const btn = event.target.closest("[data-tab]");
      if (btn) setTab(btn.dataset.tab);
    });
    $("sync-btn").addEventListener("click", () => connectRelay(true));
    $("share-btn").addEventListener("click", () => shareState());
    $("page-like").addEventListener("click", () => toggleLike("page"));
    $("file-filter").addEventListener("input", (event) => {
      state.fileFilter = event.target.value || "";
      renderCode();
    });
    $("name").addEventListener("input", () => {
      state.profile.name = cleanText($("name").value, LIMITS.name);
      saveProfile();
    });
    $("room").addEventListener("input", () => {
      const value = $("room").value.trim();
      const defaultRoom = state.data && state.data.sync ? str(state.data.sync.room) : "";
      if (defaultRoom && value !== defaultRoom && $("invite").value === str(state.data.sync.invite)) {
        $("invite").value = "";
        state.invite = "";
      }
    });
    $("chat-form").addEventListener("submit", sendChat);
    $("issue-form").addEventListener("submit", (event) => {
      event.preventDefault();
      const title = cleanText($("issue-title").value, LIMITS.issueTitle);
      const body = cleanText($("issue-body").value, LIMITS.issueBody);
      if (!title) return;
      $("issue-form").reset();
      emitEvent("issue", {
        id: newId("issue"),
        peer: state.profile.peer,
        author: currentName(),
        title,
        body,
        at: Date.now(),
      });
    });
    $("comment-form").addEventListener("submit", (event) => {
      event.preventDefault();
      const body = cleanText($("comment-text").value, LIMITS.commentBody);
      if (!body) return;
      $("comment-text").value = "";
      emitEvent("comment", {
        id: newId("comment"),
        peer: state.profile.peer,
        author: currentName(),
        issueId: null,
        body,
        at: Date.now(),
      });
    });
  }

  async function loadData() {
    try {
      const res = await fetch(SCRIPT_BASE + "selfhost-data.json", { cache: "no-store" });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      state.data = await res.json();
      state.dataError = "";
    } catch (error) {
      state.data = null;
      state.dataError = error.message;
    }
  }

  async function init() {
    loadStore();
    loadRepoPrefs();
    bindUi();

    const params = new URLSearchParams(location.search);
    const queryRelay = params.get("relay");
    const queryRoom = params.get("room");
    const queryInvite = params.get("invite");
    if (queryRelay) state.relay = normalizeRelay(queryRelay);
    if (queryRoom) state.room = queryRoom;
    if (queryInvite) state.invite = queryInvite;

    let shareStatus = "";
    const hashParams = new URLSearchParams(location.hash.replace(/^#/, ""));
    const shared = hashParams.get("share");
    if (shared) {
      try {
        const payload = await decodeShare(shared);
        if (payload && payload.doc) {
          if (!queryRelay && payload.relay) state.relay = normalizeRelay(payload.relay);
          if (!queryRoom && payload.room) state.room = str(payload.room);
          mergeDocs(state.doc, payload.doc);
          shareStatus = "Merged shared state from link.";
        }
      } catch (error) {
        shareStatus = `Share link could not be decoded: ${error.message}`;
      }
    }

    await loadData();
    fillDataDefaults();
    hydrateInputs();
    saveStore();
    renderGit();
    renderCode();
    renderDynamic();
    setTab("code");

    if (shareStatus) setSyncStatus(shareStatus, "ok");
    ensureCore().catch(() => {});
    if (relayUrl() && state.room) {
      connectRelay(false);
    } else {
      setSyncStatus("Local only — use Share to send state, or enter a relay + room to sync.", shareStatus ? "ok" : "");
    }
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", init);
  } else {
    init();
  }
})();
