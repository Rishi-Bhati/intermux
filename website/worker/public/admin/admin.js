import {
  animateNumber,
  renderBetaRatioChart,
  renderFunnelChart,
  renderSignupsChart,
} from "./charts.js";

const API_BASE = "/api/newsletter/admin";
const SECTIONS = ["overview", "subscribers", "campaigns", "outbox", "settings"];

const state = {
  authed: null, // null = checking, false = login, true = ready
  loginError: "",
  route: { section: "overview", param: null },
  runtime: null,
  counts: { subscribers: null, campaigns: null, outbox: null },
  overviewDays: 30,
  overviewData: null,
  hasRevealedOverview: false,
  subFilters: { query: "", status: "", channel: "", signupBuild: "", currentBuild: "", platform: "", source: "", page: 1 },
  subData: null,
  activeSubId: null,
  campaignsData: null,
  composer: null,
  outboxData: null,
  activeOutboxId: null,
  settingsData: null,
  lastTriggerEl: null,
};

const appEl = document.getElementById("app");
const drawerRoot = document.getElementById("drawer-root");
const toastRoot = document.getElementById("toast-root");

// --- DOM, SVG & UI Primitives --------------------------------------------

function el(tag, attrs = {}, ...children) {
  const node = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v === undefined || v === null || v === false) continue;
    if (k === "class") node.className = v;
    else if (k === "dataset") Object.assign(node.dataset, v);
    else if (k.startsWith("on") && typeof v === "function") node.addEventListener(k.slice(2).toLowerCase(), v);
    else if (k in node && k !== "list" && k !== "role" && k !== "style" && k !== "sandbox" && !k.startsWith("aria-")) node[k] = v;
    else node.setAttribute(k, v === true ? "" : String(v));
  }
  for (const child of children.flat()) {
    if (child === undefined || child === null || child === false) continue;
    node.appendChild(typeof child === "string" || typeof child === "number" ? document.createTextNode(String(child)) : child);
  }
  return node;
}

function icon(name) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("width", "15");
  svg.setAttribute("height", "15");
  svg.setAttribute("viewBox", "0 0 16 16");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "1.5");
  svg.setAttribute("stroke-linecap", "square");
  svg.setAttribute("aria-hidden", "true");
  const paths = {
    overview: ["M2 13h12", "M4 13V8", "M8 13V4", "M12 13V6"],
    subscribers: ["M2.5 13c.5-2.5 2.5-3.5 5.5-3.5s5 1 5.5 3.5", "M8 7a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5z"],
    campaigns: ["M2 3.5h12v9H2z", "M2 4l6 4.5L14 4"],
    outbox: ["M2 9.5V13h12V9.5", "M2 9.5h3.5l1 2h3l1-2H14", "M8 2.5v6", "M5.5 6L8 8.5 10.5 6"],
    settings: ["M2.5 4.5h11", "M2.5 8h11", "M2.5 11.5h11", "M5.5 3v3", "M10.5 6.5v3", "M7 10v3"],
    logout: ["M6 2.5H3v11h3", "M10.5 5l3 3-3 3", "M6 8h7.5"],
    close: ["M3.5 3.5l9 9", "M12.5 3.5l-9 9"],
  };
  for (const d of paths[name] || []) {
    const p = document.createElementNS(ns, "path");
    p.setAttribute("d", d);
    svg.appendChild(p);
  }
  return svg;
}

function toast(message, kind = "info") {
  const item = el("div", { class: `toast ${kind === "success" ? "is-success" : kind === "error" ? "is-error" : ""}` }, message);
  toastRoot.appendChild(item);
  setTimeout(() => item.remove(), 4200);
}

const fmtNum = (n) => (n === null || n === undefined ? "—" : Number(n).toLocaleString("en-US"));
const fmtWhen = (iso) => {
  if (!iso) return "—";
  const s = String(iso);
  return s.slice(0, 10) === new Date().toISOString().slice(0, 10) && s.length >= 16 ? `${s.slice(11, 16)} UTC` : s.slice(0, 10);
};
const fmtDateTime = (iso) => (!iso ? "—" : String(iso).length >= 16 ? `${String(iso).slice(0, 10)} ${String(iso).slice(11, 16)} UTC` : String(iso));
const tag = (label, tone) => el("span", { class: `tag tag-${tone || "muted"}` }, el("span", { class: "tag-dot" }), label);
const audienceLabel = (aud) => (aud === "beta" ? "Beta-aware" : aud === "stable" ? "Stable-only" : "Everyone");

function debounce(fn, ms) {
  let t;
  return (...args) => {
    clearTimeout(t);
    t = setTimeout(() => fn(...args), ms);
  };
}

function queryString(params) {
  const usp = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    if (v !== undefined && v !== null && v !== "") usp.set(k, String(v));
  }
  const s = usp.toString();
  return s ? `?${s}` : "";
}

function ledgerRow(gutterText, content, { flush = false } = {}) {
  return el("div", { class: "ledger-row" }, el("div", { class: "ledger-gutter" }, gutterText || ""), el("div", { class: `ledger-body${flush ? " flush" : ""}` }, content));
}

function pageHeader(gutter, title, sub, rightEl) {
  return el(
    "div",
    { class: "page-header" },
    el("div", { class: "ledger-gutter" }, gutter),
    el("div", { class: "ledger-body" }, el("div", {}, el("h1", { class: "page-title" }, title), sub), rightEl),
  );
}

function errorRow(label, onRetry) {
  return ledgerRow("ERR", el("div", { class: "state-box is-error" }, el("p", {}, label), el("div", {}, el("button", { type: "button", class: "btn", onClick: onRetry }, "Retry"))));
}

function skeletonLedger(rows = 3) {
  const frag = document.createDocumentFragment();
  for (let i = 0; i < rows; i++) {
    frag.appendChild(ledgerRow("...", el("div", {}, el("div", { class: "skel-line w-40" }), el("div", { class: "skel-line w-80" }), el("div", { class: "skel-line w-60" }))));
  }
  return frag;
}

function kvList(rows, style = "margin-top:0") {
  return el(
    "div",
    { class: "kv-list", style },
    rows.filter(Boolean).map(([k, v]) =>
      el("div", { class: "kv-row" }, el("span", { class: "kv-key" }, k), typeof v === "string" || typeof v === "number" ? el("span", { class: "kv-val" }, String(v)) : v),
    ),
  );
}

function fieldWrap(id, label, control) {
  return el("div", { class: "field" }, el("label", { class: "field-label", for: id }, label), control);
}

function makeSelect(id, label, value, options, onChange) {
  const sel = el(
    "select",
    { id, "aria-label": label, onChange: (e) => onChange(e.target.value) },
    options.map(([val, text]) => el("option", { value: val, selected: value === val }, text)),
  );
  return fieldWrap(id, label, sel);
}

