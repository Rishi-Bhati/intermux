/**
 * End-to-end smoke test against a running Worker (local or deployed).
 *
 *   BASE_URL=http://127.0.0.1:8787 ADMIN_PASSWORD=... node scripts/smoke.mjs
 *
 * Creates a throwaway campaign, previews it, test-sends into the outbox, and deletes it.
 * It never queues a campaign for real recipients.
 */
const base = (process.env.BASE_URL ?? "http://127.0.0.1:8787").replace(/\/+$/, "");
const password = process.env.ADMIN_PASSWORD;

if (!password) {
  console.error("ADMIN_PASSWORD is required");
  process.exit(1);
}

let cookie = "";
let failures = 0;

function check(name, condition, detail = "") {
  if (condition) {
    console.log(`  ok   ${name}`);
  } else {
    failures += 1;
    console.log(`  FAIL ${name}${detail ? ` — ${detail}` : ""}`);
  }
}

async function call(path, init = {}) {
  const res = await fetch(`${base}${path}`, {
    ...init,
    headers: {
      cookie,
      ...(init.body ? { "content-type": "application/json" } : {}),
      ...(init.method && init.method !== "GET" ? { "x-intermux-admin": "1" } : {}),
      ...(init.headers ?? {}),
    },
  });
  const setCookie = res.headers.get("set-cookie");
  if (setCookie) cookie = setCookie.split(";")[0];
  const text = await res.text();
  let body = null;
  try {
    body = JSON.parse(text);
  } catch {
    body = text;
  }
  return { status: res.status, body, text };
}

const health = await call("/health");
check("health", health.status === 200 && health.body.ok === true, String(health.status));

const session = await call("/api/newsletter/admin/session");
check("session is signed out", session.body?.admin === false);

const badLogin = await call("/api/newsletter/admin/login", {
  method: "POST",
  body: JSON.stringify({ password: `${password}-wrong` }),
});
check("wrong password rejected", badLogin.status === 401);

const login = await call("/api/newsletter/admin/login", {
  method: "POST",
  body: JSON.stringify({ password }),
});
check("login", login.status === 200 && login.body.admin === true, login.text.slice(0, 120));

const overview = await call("/api/newsletter/admin/overview");
check("overview", overview.status === 200 && typeof overview.body?.cards?.subscribed === "number");

const subs = await call("/api/newsletter/admin/subscribers?limit=1");
check("subscribers list", subs.status === 200 && Array.isArray(subs.body?.rows));
check("no confirm hash in payload", !JSON.stringify(subs.body ?? {}).includes("confirm_hash\":"));

const csv = await call("/api/newsletter/admin/subscribers.csv?limit=1");
check("csv export", csv.status === 200 && csv.text.startsWith("email,name,status"));

const created = await call("/api/newsletter/admin/campaigns", {
  method: "POST",
  body: JSON.stringify({ subject: "Smoke test", body_md: "Hello **world**." }),
});
check("create campaign", created.status === 201 && Boolean(created.body?.id), created.text.slice(0, 120));
const id = created.body?.id;

if (id) {
  const preview = await call(`/api/newsletter/admin/campaigns/${id}/preview`, {
    method: "POST",
    body: JSON.stringify({}),
  });
  check(
    "preview renders html",
    preview.status === 200 && String(preview.body?.html ?? "").includes("<!doctype html>"),
  );

  const test = await call(`/api/newsletter/admin/campaigns/${id}/test`, {
    method: "POST",
    body: JSON.stringify({ to: "smoke@example.com" }),
  });
  check("test send accepted", test.status === 200 && test.body?.ok === true, test.text.slice(0, 120));

  const noHeader = await fetch(`${base}/api/newsletter/admin/campaigns/${id}`, {
    method: "DELETE",
    headers: { cookie },
  });
  check("mutation without header blocked", noHeader.status === 403);

  const removed = await call(`/api/newsletter/admin/campaigns/${id}`, { method: "DELETE" });
  check("delete campaign", removed.status === 200);
}

const outbox = await call("/api/newsletter/admin/outbox");
check("outbox readable", outbox.status === 200 && Array.isArray(outbox.body?.rows));

const settings = await call("/api/newsletter/admin/settings");
check("settings readable", settings.status === 200 && Boolean(settings.body?.settings));

const logout = await call("/api/newsletter/admin/logout", { method: "POST", body: "{}" });
check("logout", logout.status === 200);

console.log(failures === 0 ? "\nall checks passed" : `\n${failures} check(s) failed`);
process.exit(failures === 0 ? 0 : 1);
