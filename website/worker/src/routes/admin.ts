import type { Env } from "../env";
import { now, uuid, siteOrigin } from "../env";
import {
  all,
  one,
  run,
  LIMITS,
  normalizeName,
  type CampaignRow,
  type SubscriberRow,
  type SubscriberStatus,
} from "../db";
import { fail, html, int, json, ok, readJson, str, ADMIN_HEADER, methodNotAllowed } from "../http";
import {
  clearCookie,
  isAdmin,
  jsonWithCookie,
  readCookie,
  requireAdmin,
  sessionCookie,
  signSession,
  verifyPassword,
} from "../auth";
import { allow } from "../ratelimit";
import { renderEmail } from "../template";
import { sendMessage } from "../mail";
import { estimate, queueCampaign, sendBatch } from "../campaigns";
import { sentToday } from "../mail";
import { mailConfig } from "../settings";
import { linkToken } from "../tokens";

const SUB_STATUSES: SubscriberStatus[] = [
  "pending",
  "subscribed",
  "unsubscribed",
  "bounced",
  "complained",
];

const DAY_MS = 86_400_000;

export async function handleAdmin(request: Request, env: Env, url: URL): Promise<Response> {
  const path = url.pathname.replace(/\/+$/, "");
  const rest = path.slice("/api/newsletter/admin".length) || "/";
  const method = request.method.toUpperCase();

  // --- auth -------------------------------------------------------------
  if (rest === "/login" && method === "POST") return login(request, env);
  if (rest === "/logout" && method === "POST") {
    return json({ ok: true }, 200, { "set-cookie": clearCookie() });
  }
  if (rest === "/session" && method === "GET") {
    return json({ ok: true, admin: await isAdmin(request, env) });
  }

  const denied = await requireAdmin(request, env);
  if (denied) return denied;

  // --- overview ---------------------------------------------------------
  if (rest === "/overview" && method === "GET") return overview(env, url);

  // --- subscribers ------------------------------------------------------
  if (rest === "/subscribers" && method === "GET") return subscriberList(env, url);
  if (rest === "/subscribers.csv" && method === "GET") return subscriberCsv(env, url);
  if (rest.startsWith("/subscribers/") && method === "PATCH") {
    return patchSubscriber(request, env, rest.slice("/subscribers/".length));
  }
  if (rest.startsWith("/subscribers/") && method === "DELETE") {
    return deleteSubscriber(env, rest.slice("/subscribers/".length));
  }

  // --- campaigns --------------------------------------------------------
  if (rest === "/campaigns" && method === "GET") return campaignList(env);
  if (rest === "/campaigns" && method === "POST") return createCampaign(request, env);

  const campaignMatch = /^\/campaigns\/([a-f0-9-]{36})(\/[a-z]+)?$/.exec(rest);
  if (campaignMatch) {
    const id = campaignMatch[1]!;
    const action = campaignMatch[2] ?? "";
    if (action === "" && method === "GET") return getCampaign(env, id);
    if (action === "" && method === "PATCH") return patchCampaign(request, env, id);
    if (action === "" && method === "DELETE") return deleteCampaign(env, id);
    if (action === "/preview" && method === "POST") return previewCampaign(request, env, id);
    if (action === "/test" && method === "POST") return testCampaign(request, env, id);
    if (action === "/queue" && method === "POST") return queue(env, id);
    if (action === "/batch" && method === "POST") return batch(request, env, id);
    if (action === "/cancel" && method === "POST") return cancel(env, id);
  }

  // --- outbox (development transport) -----------------------------------
  if (rest === "/outbox" && method === "GET") return outbox(env);
  if (rest === "/outbox" && method === "DELETE") {
    await run(env.DB, "DELETE FROM mail_outbox");
    return ok({ cleared: true });
  }
  const mailMatch = /^\/outbox\/([a-f0-9-]{36})$/.exec(rest);
  if (mailMatch && method === "GET") return readOutboxMail(env, mailMatch[1]!);

  // --- settings ---------------------------------------------------------
  if (rest === "/settings" && method === "GET") return settings(env);
  if (rest === "/settings" && method === "PUT") return saveSettings(request, env);

  return fail("not_found", 404);
}