function confirmButton({ label, prompt, confirmLabel = "Confirm", cancelLabel = "Cancel", small = false, disabled = false, onConfirm }) {
  const slot = el("div", { style: "display:inline-flex" });
  const reset = () => {
    slot.replaceChildren(el("button", {
      type: "button",
      class: `btn btn-danger${small ? " btn-sm" : ""}`,
      disabled,
      onClick: () => {
        slot.replaceChildren(el(
          "div",
          { class: "inline-confirm" },
          el("span", { class: "mono", style: "font-size:12px" }, prompt),
          el("button", { type: "button", class: "btn btn-danger btn-sm", onClick: onConfirm }, confirmLabel),
          el("button", { type: "button", class: "btn btn-sm", onClick: reset }, cancelLabel),
        ));
      },
    }, label));
  };
  reset();
  return slot;
}

function dataTable(columns, rows, { activeId, onRowClick } = {}) {
  return el(
    "div",
    { class: "table-wrap" },
    el(
      "table",
      { class: "data-table" },
      el("thead", {}, el("tr", {}, columns.map(([label, isNum]) => el("th", { scope: "col", class: isNum ? "num" : "" }, label)))),
      el(
        "tbody",
        {},
        rows.map((row) => {
          const tr = el(
            "tr",
            {
              class: `is-clickable${activeId && activeId === row.id ? " is-active" : ""}`,
              tabindex: "0",
              onClick: () => onRowClick(row, tr),
              onKeydown: (e) => {
                if (e.key === "Enter" || e.key === " ") {
                  e.preventDefault();
                  onRowClick(row, tr);
                }
              },
            },
            columns.map(([label, isNum, cellFn]) => el("td", { dataset: { label }, class: isNum ? "num" : "" }, cellFn(row))),
          );
          return tr;
        }),
      ),
    ),
  );
}

// --- API Client ----------------------------------------------------------

async function api(path, opts = {}) {
  const method = (opts.method || "GET").toUpperCase();
  const headers = new Headers(opts.headers || {});
  if (method !== "GET") {
    headers.set("X-InterMux-Admin", "1");
    headers.set("Content-Type", "application/json");
  }
  const res = await fetch(`${API_BASE}${path}`, {
    method,
    headers,
    credentials: "same-origin",
    body: opts.body !== undefined ? JSON.stringify(opts.body) : undefined,
  });
  let data = null;
  try { data = await res.json(); } catch { data = null; }
  if (res.status === 401 && path !== "/login") {
    closeDrawer({ restoreFocus: false });
    state.authed = false;
    state.loginError = "Session expired. Sign in again.";
    render();
    throw Object.assign(new Error("unauthorized"), { status: 401, code: "unauthorized" });
  }
  if (!res.ok || (data && data.ok === false)) {
    const code = data?.error || `http_${res.status}`;
    throw Object.assign(new Error(code), { status: res.status, code, data });
  }
  return data;
}

// --- Drawer & Auth -------------------------------------------------------

function closeDrawer({ restoreFocus = true } = {}) {
  const hadActive = Boolean(state.activeSubId || state.activeOutboxId);
  state.activeSubId = null;
  state.activeOutboxId = null;
  drawerRoot.replaceChildren();
  if (hadActive) document.querySelectorAll("tr.is-active").forEach((tr) => tr.classList.remove("is-active"));
  if (restoreFocus && state.lastTriggerEl?.isConnected) state.lastTriggerEl.focus();
  state.lastTriggerEl = null;
}

function openDrawer(title, bodyContent, triggerEl) {
  if (!drawerRoot.firstChild) state.lastTriggerEl = triggerEl || document.activeElement;
  drawerRoot.replaceChildren();
  const closeBtn = el("button", { type: "button", class: "btn btn-ghost btn-sm", "aria-label": "Close detail panel", onClick: () => closeDrawer() }, icon("close"), "Close");
  const panel = el("div", { class: "drawer-panel", role: "dialog", "aria-modal": "true", "aria-label": title }, el("div", { class: "drawer-head" }, el("h2", { class: "drawer-title" }, title), closeBtn), el("div", { class: "drawer-body" }, bodyContent));
  const backdrop = el("div", { class: "drawer-backdrop", onClick: (e) => { if (e.target === backdrop) closeDrawer(); } }, panel);
  drawerRoot.appendChild(backdrop);
  closeBtn.focus();
}

function renderLogin() {
  const pwInput = el("input", { id: "login-password", type: "password", autocomplete: "current-password", placeholder: "Admin password", required: true });
  const errEl = el("div", { class: "field-error", role: "alert" }, state.loginError || "");
  const submitBtn = el("button", { type: "submit", class: "btn btn-primary" }, "Sign in");

  const form = el(
    "form",
    {
      class: "login-form",
      onSubmit: async (e) => {
        e.preventDefault();
        if (!pwInput.value) { errEl.textContent = "Password is required."; pwInput.focus(); return; }
        submitBtn.disabled = true;
        errEl.textContent = "";
        try {
          await api("/login", { method: "POST", body: { password: pwInput.value } });
          state.authed = true;
          state.loginError = "";
          await bootstrapAfterLogin();
        } catch (err) {
          errEl.textContent = err.status === 401 ? "Wrong password." : err.status === 429 ? "Too many attempts. Try again in 15 minutes." : err.code === "admin_not_configured" ? "Admin password hash is not configured." : `Sign in failed (${err.code}).`;
          pwInput.select();
        } finally {
          submitBtn.disabled = false;
        }
      },
    },
    fieldWrap("login-password", "Password", pwInput),
    errEl,
    submitBtn,
  );

  appEl.replaceChildren(
    el("main", { class: "login-wrap" }, el("section", { class: "login-box" }, el("div", { class: "login-head" }, el("div", { class: "wordmark" }, "InterMux"), el("h1", {}, "Newsletter logbook"), el("p", { class: "prose-note" }, "Operator access for subscriber records, campaigns, and mail transport.")), form)),
  );
  pwInput.focus();
}

// --- Section: Overview ---------------------------------------------------

function renderOverview(canvas) {
  const seg = el("div", { class: "seg", role: "group", "aria-label": "Window length" }, [30, 60, 90].map((d) =>
    el("button", { type: "button", "aria-pressed": state.overviewDays === d ? "true" : "false", onClick: () => { if (state.overviewDays !== d) { state.overviewDays = d; loadOverview(); } } }, `${d}d`),
  ));
  canvas.appendChild(pageHeader("LOG", "Overview", el("p", { class: "page-sub" }, "Switchboard reach, prompt funnel, and sending capacity."), seg));

  const d = state.overviewData;
  if (!d) { canvas.appendChild(skeletonLedger(4)); return; }
  if (d.error) { canvas.appendChild(errorRow(`Failed to load overview: ${d.error}`, loadOverview)); return; }

  const animate = !state.hasRevealedOverview;
  const c = d.cards;
  const primary = [
    [c.subscribed, "Subscribed", "is-green"],
    [c.pending, "Pending confirmation", "is-amber"],
    [c.skipped, "Skipped (installs)", c.skipped === null ? "is-muted" : ""],
    [c.totalReached, "Total reached", ""],
  ].map(([val, lbl, cls]) => {
    const node = el("div", { class: `meter-val ${cls}` }, fmtNum(val));
    if (animate && val !== null) animateNumber(node, val, { animate: true });
    return el("div", { class: "meter-cell" }, node, el("div", { class: "meter-label" }, lbl));
  });

  const secondary = [
    [c.betaPreference, "Beta preference", "is-violet"],
    [c.betaSignups, "Beta signups", ""],
    [c.betaCurrent, "Currently on beta", ""],
    [c.unsubscribed, `Unsubscribed (${c.bounced} bounced · ${c.complained} complained)`, "is-muted"],
  ].map(([val, lbl, cls]) => {
    const node = el("div", { class: `meter-sub-val ${cls}` }, fmtNum(val));
    if (animate) animateNumber(node, val, { animate: true });
    return el("div", { class: "meter-cell" }, node, el("div", { class: "meter-sub-label" }, lbl));
  });

  canvas.appendChild(ledgerRow("METER", el(
    "div",
    { class: "meter-strip" },
    el("div", { class: "meter-primary" }, primary),
    el("div", { class: "meter-secondary" }, secondary),
    c.skipped === null ? el("div", { class: "meter-footnote" }, "Quiet until the first build with the prompt ships. Skipped stays at — until an app build reports prompt_shown.") : null,
  ), { flush: true }));

  const signupsBox = el("div", { class: "chart-wrap" });
  canvas.appendChild(ledgerRow(`${d.days}D`, el("div", {}, el("div", { class: "section-head" }, el("h2", { class: "section-title" }, "Daily signups"), el("span", { class: "section-meta" }, `${d.series[0]?.day || ""} → ${d.series[d.series.length - 1]?.day || ""}`)), signupsBox)));
  renderSignupsChart(signupsBox, d.series, { animate });

  const funnelBox = el("div", { class: "chart-wrap" });
  const betaBox = el("div", { class: "chart-wrap" });
  canvas.appendChild(ledgerRow("FLOW", el(
    "div",
    { class: "split-hairline" },
    el("div", { class: "split-pane" }, el("div", { class: "section-head" }, el("h2", { class: "section-title" }, "Prompt funnel"), el("span", { class: "section-meta" }, "install events")), funnelBox, el("p", { class: "prose-note", style: "margin-top:12px" }, "Skipped counts installs (devices), not people; one person on two devices can count twice. Website signups have no install and count only as Subscribed.")),
    el("div", { class: "split-pane" }, el("div", { class: "section-head" }, el("h2", { class: "section-title" }, "Channel split"), el("span", { class: "section-meta" }, `${fmtNum(c.subscribed)} confirmed`)), betaBox, kvList([
      ["Wants beta + stable (preference)", fmtNum(c.betaPreference)],
      ["Signed up from beta build (provenance)", fmtNum(c.betaSignups)],
      ["Currently observed on beta", fmtNum(c.betaCurrent)],
      ["Signed up on website", fmtNum(c.website)],
    ], "margin-top:14px")),
  ), { flush: true }));
  renderFunnelChart(funnelBox, d.funnel, { animate });
  renderBetaRatioChart(betaBox, { beta: c.betaPreference, stable: Math.max(0, c.subscribed - c.betaPreference) }, { animate });

  const maxPlat = Math.max(1, ...(d.platforms || []).map((p) => p.n));
  const platNode = d.platforms?.length
    ? el("div", { class: "platform-rows" }, d.platforms.map((p) => el("div", { class: "platform-row" }, el("span", { class: "mono" }, p.platform), el("div", { class: "platform-track" }, el("div", { class: "platform-fill", style: `width:${Math.round((p.n / maxPlat) * 100)}%` })), el("span", { class: "num" }, fmtNum(p.n)))))
    : el("p", { class: "prose-note" }, "No confirmed platform records yet.");

  const used = d.sending?.sentToday ?? 0;
  const limit = d.sending?.dailyLimit ?? 90;
  const isFull = used >= limit;
  const capNode = el("div", {},
    el("div", { class: "section-head" }, el("h2", { class: "section-title" }, "Daily sending capacity"), el("span", { class: "section-meta" }, `${used} / ${limit} today`)),
    el("div", { class: "cap-bar-track" }, el("div", { class: `cap-bar-fill${isFull ? " is-full" : ""}`, style: `width:${limit > 0 ? Math.min(100, Math.round((used / limit) * 100)) : 0}%` })),
    el("p", { class: "prose-note" }, isFull ? "Daily limit reached — next batch tomorrow (UTC midnight reset)." : `${fmtNum(limit - used)} sends remaining today before the daily cap pauses batches until tomorrow.`),
  );
  canvas.appendChild(ledgerRow("NODES", el("div", { class: "split-hairline" }, el("div", { class: "split-pane" }, el("div", { class: "section-head" }, el("h2", { class: "section-title" }, "Platforms"), el("span", { class: "section-meta" }, "confirmed")), platNode), el("div", { class: "split-pane" }, capNode)), { flush: true }));

  const recentNode = d.recent?.length
    ? dataTable([
        ["Subject", false, (r) => r.subject],
        ["Audience", false, (r) => el("span", { class: "mono" }, `${audienceLabel(r.audience)}${r.platform ? ` · ${r.platform}` : ""}`)],
        ["Status", false, (r) => tag(r.status, r.status)],
        ["Progress", true, (r) => (r.status === "draft" ? "draft" : `${r.sent_count}/${r.total}${r.failed_count ? ` (${r.failed_count} failed)` : ""}`)],
        ["Created", true, (r) => fmtWhen(r.created_at)],
      ], d.recent, { onRowClick: (r) => navigate(`#campaigns/${r.id}`) })
    : el("p", { class: "prose-note" }, "No campaigns created yet.");
  canvas.appendChild(ledgerRow("MAIL", el("div", {}, el("div", { class: "section-head" }, el("h2", { class: "section-title" }, "Recent campaigns"), el("a", { href: "#campaigns", class: "section-meta" }, "All campaigns")), recentNode)));

  state.hasRevealedOverview = true;
}

// --- Section: Subscribers ------------------------------------------------

function subscribersCsvUrl() {
  const { page: _p, ...filters } = state.subFilters;
  return `${API_BASE}/subscribers.csv${queryString(filters)}`;
}

function renderSubscribers(canvas) {
  const f = state.subFilters;
  canvas.appendChild(pageHeader("LIST", "Subscribers", el("p", { id: "sub-total-sub", class: "page-sub" }, "Subscriber directory"), el("a", { id: "sub-csv-link", class: "btn-link", href: subscribersCsvUrl() }, "Export CSV")));

  const searchInput = el("input", {
    id: "sub-search",
    type: "search",
    value: f.query,
    placeholder: "Search email or name (press /)",
    onInput: debounce((e) => { f.query = e.target.value.trim(); f.page = 1; loadSubscribers(); }, 300),
  });
  const setFilter = (key) => (v) => { f[key] = v; f.page = 1; loadSubscribers(); };

  canvas.appendChild(ledgerRow("FILTER", el(
    "div",
    { class: "filter-grid" },
    el("div", { class: "field filter-search" }, el("label", { class: "field-label", for: "sub-search" }, "Query"), searchInput),
    makeSelect("f-status", "Status", f.status, [["", "All"], ["subscribed", "subscribed"], ["pending", "pending"], ["unsubscribed", "unsubscribed"], ["bounced", "bounced"], ["complained", "complained"]], setFilter("status")),
    makeSelect("f-channel", "Wants", f.channel, [["", "All"], ["stable", "stable"], ["beta", "beta"]], setFilter("channel")),
    makeSelect("f-signup", "Signup build", f.signupBuild, [["", "All"], ["stable", "stable"], ["beta", "beta"], ["website", "website"], ["unknown", "unknown"]], setFilter("signupBuild")),
    makeSelect("f-current", "Current build", f.currentBuild, [["", "All"], ["stable", "stable"], ["beta", "beta"], ["unknown", "unknown"]], setFilter("currentBuild")),
    makeSelect("f-platform", "Platform", f.platform, [["", "All"], ["linux", "linux"], ["windows", "windows"], ["android", "android"], ["website", "website"]], setFilter("platform")),
    makeSelect("f-source", "Source", f.source, [["", "All"], ["website", "website"], ["linux", "linux"], ["windows", "windows"], ["android", "android"], ["unknown", "unknown"]], setFilter("source")),
  )));

  // Keep results in a dedicated slot so typing in search never destroys filter controls.
  canvas.appendChild(el("div", { id: "sub-results" }));
  renderSubscribersResults();
}