async function login(request: Request, env: Env): Promise<Response> {
  if (!(await allow(env, request, "admin_login", 20, 900))) {
    return fail("too_many_attempts", 429);
  }
  const body = await readJson(request);
  const password = str(body?.password, 200);
  if (!password) return fail("password_required", 400);
  if (!env.ADMIN_PASSWORD_HASH) return fail("admin_not_configured", 500);
  if (!(await verifyPassword(password, env.ADMIN_PASSWORD_HASH))) {
    return fail("invalid_password", 401);
  }
  const token = await signSession(env);
  return jsonWithCookie({ ok: true, admin: true }, sessionCookie(token));
}

function paging(url: URL): { limit: number; offset: number; page: number } {
  const limit = Math.min(Math.max(int(url.searchParams.get("limit"), 25), 1), 200);
  const page = Math.max(int(url.searchParams.get("page"), 1), 1);
  return { limit, offset: (page - 1) * limit, page };
}

interface Filter {
  where: string[];
  args: unknown[];
}

function subscriberFilter(url: URL): Filter {
  const where: string[] = [];
  const args: unknown[] = [];

  const q = str(url.searchParams.get("query"), 120);
  if (q) {
    where.push("(s.email LIKE ? OR COALESCE(s.name,'') LIKE ?)");
    args.push(`%${q}%`, `%${q}%`);
  }
  const status = str(url.searchParams.get("status"), 20);
  if (SUB_STATUSES.includes(status as SubscriberStatus)) {
    where.push("s.status = ?");
    args.push(status);
  }
  const channel = str(url.searchParams.get("channel"), 20);
  if (channel === "stable" || channel === "beta") {
    where.push("s.channel = ?");
    args.push(channel);
  }
  const signupBuild = str(url.searchParams.get("signupBuild"), 20);
  if (["stable", "beta", "website", "unknown"].includes(signupBuild)) {
    where.push("s.signup_build_channel = ?");
    args.push(signupBuild);
  }
  const source = str(url.searchParams.get("source"), 20);
  if (["website", "linux", "windows", "android", "unknown"].includes(source)) {
    where.push("s.source = ?");
    args.push(source);
  }
  const platform = str(url.searchParams.get("platform"), 20);
  if (["linux", "windows", "android", "website"].includes(platform)) {
    where.push(
      "EXISTS (SELECT 1 FROM subscriber_platforms p WHERE p.subscriber_id = s.id AND p.platform = ?)",
    );
    args.push(platform);
  }
  const currentBuild = str(url.searchParams.get("currentBuild"), 20);
  if (["stable", "beta", "unknown"].includes(currentBuild)) {
    where.push(
      "EXISTS (SELECT 1 FROM subscriber_platforms p WHERE p.subscriber_id = s.id AND p.last_build_channel = ?)",
    );
    args.push(currentBuild);
  }
  return { where, args };
}