function renderSubscribersResults() {
  const resultsSlot = document.getElementById("sub-results");
  if (!resultsSlot) return;

  const f = state.subFilters;
  const d = state.subData;
  const headerSub = document.getElementById("sub-total-sub");
  const csvLink = document.getElementById("sub-csv-link");
  if (csvLink) csvLink.setAttribute("href", subscribersCsvUrl());

  if (!d) { if (headerSub) headerSub.textContent = "Loading subscribers..."; resultsSlot.replaceChildren(skeletonLedger(3)); return; }
  if (d.error) { if (headerSub) headerSub.textContent = "Error loading subscribers"; resultsSlot.replaceChildren(errorRow(`Failed to load subscribers: ${d.error}`, loadSubscribers)); return; }
  if (headerSub) headerSub.textContent = `${fmtNum(d.total)} matching`;

  if (!d.rows.length) {
    const hasFilters = Boolean(f.query || f.status || f.channel || f.signupBuild || f.currentBuild || f.platform || f.source);
    resultsSlot.replaceChildren(ledgerRow("0", el("div", { class: "state-box" },
      el("p", { class: "prose-note" }, hasFilters ? "No subscribers match the current filters." : "No subscribers yet. First entries arrive from the website signup form at /newsletter or the in-app release-notes prompt."),
      hasFilters ? el("div", {}, el("button", { type: "button", class: "btn btn-sm", onClick: () => { state.subFilters = { query: "", status: "", channel: "", signupBuild: "", currentBuild: "", platform: "", source: "", page: 1 }; render(); loadSubscribers(); } }, "Clear filters")) : null,
    )));
    return;
  }

  const table = dataTable([
    ["Subscriber", false, (s) => el("div", {}, el("div", { class: "cell-primary" }, s.email), s.name ? el("div", { class: "cell-secondary" }, s.name) : null)],
    ["Status", false, (s) => tag(s.status, s.status)],
    ["Signed up from", false, (s) => tag(s.signup_build_channel, s.signup_build_channel === "beta" ? "beta" : "muted")],
    ["Wants", false, (s) => tag(s.channel === "beta" ? "beta + stable" : "stable only", s.channel)],
    ["Platforms", false, (s) => el("span", { class: "mono" }, (s.platforms?.length ? s.platforms.map((p) => p.platform).join(", ") : s.source) || "—")],
    ["Signup ver", false, (s) => el("span", { class: "mono" }, s.signup_version || "—")],
    ["Created", true, (s) => fmtWhen(s.created_at)],
  ], d.rows, { activeId: state.activeSubId, onRowClick: openSubscriberDrawer });

  const totalPages = Math.max(1, Math.ceil(d.total / d.limit));
  const pager = el("div", { class: "pager" },
    el("span", {}, `Page ${d.page} of ${totalPages} · ${fmtNum(d.total)} total`),
    el("div", { class: "btn-group" },
      el("button", { type: "button", class: "btn btn-sm", disabled: d.page <= 1, onClick: () => { f.page -= 1; loadSubscribers(); } }, "Previous"),
      el("button", { type: "button", class: "btn btn-sm", disabled: d.page >= totalPages, onClick: () => { f.page += 1; loadSubscribers(); } }, "Next"),
    ),
  );
  resultsSlot.replaceChildren(ledgerRow(`${d.page}/${totalPages}`, el("div", {}, table, pager)));
}

function openSubscriberDrawer(sub, rowEl) {
  document.querySelectorAll("tr.is-active").forEach((tr) => tr.classList.remove("is-active"));
  if (rowEl) rowEl.classList.add("is-active");
  state.activeSubId = sub.id;

  const nameInput = el("input", { id: "d-sub-name", type: "text", value: sub.name || "", maxlength: 100, placeholder: "Optional name" });
  const nameErr = el("div", { class: "field-error" });
  const saveNameBtn = el("button", { type: "submit", class: "btn btn-sm" }, "Save name");

  const nameForm = el("form", {
    class: "field",
    onSubmit: async (e) => {
      e.preventDefault();
      saveNameBtn.disabled = true;
      nameErr.textContent = "";
      try {
        await api(`/subscribers/${sub.id}`, { method: "PATCH", body: { name: nameInput.value } });
        toast("Subscriber name updated.", "success");
        await loadSubscribers();
      } catch (err) { nameErr.textContent = `Failed: ${err.code}`; }
      finally { saveNameBtn.disabled = false; }
    },
  }, el("label", { class: "field-label", for: "d-sub-name" }, "Name"), el("div", { class: "btn-group" }, el("div", { style: "flex:1;min-width:160px" }, nameInput), saveNameBtn), nameErr);

  const patchField = async (body, msg) => {
    try {
      await api(`/subscribers/${sub.id}`, { method: "PATCH", body });
      toast(msg, "success");
      await loadSubscribers();
    } catch (err) { toast(`Update failed: ${err.code}`, "error"); }
  };

  const platRows = sub.platforms?.length
    ? kvList(sub.platforms.map((p) => [p.platform, `${p.version || "—"} · ${p.build || "—"} · ${fmtWhen(p.lastSeen)}`]))
    : el("p", { class: "prose-note" }, "No app platform pings recorded.");

  openDrawer(sub.email, el("div", { style: "display:grid;gap:18px" },
    el("div", { class: "drawer-section" }, el("h3", {}, "Record"), kvList([
      ["ID", sub.id],
      ["Status", tag(sub.status, sub.status)],
      ["Wants", tag(sub.channel === "beta" ? "beta + stable" : "stable only", sub.channel)],
      ["Linked installs", fmtNum(sub.linkedInstalls)],
      ["Created", fmtDateTime(sub.created_at)],
      sub.confirm_expires_at ? ["Confirm expires", fmtDateTime(sub.confirm_expires_at)] : null,
      ["Confirmed", fmtDateTime(sub.confirmed_at)],
      ["Unsubscribed", fmtDateTime(sub.unsubscribed_at)],
      ["Last seen", fmtDateTime(sub.last_seen_at)],
      ["Updated", fmtDateTime(sub.updated_at)],
    ])),
    el("div", { class: "drawer-section" }, el("h3", {}, "Provenance (read-only)"), el("p", { class: "prose-note", style: "margin-bottom:8px" }, "Provenance, never overwritten on later app updates."), kvList([
      ["Signed up from", sub.signup_build_channel],
      ["Signup version", sub.signup_version || "—"],
      ["Source", sub.source],
    ])),
    el("div", { class: "drawer-section" }, el("h3", {}, "Platforms"), platRows),
    el("div", { class: "drawer-section" }, el("h3", {}, "Actions"), nameForm,
      el("div", { class: "btn-group", style: "margin-top:14px" },
        el("button", { type: "button", class: "btn btn-sm", disabled: sub.channel === "stable", onClick: () => patchField({ channel: "stable" }, "Preference switched to stable.") }, "Switch to stable"),
        el("button", { type: "button", class: "btn btn-sm", disabled: sub.channel === "beta", onClick: () => patchField({ channel: "beta" }, "Preference switched to beta.") }, "Switch to beta"),
        sub.status !== "unsubscribed" ? el("button", { type: "button", class: "btn btn-sm", onClick: () => patchField({ status: "unsubscribed" }, `Unsubscribed ${sub.email}.`) }, "Unsubscribe") : null,
      ),
      el("div", { style: "margin-top:14px" }, confirmButton({
        label: "Delete subscriber", prompt: "Delete permanently?", confirmLabel: "Confirm delete", small: true,
        onConfirm: async () => {
          try {
            await api(`/subscribers/${sub.id}`, { method: "DELETE" });
            toast(`Deleted ${sub.email}.`, "success");
            closeDrawer({ restoreFocus: false });
            await loadSubscribers();
          } catch (err) { toast(`Delete failed: ${err.code}`, "error"); }
        },
      })),
    ),
  ), rowEl);
}

// --- Section: Campaigns --------------------------------------------------

function renderCampaignsList(canvas) {
  canvas.appendChild(pageHeader("MAIL", "Campaigns", el("p", { class: "page-sub" }, "Markdown newsletters, previews, and daily-capped batches."), el("button", { type: "button", class: "btn btn-primary", onClick: () => navigate("#campaigns/new") }, "New campaign")));
  const d = state.campaignsData;
  if (!d) { canvas.appendChild(skeletonLedger(3)); return; }
  if (d.error) { canvas.appendChild(errorRow(`Failed to load campaigns: ${d.error}`, loadCampaigns)); return; }
  if (!d.rows.length) {
    canvas.appendChild(ledgerRow("0", el("div", { class: "state-box" }, el("p", { class: "prose-note" }, "No campaigns yet. Start a draft to preview the email template and send a test."))));
    return;
  }

  canvas.appendChild(ledgerRow(`${d.rows.length}`, dataTable([
    ["Subject", false, (c) => c.subject],
    ["Audience", false, (c) => el("span", { class: "mono" }, `${audienceLabel(c.audience)}${c.platform ? ` · ${c.platform}` : ""}`)],
    ["Status", false, (c) => tag(c.status, c.status)],
    ["Sent / Total", true, (c) => (c.status === "draft" || c.status === "cancelled" ? `~${fmtNum(c.estimated)} est.` : `${fmtNum(c.sent_count)} / ${fmtNum(c.total)}${c.failed_count ? ` (${c.failed_count} fail)` : ""}`)],
    ["Created", true, (c) => fmtWhen(c.created_at)],
    ["Sent", true, (c) => fmtWhen(c.sent_at)],
  ], d.rows, { onRowClick: (c) => navigate(`#campaigns/${c.id}`) })));
}