async function overview(env: Env, url: URL): Promise<Response> {
  const db = env.DB;
  const days = Math.min(Math.max(int(url.searchParams.get("days"), 30), 7), 90);

  const counts = await one<{
    subscribed: number;
    pending: number;
    unsubscribed: number;
    bounced: number;
    complained: number;
    beta_pref: number;
    beta_signup: number;
    website: number;
  }>(
    db,
    `SELECT
       SUM(CASE WHEN status = 'subscribed' THEN 1 ELSE 0 END) AS subscribed,
       SUM(CASE WHEN status = 'pending' THEN 1 ELSE 0 END) AS pending,
       SUM(CASE WHEN status = 'unsubscribed' THEN 1 ELSE 0 END) AS unsubscribed,
       SUM(CASE WHEN status = 'bounced' THEN 1 ELSE 0 END) AS bounced,
       SUM(CASE WHEN status = 'complained' THEN 1 ELSE 0 END) AS complained,
       SUM(CASE WHEN status = 'subscribed' AND channel = 'beta' THEN 1 ELSE 0 END) AS beta_pref,
       SUM(CASE WHEN status = 'subscribed' AND signup_build_channel = 'beta' THEN 1 ELSE 0 END) AS beta_signup,
       SUM(CASE WHEN signup_build_channel = 'website' THEN 1 ELSE 0 END) AS website
     FROM subscribers`,
  );

  const skipped = await one<{ n: number }>(
    db,
    `SELECT COUNT(*) AS n FROM (
       SELECT install_id FROM install_events
       WHERE event IN ('deferred','never')
         AND install_id NOT IN (SELECT install_id FROM subscriber_installs)
       GROUP BY install_id)`,
  );

  const promptEvents = await one<{ shown: number; skipped: number; subscribed: number }>(
    db,
    `SELECT
       SUM(CASE WHEN event = 'prompt_shown' THEN 1 ELSE 0 END) AS shown,
       SUM(CASE WHEN event IN ('deferred','never') THEN 1 ELSE 0 END) AS skipped,
       SUM(CASE WHEN event = 'subscribed' THEN 1 ELSE 0 END) AS subscribed
     FROM install_events`,
  );

  const currentBeta = await one<{ n: number }>(
    db,
    `SELECT COUNT(DISTINCT p.subscriber_id) AS n FROM subscriber_platforms p
     JOIN subscribers s ON s.id = p.subscriber_id
     WHERE p.last_build_channel = 'beta' AND s.status = 'subscribed'`,
  );

  const platforms = await all<{ platform: string; n: number }>(
    db,
    `SELECT p.platform AS platform, COUNT(*) AS n FROM subscriber_platforms p
     JOIN subscribers s ON s.id = p.subscriber_id
     WHERE s.status = 'subscribed' GROUP BY p.platform ORDER BY n DESC`,
  );

  const since = new Date(Date.now() - (days - 1) * DAY_MS).toISOString().slice(0, 10);
  const series = await all<{ day: string; n: number }>(
    db,
    `SELECT substr(created_at, 1, 10) AS day, COUNT(*) AS n FROM subscribers
     WHERE substr(created_at, 1, 10) >= ? GROUP BY day ORDER BY day`,
    since,
  );

  const byBuild = await all<{ channel: string; n: number }>(
    db,
    `SELECT signup_build_channel AS channel, COUNT(*) AS n FROM subscribers
     WHERE status = 'subscribed' GROUP BY signup_build_channel`,
  );

  const recent = await all<CampaignRow>(
    db,
    `SELECT id, subject, audience, status, total, sent_count, failed_count, created_at, sent_at,
       queued_at, preview, body_md, platform, updated_at FROM campaigns
     ORDER BY created_at DESC LIMIT 5`,
  );

  const sent = await sentToday(env);
  const config = await mailConfig(env);
  const limit = config.dailySendLimit;

  const map = new Map(series.map((r) => [r.day, r.n]));
  const outSeries: { day: string; n: number }[] = [];
  for (let i = days - 1; i >= 0; i--) {
    const day = new Date(Date.now() - i * DAY_MS).toISOString().slice(0, 10);
    outSeries.push({ day, n: map.get(day) ?? 0 });
  }

  const subscribed = counts?.subscribed ?? 0;
  const skippedN = skipped?.n ?? 0;
  return json({
    ok: true,
    days,
    cards: {
      subscribed,
      pending: counts?.pending ?? 0,
      skipped: promptEvents?.shown ? skippedN : null,
      totalReached: promptEvents?.shown ? subscribed + skippedN : subscribed,
      betaPreference: counts?.beta_pref ?? 0,
      betaSignups: counts?.beta_signup ?? 0,
      betaCurrent: currentBeta?.n ?? 0,
      unsubscribed: counts?.unsubscribed ?? 0,
      bounced: counts?.bounced ?? 0,
      complained: counts?.complained ?? 0,
      website: counts?.website ?? 0,
    },
    funnel: {
      promptShown: promptEvents?.shown ?? 0,
      deferredOrNever: promptEvents?.skipped ?? 0,
      subscribedEvents: promptEvents?.subscribed ?? 0,
    },
    series: outSeries,
    platforms,
    byBuild,
    recent,
    sending: { sentToday: sent, dailyLimit: limit },
  });
}

interface SubscriberView extends Omit<SubscriberRow, "confirm_hash"> {
  platforms: { platform: string; version: string | null; build: string | null; lastSeen: string | null }[];
  linkedInstalls: number;
}