function renderCampaignComposer(canvas) {
  const comp = state.composer;
  const isNew = state.route.param === "new";
  canvas.appendChild(pageHeader(isNew ? "NEW" : "EDIT", isNew ? "New campaign" : comp?.data?.subject || "Campaign", el("p", { class: "page-sub" }, comp?.data ? `${comp.data.status}${comp.data.id ? ` · ${comp.data.id}` : ""}` : "Draft composer"), el("a", { class: "btn-link", href: "#campaigns" }, "All campaigns")));

  if (!comp || (!isNew && !comp.data && !comp.error)) { canvas.appendChild(skeletonLedger(3)); return; }
  if (comp.error) { canvas.appendChild(errorRow(`Failed to load campaign: ${comp.error}`, () => loadCampaignDetail(state.route.param))); return; }

  const c = comp.data;
  const locked = c.status !== "draft";
  const subjInput = el("input", { id: "c-subject", type: "text", value: c.subject, maxlength: 200, disabled: locked, placeholder: "InterMux 3.1 release notes", onInput: () => { c.subject = subjInput.value; comp.dirty = true; } });
  const prevInput = el("input", { id: "c-preview", type: "text", value: c.preview, maxlength: 250, disabled: locked, placeholder: "Inbox preview snippet", onInput: () => { c.preview = prevInput.value; comp.dirty = true; } });
  const bodyArea = el("textarea", {
    id: "c-body", class: "mono-area", disabled: locked, placeholder: "## What changed\n\nWrite in Markdown...",
    onInput: () => { c.body_md = bodyArea.value; comp.dirty = true; },
    onKeydown: (e) => {
      if (e.key === "Tab" && !e.shiftKey && !e.ctrlKey && !e.metaKey) {
        e.preventDefault();
        const s = bodyArea.selectionStart;
        bodyArea.value = `${bodyArea.value.slice(0, s)}  ${bodyArea.value.slice(bodyArea.selectionEnd)}`;
        bodyArea.selectionStart = bodyArea.selectionEnd = s + 2;
        c.body_md = bodyArea.value;
        comp.dirty = true;
      } else if (e.key === "Escape") bodyArea.blur();
    },
  });
  bodyArea.value = c.body_md || "";

  const formErr = el("div", { class: "field-error" });
  const ensureSaved = async () => {
    if (!c.subject.trim()) { formErr.textContent = "Subject is required."; subjInput.focus(); throw new Error("subject_required"); }
    formErr.textContent = "";
    const payload = { subject: c.subject, preview: c.preview, body_md: c.body_md, audience: c.audience, platform: c.platform || "" };
    if (!c.id) {
      const created = await api("/campaigns", { method: "POST", body: payload });
      c.id = created.id;
      comp.dirty = false;
      history.replaceState(null, "", `#campaigns/${c.id}`);
      state.route = { section: "campaigns", param: c.id };
      await loadCampaignDetail(c.id);
      return c.id;
    }
    if (comp.dirty && c.status === "draft") {
      await api(`/campaigns/${c.id}`, { method: "PATCH", body: payload });
      comp.dirty = false;
      await loadCampaignDetail(c.id);
    }
    return c.id;
  };

  const listEst = state.campaignsData?.rows?.find((r) => r.id === c.id)?.estimated;
  const estCount = c.id ? (c.estimated ?? listEst) : null;
  const estLabel = estCount !== null && estCount !== undefined ? `~${fmtNum(estCount)} recipients` : "Save draft to estimate";
  const testInput = el("input", { id: "c-test-to", type: "email", placeholder: "test@example.com", style: "width:220px" });

  const actions = el("div", { class: "btn-group" },
    !locked ? el("button", { type: "button", class: "btn btn-primary", onClick: async () => { try { comp.dirty = true; await ensureSaved(); toast("Draft saved.", "success"); } catch (e) { if (e.message !== "subject_required") toast(`Save failed: ${e.code}`, "error"); } } }, "Save draft") : null,
    el("button", { type: "button", class: "btn", onClick: async () => { try { const id = await ensureSaved(); comp.preview = await api(`/campaigns/${id}/preview`, { method: "POST", body: { subject: c.subject, preview: c.preview, body_md: c.body_md } }); render(); } catch (e) { if (e.message !== "subject_required") toast(`Preview failed: ${e.code}`, "error"); } } }, "Preview"),
    c.status === "draft" || c.status === "cancelled" ? el("button", { type: "button", class: "btn", onClick: async () => { try { const id = await ensureSaved(); const res = await api(`/campaigns/${id}/queue`, { method: "POST", body: {} }); toast(`Queued for ${fmtNum(res.total)} recipients.`, "success"); await loadCampaignDetail(id); } catch (e) { if (e.message !== "subject_required") toast(`Queue failed: ${e.code}`, "error"); } } }, "Queue") : null,
    el("span", { class: "mono muted", style: "font-size:12px" }, estLabel),
    c.status === "queued" || c.status === "sending" ? el("button", {
      type: "button", class: "btn btn-primary",
      onClick: async () => {
        try {
          const res = await api(`/campaigns/${c.id}/batch`, { method: "POST", body: {} });
          const summary = `Attempted ${res.attempted}: ${res.sent} sent, ${res.failed} failed, ${res.skipped} skipped, ${res.remaining} left${res.cappedByDailyLimit ? " (daily cap reached)" : ""}`;
          await loadCampaignDetail(c.id);
          if (state.composer) { state.composer.batchResult = summary; render(); }
          toast(`Batch complete: ${res.sent} sent, ${res.remaining} remaining.`, "success");
        } catch (err) { toast(`Batch failed: ${err.code}`, "error"); }
      },
    }, "Send next batch") : null,
    c.id && (c.status === "queued" || c.status === "sending") ? confirmButton({
      label: "Cancel campaign", prompt: "Stop remaining?", confirmLabel: "Confirm cancel", cancelLabel: "Keep",
      onConfirm: async () => { try { const res = await api(`/campaigns/${c.id}/cancel`, { method: "POST", body: {} }); toast(`Cancelled (${res.stopped} stopped).`, "success"); await loadCampaignDetail(c.id); } catch (e) { toast(`Cancel failed: ${e.code}`, "error"); } },
    }) : null,
    c.id && c.status !== "sending" ? confirmButton({
      label: "Delete", prompt: "Delete campaign?", small: true,
      onConfirm: async () => { try { await api(`/campaigns/${c.id}`, { method: "DELETE" }); toast("Campaign deleted.", "success"); state.composer = null; navigate("#campaigns"); } catch (e) { toast(`Delete failed: ${e.code}`, "error"); } },
    }) : null,
  );

  const testBar = el("div", { class: "btn-group", style: "padding-top:10px;border-top:1px solid var(--hairline)" },
    el("label", { class: "field-label", for: "c-test-to" }, "Test email"), testInput,
    el("button", { type: "button", class: "btn btn-sm", onClick: async () => {
      const to = testInput.value.trim();
      if (!to.includes("@")) { toast("Enter a valid test email address.", "error"); testInput.focus(); return; }
      try {
        const id = await ensureSaved();
        const res = await api(`/campaigns/${id}/test`, { method: "POST", body: { to } });
        comp.testResult = res.ok ? `Sent via ${res.transport}` : `Failed: ${res.error || "send_error"}`;
        toast(res.ok ? `Test email sent via ${res.transport}.` : `Test failed: ${res.error || "send_error"}`, res.ok ? "success" : "error");
        render();
      } catch (e) { if (e.message !== "subject_required") toast(`Test send failed: ${e.code}`, "error"); }
    } }, "Send test"),
    comp.testResult ? el("span", { class: "mono muted", style: "font-size:12px" }, comp.testResult) : null,
  );

  const audSel = makeSelect("c-audience", "Audience", c.audience, [["all", "Everyone (all confirmed)"], ["beta", "Beta-aware (channel = beta)"], ["stable", "Stable-only (channel = stable)"]], (v) => { c.audience = v; comp.dirty = true; });
  const platSel = makeSelect("c-platform", "Platform filter", c.platform || "", [["", "Any platform"], ["linux", "linux"], ["windows", "windows"], ["android", "android"], ["website", "website"]], (v) => { c.platform = v || null; comp.dirty = true; });
  if (locked) { audSel.querySelector("select").disabled = true; platSel.querySelector("select").disabled = true; }

  canvas.appendChild(ledgerRow("WRITE", el("div", { class: "composer-grid" },
    fieldWrap("c-subject", "Subject", subjInput),
    fieldWrap("c-preview", "Preview text", prevInput),
    el("div", { class: "composer-meta-grid" }, audSel, platSel),
    el("div", { class: "field" }, el("label", { class: "field-label", for: "c-body" }, "Markdown body"), bodyArea, el("p", { class: "prose-note" }, "Markdown subset: # headings, **bold**, *italic*, ~~strike~~, [links](https://...), - / 1. lists, > quotes, --- rules, `code`. Raw HTML is escaped. Tab indents; Esc exits editor.")),
    formErr, actions,
    comp.batchResult ? el("div", { class: "mono muted", style: "font-size:12px" }, comp.batchResult) : null,
    testBar,
  )));

  if (c.status !== "draft") {
    const rt = state.runtime;
    const capNote = rt ? `Daily cap: ${rt.sentToday} / ${rt.dailySendLimit} sent today${rt.sentToday >= rt.dailySendLimit ? " — next batch tomorrow." : "."}` : "Batches obey the daily send limit.";
    const bk = (comp.breakdown || []).map((b) => `${b.status}: ${fmtNum(b.n)}`).join(" · ");
    canvas.appendChild(ledgerRow("STATE", kvList([
      ["Status", tag(c.status, c.status)],
      ["Progress", `${fmtNum(c.sent_count)} / ${fmtNum(c.total)} sent · ${fmtNum(c.failed_count)} failed`],
      bk ? ["Recipients", bk] : null,
      ["Sending cap", capNote],
    ], "margin-top:0;max-width:820px")));
  }

  if (comp.preview) {
    canvas.appendChild(ledgerRow("VIEW", el("div", { style: "display:grid;gap:12px;max-width:820px" },
      el("div", { class: "section-head" }, el("h2", { class: "section-title" }, `Preview: ${comp.preview.subject}`), el("span", { class: "section-meta" }, "sandboxed srcdoc")),
      el("iframe", { class: "preview-frame", title: "Email HTML preview", sandbox: "allow-same-origin", srcdoc: comp.preview.html || "" }),
      el("h3", { class: "field-label", style: "margin:4px 0 0" }, "Plain-text alternative"),
      el("pre", { class: "plain-pre" }, comp.preview.text || ""),
    )));
  }
}

// --- Section: Outbox -----------------------------------------------------

function renderOutbox(canvas) {
  const d = state.outboxData;
  const clearBtn = confirmButton({
    label: "Clear outbox", prompt: "Clear all?", disabled: !d?.rows?.length,
    onConfirm: async () => {
      try {
        await api("/outbox", { method: "DELETE" });
        toast("Outbox cleared.", "success");
        closeDrawer({ restoreFocus: false });
        await loadOutbox();
      } catch (err) { toast(`Clear failed: ${err.code}`, "error"); }
    },
  });

  canvas.appendChild(pageHeader("DEV", "Outbox", el("p", { class: "page-sub" }, d ? `Transport: ${d.transport}` : "Local mail sink"), clearBtn));
  canvas.appendChild(ledgerRow("NOTE", el("p", { class: "prose-note" }, "Captured messages appear here only while mail transport is \"outbox\" (development). With Resend configured, mail delivers directly and this tab stays empty.")));

  if (!d) { canvas.appendChild(skeletonLedger(2)); return; }
  if (d.error) { canvas.appendChild(errorRow(`Failed to load outbox: ${d.error}`, loadOutbox)); return; }
  if (!d.rows.length) { canvas.appendChild(ledgerRow("0", el("p", { class: "prose-note" }, "Outbox is empty."))); return; }

  canvas.appendChild(ledgerRow(`${d.rows.length}`, dataTable([
    ["To", false, (m) => el("span", { class: "mono" }, m.to_address)],
    ["Subject", false, (m) => m.subject],
    ["Purpose", false, (m) => el("span", { class: "mono" }, m.purpose)],
    ["Time", true, (m) => fmtWhen(m.created_at)],
  ], d.rows, { activeId: state.activeOutboxId, onRowClick: (m, tr) => openOutboxMessage(m.id, tr) })));
}

async function openOutboxMessage(id, rowEl) {
  document.querySelectorAll("tr.is-active").forEach((tr) => tr.classList.remove("is-active"));
  if (rowEl) rowEl.classList.add("is-active");
  state.activeOutboxId = id;
  try {
    const mail = await api(`/outbox/${id}`);
    openDrawer(mail.subject, el("div", { style: "display:grid;gap:16px" },
      kvList([["To", mail.to_address], ["Time", fmtDateTime(mail.created_at)]]),
      el("h3", { class: "field-label", style: "margin:0" }, "HTML body"),
      el("iframe", { class: "preview-frame", title: "Outbox HTML preview", sandbox: "allow-same-origin", srcdoc: mail.html || "" }),
      el("h3", { class: "field-label", style: "margin:0" }, "Plain text"),
      el("pre", { class: "plain-pre" }, mail.text || ""),
    ), rowEl);
  } catch (err) { toast(`Failed to open message: ${err.code}`, "error"); }
}

// --- Section: Settings ---------------------------------------------------

function renderSettings(canvas) {
  canvas.appendChild(pageHeader("CONF", "Settings", el("p", { class: "page-sub" }, "Sender identity, daily send limit, and public signup switch.")));
  const d = state.settingsData;
  if (!d) { canvas.appendChild(skeletonLedger(3)); return; }
  if (d.error) { canvas.appendChild(errorRow(`Failed to load settings: ${d.error}`, loadSettings)); return; }

  const orig = d.settings || {};
  const fields = {
    from_name: el("input", { id: "s-from-name", type: "text", value: orig.from_name ?? "", maxlength: 250 }),
    from_address: el("input", { id: "s-from-address", type: "email", value: orig.from_address ?? "", maxlength: 250 }),
    reply_to: el("input", { id: "s-reply-to", type: "email", value: orig.reply_to ?? "", maxlength: 250 }),
    footer_address: el("input", { id: "s-footer", type: "text", value: orig.footer_address ?? "", maxlength: 250 }),
    daily_send_limit: el("input", { id: "s-limit", type: "number", min: 1, max: 5000, value: orig.daily_send_limit ?? "90" }),
  };

  let signupState = orig.public_signup === "off" ? "off" : "on";
  const toggleBtn = el("button", {
    type: "button", class: "btn switch-btn", "aria-pressed": signupState === "on" ? "true" : "false",
    onClick: () => {
      signupState = signupState === "on" ? "off" : "on";
      toggleBtn.setAttribute("aria-pressed", signupState === "on" ? "true" : "false");
      toggleBtn.replaceChildren(tag(signupState, signupState === "on" ? "on" : "muted"));
    },
  }, tag(signupState, signupState === "on" ? "on" : "muted"));

  const formErr = el("div", { class: "field-error" });
  const saveBtn = el("button", { type: "submit", class: "btn btn-primary" }, "Save changes");

  const form = el("form", {
    class: "composer-grid", style: "max-width:560px",
    onSubmit: async (e) => {
      e.preventDefault();
      formErr.textContent = "";
      const changed = {};
      for (const [k, input] of Object.entries(fields)) {
        if (input.value !== String(orig[k] ?? "")) changed[k] = input.value;
      }
      if (signupState !== (orig.public_signup === "off" ? "off" : "on")) changed.public_signup = signupState;
      if (!Object.keys(changed).length) { toast("No changes to save.", "info"); return; }
      saveBtn.disabled = true;
      try {
        const res = await api("/settings", { method: "PUT", body: changed });
        state.settingsData = res;
        state.runtime = res.runtime;
        toast("Settings saved.", "success");
        render();
      } catch (err) { formErr.textContent = `Save failed: ${err.code}`; }
      finally { saveBtn.disabled = false; }
    },
  },
    fieldWrap("s-from-name", "From name", fields.from_name),
    fieldWrap("s-from-address", "From address", fields.from_address),
    fieldWrap("s-reply-to", "Reply-to", fields.reply_to),
    fieldWrap("s-footer", "Footer postal address", fields.footer_address),
    fieldWrap("s-limit", "Daily send limit (1–5000)", fields.daily_send_limit),
    el("div", { class: "switch-row" }, el("div", {}, el("div", { style: "font-weight:500" }, "Public website signup"), el("div", { class: "prose-note" }, "Allow new signups from /api/newsletter/subscribe.")), toggleBtn),
    formErr,
    el("div", { class: "btn-group" }, saveBtn, el("span", { class: "prose-note" }, "To send a test email, open a campaign in ", el("a", { href: "#campaigns" }, "Campaigns"), ".")),
  );
  canvas.appendChild(ledgerRow("EDIT", form));

  const rt = d.runtime || {};
  canvas.appendChild(ledgerRow("RUN", el("div", { style: "max-width:560px" },
    el("div", { class: "section-head" }, el("h2", { class: "section-title" }, "Worker runtime"), el("span", { class: "section-meta" }, rt.environment || "dev")),
    kvList([
      ["Mail transport", tag(rt.mailMode || "outbox", rt.mailMode === "resend" ? "sent" : "pending")],
      ["Sent today / limit", `${fmtNum(rt.sentToday)} / ${fmtNum(rt.dailySendLimit)}`],
      ["Site origin", rt.siteOrigin || "—"],
      ["Environment", rt.environment || "—"],
    ]),
  )));
}

// --- Data Loaders --------------------------------------------------------