async function decorate(db: D1Database, rows: SubscriberRow[]): Promise<SubscriberView[]> {
  if (!rows.length) return [];
  const ids = rows.map((r) => r.id);
  const placeholders = ids.map(() => "?").join(",");
  const platforms = await all<{
    subscriber_id: string;
    platform: string;
    last_version: string | null;
    last_build_channel: string | null;
    last_seen_at: string | null;
  }>(
    db,
    `SELECT subscriber_id, platform, last_version, last_build_channel, last_seen_at
     FROM subscriber_platforms WHERE subscriber_id IN (${placeholders}) ORDER BY platform`,
    ...ids,
  );
  const installs = await all<{ subscriber_id: string; n: number }>(
    db,
    `SELECT subscriber_id, COUNT(*) AS n FROM subscriber_installs
     WHERE subscriber_id IN (${placeholders}) GROUP BY subscriber_id`,
    ...ids,
  );
  const installCount = new Map(installs.map((i) => [i.subscriber_id, i.n]));

  return rows.map(({ confirm_hash: _ignored, ...row }) => ({
    ...row,
    platforms: platforms
      .filter((p) => p.subscriber_id === row.id)
      .map((p) => ({
        platform: p.platform,
        version: p.last_version,
        build: p.last_build_channel,
        lastSeen: p.last_seen_at,
      })),
    linkedInstalls: installCount.get(row.id) ?? 0,
  }));
}

async function subscriberList(env: Env, url: URL): Promise<Response> {
  const { limit, offset, page } = paging(url);
  const { where, args } = subscriberFilter(url);
  const clause = where.length ? `WHERE ${where.join(" AND ")}` : "";

  const total = await one<{ n: number }>(
    env.DB,
    `SELECT COUNT(*) AS n FROM subscribers s ${clause}`,
    ...args,
  );
  const rows = await all<SubscriberRow>(
    env.DB,
    `SELECT s.* FROM subscribers s ${clause} ORDER BY s.created_at DESC LIMIT ? OFFSET ?`,
    ...args,
    limit,
    offset,
  );

  return json({
    ok: true,
    page,
    limit,
    total: total?.n ?? 0,
    rows: await decorate(env.DB, rows),
  });
}

const CSV_COLUMNS = [
  "email",
  "name",
  "status",
  "wants",
  "signed_up_from",
  "signup_version",
  "source",
  "platforms",
  "created_at",
  "confirmed_at",
  "unsubscribed_at",
] as const;