async function loadOverview() {
  state.overviewData = null; render();
  try {
    const res = await api(`/overview?days=${state.overviewDays}`);
    state.overviewData = res;
    state.counts.subscribers = res.cards.subscribed;
    render();
  } catch (err) { if (err.status !== 401) { state.overviewData = { error: err.code }; render(); } }
}

async function loadSubscribers() {
  try {
    const res = await api(`/subscribers${queryString({ ...state.subFilters, limit: 25 })}`);
    state.subData = res;
    if (state.activeSubId) {
      const updated = res.rows.find((r) => r.id === state.activeSubId);
      if (updated) openSubscriberDrawer(updated);
      else closeDrawer({ restoreFocus: false });
    }
    renderSubscribersResults();
  } catch (err) { if (err.status !== 401) { state.subData = { error: err.code }; renderSubscribersResults(); } }
}

async function loadCampaigns() {
  state.campaignsData = null; render();
  try {
    const res = await api("/campaigns");
    state.campaignsData = res;
    state.counts.campaigns = res.rows.length;
    render();
  } catch (err) { if (err.status !== 401) { state.campaignsData = { error: err.code }; render(); } }
}

async function loadCampaignDetail(id) {
  if (id === "new") {
    state.composer = { data: { id: null, subject: "", preview: "", body_md: "", audience: "all", platform: null, status: "draft" }, dirty: false, preview: null, breakdown: [], testResult: "", batchResult: "" };
    render();
    return;
  }
  const samePreview = state.composer?.data?.id === id ? state.composer.preview : null;
  state.composer = { data: null, dirty: false, preview: samePreview };
  render();
  try {
    const res = await api(`/campaigns/${id}`);
    state.composer = { data: res.campaign, dirty: false, preview: samePreview, breakdown: res.breakdown || [], testResult: "", batchResult: "" };
    render();
  } catch (err) { if (err.status !== 401) { state.composer = { error: err.code }; render(); } }
}

async function loadOutbox() {
  state.outboxData = null; render();
  try {
    const res = await api("/outbox");
    state.outboxData = res;
    state.counts.outbox = res.rows.length;
    render();
  } catch (err) { if (err.status !== 401) { state.outboxData = { error: err.code }; render(); } }
}

async function loadSettings() {
  state.settingsData = null; render();
  try {
    const res = await api("/settings");
    state.settingsData = res;
    state.runtime = res.runtime;
    render();
  } catch (err) { if (err.status !== 401) { state.settingsData = { error: err.code }; render(); } }
}

// --- Shell, Routing & Boot -----------------------------------------------

function buildRail() {
  const sec = state.route.section;
  const transport = state.runtime?.mailMode || "outbox";
  const navDefs = [
    ["overview", "Overview", null],
    ["subscribers", "Subscribers", state.counts.subscribers],
    ["campaigns", "Campaigns", state.counts.campaigns],
    ["outbox", "Outbox", state.counts.outbox],
    ["settings", "Settings", null],
  ];
  return el("aside", { id: "rail-el", class: "rail", "aria-label": "Sections" },
    el("div", { class: "rail-head" },
      el("a", { class: "wordmark", href: "#overview" }, "InterMux"),
      el("div", { class: "rail-status" }, el("span", { class: `status-dot${transport === "outbox" ? " is-amber" : ""}` }), el("span", {}, `signed in · ${transport}`)),
    ),
    el("nav", { class: "rail-nav" }, navDefs.map(([id, label, count]) =>
      el("a", { href: `#${id}`, class: `nav-item${sec === id ? " is-active" : ""}`, "aria-current": sec === id ? "page" : null },
        el("span", { class: "nav-item-label" }, icon(id), label),
        count !== null && count !== undefined ? el("span", { class: "nav-count" }, fmtNum(count)) : null,
      ),
    )),
    el("div", { class: "rail-foot" }, el("button", {
      type: "button", class: "btn btn-ghost btn-sm",
      onClick: async () => { try { await api("/logout", { method: "POST", body: {} }); } catch {} closeDrawer({ restoreFocus: false }); state.authed = false; state.loginError = ""; render(); },
    }, icon("logout"), "Log out")),
  );
}

function render() {
  if (state.authed === null) { appEl.replaceChildren(el("div", { class: "login-wrap" }, el("div", { class: "mono muted" }, "Checking session..."))); return; }
  if (!state.authed) { renderLogin(); return; }
  const sec = state.route.section;
  const canvas = el("main", { class: "canvas" });
  if (sec === "overview") renderOverview(canvas);
  else if (sec === "subscribers") renderSubscribers(canvas);
  else if (sec === "campaigns") (state.route.param ? renderCampaignComposer : renderCampaignsList)(canvas);
  else if (sec === "outbox") renderOutbox(canvas);
  else if (sec === "settings") renderSettings(canvas);
  appEl.replaceChildren(el("div", { class: "shell" }, buildRail(), canvas));
}

function parseHash() {
  const [head, tail] = location.hash.replace(/^#/, "").trim().split("/");
  if (head === "campaigns") return { section: "campaigns", param: tail || null };
  return SECTIONS.includes(head) ? { section: head, param: null } : { section: "overview", param: null };
}

function navigate(hash) {
  if (location.hash === hash) onRoute();
  else location.hash = hash;
}

async function onRoute() {
  closeDrawer({ restoreFocus: false });
  state.route = parseHash();
  if (!state.authed) return;
  const { section, param } = state.route;
  if (section === "overview") await loadOverview();
  else if (section === "subscribers") { render(); await loadSubscribers(); }
  else if (section === "campaigns") await (param ? loadCampaignDetail(param) : loadCampaigns());
  else if (section === "outbox") await loadOutbox();
  else if (section === "settings") await loadSettings();
}

async function bootstrapAfterLogin() {
  if (!location.hash) history.replaceState(null, "", "#overview");
  state.route = parseHash();
  render();
  Promise.allSettled([
    api("/settings").then((r) => { state.settingsData = state.settingsData || r; state.runtime = r.runtime; }),
    api("/overview?days=30").then((r) => { state.counts.subscribers = r.cards.subscribed; }),
    api("/campaigns").then((r) => { state.counts.campaigns = r.rows.length; }),
    api("/outbox").then((r) => { state.counts.outbox = r.rows.length; }),
  ]).then(() => { if (state.authed) document.getElementById("rail-el")?.replaceWith(buildRail()); });
  await onRoute();
}

window.addEventListener("hashchange", onRoute);

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && (state.activeSubId || state.activeOutboxId)) { closeDrawer(); return; }
  if (e.key === "/" && state.authed && state.route.section === "subscribers" && !["INPUT", "TEXTAREA", "SELECT"].includes(document.activeElement?.tagName)) {
    const search = document.getElementById("sub-search");
    if (search) { e.preventDefault(); search.focus(); }
  }
});

(async function init() {
  render();
  try {
    const sess = await api("/session");
    state.authed = Boolean(sess.admin);
    if (state.authed) await bootstrapAfterLogin();
    else render();
  } catch (err) {
    state.authed = false;
    state.loginError = err.status === 401 ? "" : `Session check failed (${err.code}).`;
    render();
  }
})();