function csvCell(value: unknown): string {
  const s = String(value ?? "");
  return /[",\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
}

async function subscriberCsv(env: Env, url: URL): Promise<Response> {
  const { where, args } = subscriberFilter(url);
  const clause = where.length ? `WHERE ${where.join(" AND ")}` : "";
  const rows = await all<SubscriberRow>(
    env.DB,
    `SELECT s.* FROM subscribers s ${clause} ORDER BY s.created_at DESC LIMIT 10000`,
    ...args,
  );
  const views = await decorate(env.DB, rows);
  const lines = [CSV_COLUMNS.join(",")];
  for (const v of views) {
    lines.push(
      [
        v.email,
        v.name ?? "",
        v.status,
        v.channel,
        v.signup_build_channel,
        v.signup_version ?? "",
        v.source,
        v.platforms.map((p) => `${p.platform}${p.version ? ` ${p.version}` : ""}`).join(" | "),
        v.created_at,
        v.confirmed_at ?? "",
        v.unsubscribed_at ?? "",
      ]
        .map(csvCell)
        .join(","),
    );
  }
  return new Response(`${lines.join("\n")}\n`, {
    headers: {
      "content-type": "text/csv; charset=utf-8",
      "content-disposition": `attachment; filename="intermux-subscribers-${new Date()
        .toISOString()
        .slice(0, 10)}.csv"`,
      "cache-control": "no-store",
    },
  });
}

async function patchSubscriber(request: Request, env: Env, id: string): Promise<Response> {
  const body = await readJson(request);
  if (!body) return fail("invalid_body");
  const sub = await one<SubscriberRow>(env.DB, "SELECT * FROM subscribers WHERE id = ?", id);
  if (!sub) return fail("not_found", 404);

  const sets: string[] = [];
  const args: unknown[] = [];

  if (body.name !== undefined) {
    sets.push("name = ?");
    args.push(normalizeName(body.name));
  }
  if (body.channel !== undefined) {
    const channel = str(body.channel, 10);
    if (channel !== "stable" && channel !== "beta") return fail("invalid_channel");
    sets.push("channel = ?");
    args.push(channel);
  }
  if (body.status !== undefined) {
    const status = str(body.status, 20) as SubscriberStatus;
    if (!SUB_STATUSES.includes(status)) return fail("invalid_status");
    sets.push("status = ?");
    args.push(status);
    if (status === "subscribed") {
      sets.push("confirmed_at = COALESCE(confirmed_at, ?)");
      args.push(now());
    }
    if (status === "unsubscribed") {
      sets.push("unsubscribed_at = ?");
      args.push(now());
    }
  }
  if (!sets.length) return fail("nothing_to_update");

  sets.push("updated_at = ?");
  args.push(now(), id);
  await run(env.DB, `UPDATE subscribers SET ${sets.join(", ")} WHERE id = ?`, ...args);
  return ok({ id });
}

async function deleteSubscriber(env: Env, id: string): Promise<Response> {
  await run(env.DB, "DELETE FROM subscribers WHERE id = ?", id);
  return ok({ id, deleted: true });
}

// --- campaigns -----------------------------------------------------------

const campaignSelect = `id, subject, preview, body_md, audience, platform, status, total,
  sent_count, failed_count, queued_at, sent_at, created_at, updated_at`;

async function campaignList(env: Env): Promise<Response> {
  const rows = await all<CampaignRow & { estimated?: number }>(
    env.DB,
    `SELECT ${campaignSelect} FROM campaigns ORDER BY created_at DESC LIMIT 100`,
  );
  const out = [];
  for (const row of rows) {
    out.push({
      ...row,
      estimated:
        row.status === "draft" || row.status === "cancelled"
          ? await estimate(env, row.audience, row.platform)
          : row.total,
    });
  }
  return json({ ok: true, rows: out });
}

function campaignFields(body: Record<string, unknown>): { sets: string[]; args: unknown[] } | string {
  const sets: string[] = [];
  const args: unknown[] = [];

  if (body.subject !== undefined) {
    const subject = str(body.subject, LIMITS.subject).replace(/[\r\n]+/g, " ");
    if (!subject) return "subject_required";
    sets.push("subject = ?");
    args.push(subject);
  }
  if (body.preview !== undefined) {
    sets.push("preview = ?");
    args.push(str(body.preview, LIMITS.preview).replace(/[\r\n]+/g, " "));
  }
  if (body.body_md !== undefined) {
    sets.push("body_md = ?");
    args.push(str(body.body_md, LIMITS.body));
  }
  if (body.audience !== undefined) {
    const audience = str(body.audience, 20);
    if (!["all", "stable", "beta"].includes(audience)) return "invalid_audience";
    sets.push("audience = ?");
    args.push(audience);
  }
  if (body.platform !== undefined) {
    const platform = str(body.platform, 20);
    if (platform && !["linux", "windows", "android", "website"].includes(platform)) {
      return "invalid_platform";
    }
    sets.push("platform = ?");
    args.push(platform || null);
  }
  return { sets, args };
}

async function createCampaign(request: Request, env: Env): Promise<Response> {
  const body = await readJson(request);
  if (!body) return fail("invalid_body");
  const subject = str(body.subject, LIMITS.subject).replace(/[\r\n]+/g, " ") || "Untitled";
  const preview = str(body.preview, LIMITS.preview).replace(/[\r\n]+/g, " ");
  const bodyMd = str(body.body_md, LIMITS.body);
  const audience = ["all", "stable", "beta"].includes(str(body.audience, 20))
    ? (str(body.audience, 20) as CampaignRow["audience"])
    : "all";
  const platform = ["linux", "windows", "android", "website"].includes(str(body.platform, 20))
    ? str(body.platform, 20)
    : null;

  const id = uuid();
  await run(
    env.DB,
    `INSERT INTO campaigns (id, subject, preview, body_md, audience, platform, status, created_at, updated_at)
     VALUES (?,?,?,?,?,?,'draft',?,?)`,
    id,
    subject,
    preview,
    bodyMd,
    audience,
    platform,
    now(),
    now(),
  );
  return json({ ok: true, id }, 201);
}

async function getCampaign(env: Env, id: string): Promise<Response> {
  const row = await one<CampaignRow>(env.DB, `SELECT ${campaignSelect} FROM campaigns WHERE id = ?`, id);
  if (!row) return fail("not_found", 404);
  const breakdown = await all<{ status: string; n: number }>(
    env.DB,
    `SELECT status, COUNT(*) AS n FROM campaign_recipients WHERE campaign_id = ? GROUP BY status`,
    id,
  );
  return json({
    ok: true,
    campaign: { ...row, estimated: await estimate(env, row.audience, row.platform) },
    breakdown,
  });
}

async function patchCampaign(request: Request, env: Env, id: string): Promise<Response> {
  const body = await readJson(request);
  if (!body) return fail("invalid_body");
  const existing = await one<CampaignRow>(env.DB, "SELECT * FROM campaigns WHERE id = ?", id);
  if (!existing) return fail("not_found", 404);
  if (existing.status !== "draft") return fail("campaign_locked", 409, { status: existing.status });

  const parsed = campaignFields(body);
  if (typeof parsed === "string") return fail(parsed);
  if (!parsed.sets.length) return fail("nothing_to_update");
  parsed.sets.push("updated_at = ?");
  parsed.args.push(now(), id);
  await run(env.DB, `UPDATE campaigns SET ${parsed.sets.join(", ")} WHERE id = ?`, ...parsed.args);
  const row = await one<CampaignRow>(env.DB, `SELECT ${campaignSelect} FROM campaigns WHERE id = ?`, id);
  return json({ ok: true, campaign: row });
}

async function deleteCampaign(env: Env, id: string): Promise<Response> {
  const row = await one<CampaignRow>(env.DB, "SELECT status FROM campaigns WHERE id = ?", id);
  if (!row) return fail("not_found", 404);
  if (row.status === "sending") return fail("campaign_sending", 409);
  await run(env.DB, "DELETE FROM campaigns WHERE id = ?", id);
  return ok({ id, deleted: true });
}

async function previewCampaign(request: Request, env: Env, id: string): Promise<Response> {
  const body = (await readJson(request)) ?? {};
  const row = await one<CampaignRow>(env.DB, `SELECT ${campaignSelect} FROM campaigns WHERE id = ?`, id);
  if (!row) return fail("not_found", 404);

  const subject = body.subject !== undefined ? str(body.subject, LIMITS.subject) : row.subject;
  const preview = body.preview !== undefined ? str(body.preview, LIMITS.preview) : row.preview;
  const markdown = body.body_md !== undefined ? str(body.body_md, LIMITS.body) : row.body_md;

  const origin = siteOrigin(env);
  const config = await mailConfig(env);
  const rendered = renderEmail({
    subject,
    preview,
    markdown: markdown || "_Nothing written yet._",
    name: str(body.name, LIMITS.name) || "Rishi",
    manageUrl: `${origin}/subscribe/manage?t=preview`,
    unsubscribeUrl: `${origin}/subscribe/unsubscribe?t=preview`,
    footerAddress: config.footerAddress,
  });
  return json({ ok: true, subject: rendered.subject, html: rendered.html, text: rendered.text });
}

async function testCampaign(request: Request, env: Env, id: string): Promise<Response> {
  const body = await readJson(request);
  const to = str(body?.to, LIMITS.email).toLowerCase();
  if (!to.includes("@")) return fail("invalid_email");
  const row = await one<CampaignRow>(env.DB, `SELECT ${campaignSelect} FROM campaigns WHERE id = ?`, id);
  if (!row) return fail("not_found", 404);

  const origin = siteOrigin(env);
  const config = await mailConfig(env);
  const rendered = renderEmail({
    subject: `[TEST] ${row.subject}`,
    preview: row.preview,
    markdown: row.body_md || "_Nothing written yet._",
    name: null,
    manageUrl: `${origin}/subscribe/manage?t=preview`,
    unsubscribeUrl: `${origin}/subscribe/unsubscribe?t=preview`,
    footerAddress: config.footerAddress,
    test: true,
  });
  const result = await sendMessage(
    env,
    { to, subject: rendered.subject, html: rendered.html, text: rendered.text },
    "test",
  );
  return json({
    ok: result.failed.length === 0,
    transport: result.transport,
    error: result.failed[0]?.error,
  });
}

async function queue(env: Env, id: string): Promise<Response> {
  try {
    const { total } = await queueCampaign(env, id);
    return ok({ id, total });
  } catch (error) {
    const code = error instanceof Error ? error.message : "queue_failed";
    return fail(code, code === "campaign_not_found" ? 404 : 409);
  }
}

async function batch(request: Request, env: Env, id: string): Promise<Response> {
  const body = await readJson(request);
  try {
    const outcome = await sendBatch(env, id, int(body?.size, 0) || undefined);
    return json({ ok: true, ...outcome });
  } catch (error) {
    const code = error instanceof Error ? error.message : "batch_failed";
    return fail(code, code === "campaign_not_found" ? 404 : 409);
  }
}

async function cancel(env: Env, id: string): Promise<Response> {
  const row = await one<CampaignRow>(env.DB, "SELECT * FROM campaigns WHERE id = ?", id);
  if (!row) return fail("not_found", 404);
  if (row.status === "sent") return fail("already_sent", 409);
  await run(env.DB, "UPDATE campaigns SET status = 'cancelled', updated_at = ? WHERE id = ?", now(), id);
  const res = await run(
    env.DB,
    `UPDATE campaign_recipients SET status = 'skipped', error = 'cancelled'
     WHERE campaign_id = ? AND status = 'queued'`,
    id,
  );
  return ok({ id, stopped: res.meta.changes ?? 0 });
}

// --- outbox --------------------------------------------------------------

async function outbox(env: Env): Promise<Response> {
  const rows = await all<{
    id: string;
    to_address: string;
    subject: string;
    purpose: string;
    created_at: string;
  }>(
    env.DB,
    `SELECT id, to_address, subject, purpose, created_at FROM mail_outbox
     ORDER BY created_at DESC LIMIT 50`,
  );
  return json({ ok: true, rows, transport: env.MAIL_MODE ?? "outbox" });
}

async function readOutboxMail(env: Env, id: string): Promise<Response> {
  const row = await one<{ html: string; text: string; subject: string; to_address: string; created_at: string }>(
    env.DB,
    "SELECT html, text, subject, to_address, created_at FROM mail_outbox WHERE id = ?",
    id,
  );
  if (!row) return fail("not_found", 404);
  return json({ ok: true, ...row });
}

// --- settings ------------------------------------------------------------

async function settings(env: Env): Promise<Response> {
  const rows = await all<{ key: string; value: string }>(env.DB, "SELECT key, value FROM settings");
  const values = Object.fromEntries(rows.map((r) => [r.key, r.value]));
  const config = await mailConfig(env);
  return json({
    ok: true,
    settings: values,
    runtime: {
      mailMode: env.MAIL_MODE === "resend" && env.RESEND_API_KEY ? "resend" : "outbox",
      dailySendLimit: config.dailySendLimit,
      sentToday: await sentToday(env),
      siteOrigin: siteOrigin(env),
      environment: env.ENVIRONMENT ?? "dev",
    },
  });
}

const EDITABLE_SETTINGS = new Set([
  "from_name",
  "from_address",
  "reply_to",
  "footer_address",
  "daily_send_limit",
  "public_signup",
]);

async function saveSettings(request: Request, env: Env): Promise<Response> {
  const body = await readJson(request);
  if (!body) return fail("invalid_body");
  const stmt = env.DB.prepare(
    `INSERT INTO settings (key, value) VALUES (?, ?)
     ON CONFLICT(key) DO UPDATE SET value = excluded.value`,
  );
  const statements: D1PreparedStatement[] = [];
  for (const [key, raw] of Object.entries(body)) {
    if (!EDITABLE_SETTINGS.has(key)) continue;
    let value = str(raw, 250).replace(/[\r\n]+/g, " ");
    if (key === "public_signup") value = value === "on" ? "on" : "off";
    if (key === "daily_send_limit") {
      const n = Number.parseInt(value, 10);
      value = String(Number.isFinite(n) && n > 0 ? Math.min(n, 5000) : 90);
    }
    statements.push(stmt.bind(key, value));
  }
  if (!statements.length) return fail("nothing_to_update");
  await env.DB.batch(statements);
  return settings(env);
}
