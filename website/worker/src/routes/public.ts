import type { Env } from "../env";
import { now, siteOrigin, uuid } from "../env";
import {
  buildChannelFromVersion,
  LIMITS,
  normalizeChannel,
  normalizeEmail,
  normalizeName,
  normalizeSource,
  one,
  run,
  subscriberByEmail,
  subscriberById,
  type BuildChannel,
  type Channel,
  type Source,
  type SubscriberRow,
} from "../db";
import { fail, html, methodNotAllowed, ok, readJson, str, type Json } from "../http";
import { sendMessage } from "../mail";
import {
  confirmPage,
  confirmResultPage,
  managePage,
  manageSavedPage,
  resendPage,
  simplePage,
  unsubscribePage,
  unsubscribedPage,
} from "../pages";
import { allow } from "../ratelimit";
import { mailConfig } from "../settings";
import { renderSystemEmail } from "../template";
import {
  linkToken,
  newConfirmToken,
  nonceHash,
  parseLinkToken,
  randomNonce,
  splitConfirmToken,
} from "../tokens";

const DAY_MS = 86_400_000;
const CONFIRM_TTL_MS = 7 * DAY_MS;
const CONFIRM_RECENT_MS = 10 * 60_000;
const ALREADY_SUBSCRIBED_WINDOW_MS = 10 * 60_000;
const TOKEN_MAX = 256;
const INSTALL_ID_RE = /^[a-zA-Z0-9-]{8,64}$/;

type ObservedBuildChannel = "stable" | "beta" | "unknown";
type Platform = "linux" | "windows" | "android" | "website";
type InstallEvent = "prompt_shown" | "deferred" | "never" | "settings_opened" | "subscribed";

const INSTALL_EVENTS: readonly InstallEvent[] = [
  "prompt_shown",
  "deferred",
  "never",
  "settings_opened",
  "subscribed",
];

export async function handlePublic(request: Request, env: Env, url: URL): Promise<Response> {
  const path = url.pathname.replace(/\/+$/, "") || "/";
  const method = request.method.toUpperCase();

  if (path === "/api/newsletter/subscribe") {
    if (method !== "POST") return methodNotAllowed(["POST"]);
    return subscribe(request, env);
  }

  if (path === "/api/newsletter/events") {
    if (method !== "POST") return methodNotAllowed(["POST"]);
    return recordEvent(request, env);
  }

  if (path === "/api/newsletter/status") {
    if (method !== "POST") return methodNotAllowed(["POST"]);
    return status(request, env);
  }

  if (path === "/subscribe/confirm") {
    if (method === "GET") return confirmGet(env, url);
    if (method === "POST") return confirmPost(request, env, url);
    return methodNotAllowed(["GET", "POST"]);
  }

  if (path === "/subscribe/unsubscribe") {
    if (method === "GET") return unsubscribeGet(env, url);
    if (method === "POST") return unsubscribePost(request, env, url);
    return methodNotAllowed(["GET", "POST"]);
  }

  if (path === "/subscribe/manage") {
    if (method === "GET") return manageGet(env, url);
    if (method === "POST") return managePost(request, env, url);
    return methodNotAllowed(["GET", "POST"]);
  }

  if (path.startsWith("/subscribe/")) {
    return pageResponse(
      simplePage({
        origin: siteOrigin(env),
        title: "Page not found",
        heading: "Page not found",
        body: "That subscription page does not exist.",
      }),
      404,
    );
  }

  return fail("not_found", 404);
}

function pageResponse(body: string, status = 200): Response {
  return html(body, status, { "x-robots-tag": "noindex, nofollow" });
}

function validInstallId(raw: unknown): string | null {
  const value = str(raw, 64);
  return INSTALL_ID_RE.test(value) ? value : null;
}

function normalizePlatform(raw: unknown): Platform | null {
  const value = str(raw, 20).toLowerCase();
  return value === "linux" || value === "windows" || value === "android" || value === "website"
    ? value
    : null;
}

function platformFromSource(source: Source): Platform | null {
  return source === "linux" || source === "windows" || source === "android" || source === "website"
    ? source
    : null;
}

function observedBuild(raw: unknown, version: string): ObservedBuildChannel {
  const value = str(raw, 12).toLowerCase();
  if (value === "stable" || value === "beta" || value === "unknown") return value;
  const derived = buildChannelFromVersion(version);
  return derived === "beta" ? "beta" : derived === "stable" ? "stable" : "unknown";
}

function optionalObservedBuild(raw: unknown, version: string): ObservedBuildChannel | null {
  const value = str(raw, 12).toLowerCase();
  if (value === "stable" || value === "beta" || value === "unknown") return value;
  return version ? observedBuild(raw, version) : null;
}

function formValue(body: Json | null, url: URL, name: string): string {
  return str(body?.[name], TOKEN_MAX) || str(url.searchParams.get(name), TOKEN_MAX);
}

async function touchPlatform(
  env: Env,
  subscriberId: string,
  source: Source,
  version: string,
  buildChannel: ObservedBuildChannel,
  seenAt: string,
): Promise<void> {
  const platform = platformFromSource(source);
  if (!platform) return;
  await run(
    env.DB,
    `INSERT INTO subscriber_platforms
       (subscriber_id, platform, last_version, last_build_channel, last_seen_at)
     VALUES (?, ?, ?, ?, ?)
     ON CONFLICT(subscriber_id, platform) DO UPDATE SET
       last_version = excluded.last_version,
       last_build_channel = excluded.last_build_channel,
       last_seen_at = excluded.last_seen_at`,
    subscriberId,
    platform,
    version || null,
    buildChannel,
    seenAt,
  );
}

async function touchSeenPlatform(
  env: Env,
  subscriberId: string,
  platform: Platform,
  version: string | null,
  buildChannel: ObservedBuildChannel | null,
  seenAt: string,
): Promise<void> {
  await run(
    env.DB,
    `INSERT INTO subscriber_platforms
       (subscriber_id, platform, last_version, last_build_channel, last_seen_at)
     VALUES (?, ?, ?, ?, ?)
     ON CONFLICT(subscriber_id, platform) DO UPDATE SET
       last_version = COALESCE(excluded.last_version, subscriber_platforms.last_version),
       last_build_channel = COALESCE(excluded.last_build_channel, subscriber_platforms.last_build_channel),
       last_seen_at = excluded.last_seen_at`,
    subscriberId,
    platform,
    version,
    buildChannel,
    seenAt,
  );
}

async function linkInstall(
  env: Env,
  installId: string,
  subscriberId: string,
  platform: Platform | null,
  version: string,
  buildChannel: ObservedBuildChannel,
  linkedAt: string,
): Promise<void> {
  await run(
    env.DB,
    `INSERT INTO subscriber_installs (install_id, subscriber_id, linked_at)
     VALUES (?, ?, ?)
     ON CONFLICT(install_id) DO UPDATE SET
       subscriber_id = excluded.subscriber_id,
       linked_at = excluded.linked_at`,
    installId,
    subscriberId,
    linkedAt,
  );
  await run(
    env.DB,
    `INSERT OR IGNORE INTO install_events
       (install_id, event, platform, version, build_channel, created_at)
     VALUES (?, 'subscribed', ?, ?, ?, ?)`,
    installId,
    platform,
    version || null,
    buildChannel,
    linkedAt,
  );
}

interface IssuedConfirmation {
  token: string;
  hash: string;
  expiresAt: string;
}

async function issueConfirmation(subscriberId: string): Promise<IssuedConfirmation> {
  const nonce = randomNonce();
  return {
    token: newConfirmToken(subscriberId, nonce),
    hash: await nonceHash(nonce),
    expiresAt: new Date(Date.now() + CONFIRM_TTL_MS).toISOString(),
  };
}

async function deliverConfirmation(env: Env, to: string, token: string): Promise<boolean> {
  const origin = siteOrigin(env);
  const config = await mailConfig(env);
  const rendered = renderSystemEmail({
    heading: "Confirm your InterMux subscription",
    body: "One click and you are on the list. If you did not ask for this, ignore the email and nothing happens.",
    actionLabel: "Confirm subscription",
    actionUrl: `${origin}/subscribe/confirm?t=${encodeURIComponent(token)}`,
    footnote: "This link works for 7 days.",
    footerAddress: config.footerAddress,
    reason: "You asked to confirm this address for InterMux news.",
  });
  try {
    const result = await sendMessage(
      env,
      {
        to,
        subject: "Confirm your InterMux subscription",
        html: rendered.html,
        text: rendered.text,
      },
      "confirm",
    );
    return result.failed.length === 0;
  } catch {
    return false;
  }
}

async function deliverAlreadySubscribed(env: Env, subscriber: SubscriberRow): Promise<void> {
  const origin = siteOrigin(env);
  const config = await mailConfig(env);
  const manageUrl = `${origin}/subscribe/manage?t=${await linkToken(env, subscriber.id, "manage")}`;
  const rendered = renderSystemEmail({
    heading: "You're already subscribed",
    body: "This address is already on the InterMux list. You can change what you get at any time.",
    actionLabel: "Manage preferences",
    actionUrl: manageUrl,
    footnote: "You can unsubscribe from the preferences page at any time.",
    footerAddress: config.footerAddress,
    reason: "This address is on the InterMux newsletter list.",
  });
  try {
    await sendMessage(
      env,
      {
        to: subscriber.email,
        subject: "You're already subscribed to InterMux",
        html: rendered.html,
        text: rendered.text,
      },
      "already_subscribed",
    );
  } catch {
    // The public response must not reveal whether this address exists or whether mail was sent.
  }
}

async function subscribe(request: Request, env: Env): Promise<Response> {
  if (!(await allow(env, request, "subscribe", 10, 600))) {
    return fail("too_many_requests", 429);
  }
  const config = await mailConfig(env);
  if (!config.publicSignup) return fail("signup_closed", 403);

  const body = await readJson(request);
  if (!body) return fail("invalid_body");

  const email = normalizeEmail(body.email);
  if (!email) return fail("invalid_email");

  const name = normalizeName(body.name);
  const source = normalizeSource(body.source, str(body.platform, 20));
  const version = str(body.version, LIMITS.version);
  const observed = observedBuild(body.build_channel, version);
  // Who created the subscription is provenance, not a preference. A website signup
  // records "website" even though the schema's observed-build values are narrower.
  const signupBuild: BuildChannel = source === "website" ? "website" : observed;
  const channel = normalizeChannel(body.channel, observed === "beta" ? "beta" : "stable");
  const installId = validInstallId(body.install_id);
  const at = now();

  const existing = await subscriberByEmail(env.DB, email);
  if (existing) {
    if (existing.status === "pending") {
      await refreshPending(env, existing, name, at);
    } else if (existing.status === "subscribed") {
      await refreshSubscribed(env, existing, name, at);
    } else if (existing.status === "unsubscribed") {
      await restartSubscription(env, existing, name, at);
    }
    // bounced and complained are accepted silently and never mailed again.

    if (existing.status !== "bounced" && existing.status !== "complained") {
      await touchPlatform(env, existing.id, source, version, observed, at);
    }
    if (installId) {
      await linkInstall(env, installId, existing.id, platformFromSource(source), version, observed, at);
    }
    return ok();
  }

  const id = uuid();
  const confirmation = await issueConfirmation(id);
  await run(
    env.DB,
    `INSERT INTO subscribers
       (id, email, name, status, channel, signup_build_channel, source, signup_version,
        confirm_hash, confirm_expires_at, confirmed_at, unsubscribed_at, last_seen_at, created_at, updated_at)
     VALUES (?, ?, ?, 'pending', ?, ?, ?, ?, ?, ?, NULL, NULL, NULL, ?, ?)`,
    id,
    email,
    name,
    channel,
    signupBuild,
    source,
    version || null,
    confirmation.hash,
    confirmation.expiresAt,
    at,
    at,
  );

  await touchPlatform(env, id, source, version, observed, at);
  if (installId) {
    await linkInstall(env, installId, id, platformFromSource(source), version, observed, at);
  }
  await deliverConfirmation(env, email, confirmation.token);
  return ok();
}

async function refreshPending(
  env: Env,
  subscriber: SubscriberRow,
  name: string | null,
  at: string,
): Promise<void> {
  const expiresAt = subscriber.confirm_expires_at ? Date.parse(subscriber.confirm_expires_at) : Number.NaN;
  // The nonce itself is never retained, so a recent request cannot resend the same link.
  // It is a no-op until the link is old enough to justify issuing a fresh one.
  const recentlySent =
    Number.isFinite(expiresAt) && expiresAt > Date.now() + CONFIRM_TTL_MS - CONFIRM_RECENT_MS;
  if (recentlySent) {
    await run(
      env.DB,
      "UPDATE subscribers SET name = COALESCE(?, name), updated_at = ? WHERE id = ?",
      name,
      at,
      subscriber.id,
    );
    return;
  }

  const confirmation = await issueConfirmation(subscriber.id);
  await run(
    env.DB,
    `UPDATE subscribers
     SET name = COALESCE(?, name), confirm_hash = ?, confirm_expires_at = ?, updated_at = ?
     WHERE id = ?`,
    name,
    confirmation.hash,
    confirmation.expiresAt,
    at,
    subscriber.id,
  );
  await deliverConfirmation(env, subscriber.email, confirmation.token);
}

async function refreshSubscribed(
  env: Env,
  subscriber: SubscriberRow,
  name: string | null,
  at: string,
): Promise<void> {
  const lastSeen = subscriber.last_seen_at ? Date.parse(subscriber.last_seen_at) : Number.NaN;
  const maySend = !Number.isFinite(lastSeen) || Date.now() - lastSeen >= ALREADY_SUBSCRIBED_WINDOW_MS;
  await run(
    env.DB,
    "UPDATE subscribers SET name = COALESCE(?, name), last_seen_at = ?, updated_at = ? WHERE id = ?",
    name,
    at,
    at,
    subscriber.id,
  );
  if (maySend) await deliverAlreadySubscribed(env, subscriber);
}

async function restartSubscription(
  env: Env,
  subscriber: SubscriberRow,
  name: string | null,
  at: string,
): Promise<void> {
  const confirmation = await issueConfirmation(subscriber.id);
  // A fresh double opt-in starts without the old confirmation timestamp. Channel and
  // signup provenance stay untouched; preference changes belong on the manage page.
  await run(
    env.DB,
    `UPDATE subscribers
     SET name = COALESCE(?, name), status = 'pending', confirmed_at = NULL,
         unsubscribed_at = NULL, confirm_hash = ?, confirm_expires_at = ?, updated_at = ?
     WHERE id = ?`,
    name,
    confirmation.hash,
    confirmation.expiresAt,
    at,
    subscriber.id,
  );
  await deliverConfirmation(env, subscriber.email, confirmation.token);
}

async function recordEvent(request: Request, env: Env): Promise<Response> {
  if (!(await allow(env, request, "events", 120, 600))) {
    return fail("too_many_requests", 429);
  }
  const body = await readJson(request);
  if (!body) return fail("invalid_body");

  const installId = validInstallId(body.install_id);
  if (!installId) return fail("invalid_install_id");

  const event = str(body.event, 30) as InstallEvent;
  if (!INSTALL_EVENTS.includes(event)) return fail("invalid_event");

  const version = str(body.version, LIMITS.version);
  await run(
    env.DB,
    `INSERT OR IGNORE INTO install_events
       (install_id, event, platform, version, build_channel, created_at)
     VALUES (?, ?, ?, ?, ?, ?)`,
    installId,
    event,
    normalizePlatform(body.platform),
    version || null,
    optionalObservedBuild(body.build_channel, version),
    now(),
  );
  return ok();
}

async function status(request: Request, env: Env): Promise<Response> {
  const body = (await readJson(request)) ?? {};
  const installId = validInstallId(body.install_id);
  if (!installId) return ok({ state: "not_asked" });

  const link = await one<{ subscriber_id: string }>(
    env.DB,
    "SELECT subscriber_id FROM subscriber_installs WHERE install_id = ?",
    installId,
  );
  if (!link) return ok({ state: "not_asked" });

  const subscriber = await subscriberById(env.DB, link.subscriber_id);
  if (!subscriber) return ok({ state: "not_asked" });

  const at = now();
  const platform = normalizePlatform(body.platform);
  const version = str(body.version, LIMITS.version);
  const buildChannel = optionalObservedBuild(body.build_channel, version);
  if (platform) {
    await touchSeenPlatform(env, subscriber.id, platform, version || null, buildChannel, at);
  }
  await run(env.DB, "UPDATE subscribers SET last_seen_at = ? WHERE id = ?", at, subscriber.id);

  return ok({ state: subscriber.status, channel: subscriber.channel });
}

function timingSafeEqual(left: string, right: string): boolean {
  let diff = left.length ^ right.length;
  const length = Math.max(left.length, right.length);
  for (let i = 0; i < length; i++) {
    diff |= (left.charCodeAt(i) || 0) ^ (right.charCodeAt(i) || 0);
  }
  return diff === 0;
}

function confirmExpired(subscriber: SubscriberRow): boolean {
  const expiry = subscriber.confirm_expires_at ? Date.parse(subscriber.confirm_expires_at) : Number.NaN;
  return !Number.isFinite(expiry) || expiry <= Date.now();
}

interface ConfirmationLookup {
  subscriber: SubscriberRow;
  hash: string;
  hashMatches: boolean;
}

async function lookupConfirmation(env: Env, token: string): Promise<ConfirmationLookup | null> {
  const parsed = splitConfirmToken(token);
  if (!parsed) return null;
  const subscriber = await subscriberById(env.DB, parsed.id);
  if (!subscriber) return null;
  const hash = await nonceHash(parsed.nonce);
  const hashMatches = subscriber.confirm_hash ? timingSafeEqual(hash, subscriber.confirm_hash) : false;
  return { subscriber, hash, hashMatches };
}

async function confirmGet(env: Env, url: URL): Promise<Response> {
  const origin = siteOrigin(env);
  const token = formValue(null, url, "t");
  const lookup = await lookupConfirmation(env, token);
  if (
    lookup?.hashMatches &&
    lookup.subscriber.status === "pending" &&
    !confirmExpired(lookup.subscriber)
  ) {
    return pageResponse(confirmPage({ origin, token }));
  }

  const expired = Boolean(lookup && lookup.hashMatches && confirmExpired(lookup.subscriber));
  return pageResponse(resendPage({ origin, token, state: expired ? "expired" : "invalid" }), 400);
}

async function confirmPost(request: Request, env: Env, url: URL): Promise<Response> {
  const origin = siteOrigin(env);
  const body = await readJson(request);
  const token = formValue(body, url, "t");
  const wantsResend = formValue(body, url, "resend") === "1";
  const lookup = await lookupConfirmation(env, token);

  if (wantsResend) {
    if (!lookup?.hashMatches || lookup.subscriber.status !== "pending") {
      return pageResponse(resendPage({ origin, token, state: "invalid" }), 400);
    }
    const confirmation = await issueConfirmation(lookup.subscriber.id);
    await run(
      env.DB,
      `UPDATE subscribers
       SET confirm_hash = ?, confirm_expires_at = ?, updated_at = ?
       WHERE id = ? AND status = 'pending'`,
      confirmation.hash,
      confirmation.expiresAt,
      now(),
      lookup.subscriber.id,
    );
    await deliverConfirmation(env, lookup.subscriber.email, confirmation.token);
    return pageResponse(resendPage({ origin, token, state: "sent" }));
  }

  if (!lookup?.hashMatches) {
    return pageResponse(resendPage({ origin, token, state: "invalid" }), 400);
  }

  if (lookup.subscriber.status === "subscribed") {
    const manageUrl = `${origin}/subscribe/manage?t=${await linkToken(env, lookup.subscriber.id, "manage")}`;
    return pageResponse(confirmResultPage({ origin, kind: "already", manageHref: manageUrl }));
  }

  if (lookup.subscriber.status !== "pending") {
    return pageResponse(resendPage({ origin, token, state: "invalid" }), 400);
  }

  if (confirmExpired(lookup.subscriber)) {
    return pageResponse(resendPage({ origin, token, state: "expired" }), 400);
  }

  const at = now();
  await run(
    env.DB,
    `UPDATE subscribers
     SET status = 'subscribed', confirmed_at = ?, confirm_hash = NULL,
         confirm_expires_at = NULL, updated_at = ?
     WHERE id = ? AND status = 'pending'`,
    at,
    at,
    lookup.subscriber.id,
  );

  const manageUrl = `${origin}/subscribe/manage?t=${await linkToken(env, lookup.subscriber.id, "manage")}`;
  return pageResponse(confirmResultPage({ origin, kind: "success", manageHref: manageUrl }));
}

async function subscriberForLink(
  env: Env,
  token: string,
  purpose: "unsubscribe" | "manage",
): Promise<SubscriberRow | null> {
  const subscriberId = await parseLinkToken(env, token, purpose);
  if (!subscriberId) return null;
  return subscriberById(env.DB, subscriberId);
}

async function unsubscribeSubscriber(env: Env, subscriberId: string): Promise<void> {
  const at = now();
  await run(
    env.DB,
    "UPDATE subscribers SET status = 'unsubscribed', unsubscribed_at = ?, updated_at = ? WHERE id = ?",
    at,
    at,
    subscriberId,
  );
}

async function unsubscribeGet(env: Env, url: URL): Promise<Response> {
  const origin = siteOrigin(env);
  const token = formValue(null, url, "t");
  const subscriber = await subscriberForLink(env, token, "unsubscribe");
  if (!subscriber) {
    return pageResponse(
      simplePage({
        origin,
        title: "Unsubscribe link not valid",
        heading: "That link is not valid",
        body: "Open the unsubscribe link from a recent InterMux email and try again.",
      }),
      400,
    );
  }
  return pageResponse(unsubscribePage({ origin, token }));
}

async function unsubscribePost(request: Request, env: Env, url: URL): Promise<Response> {
  const origin = siteOrigin(env);
  const body = await readJson(request);
  const token = formValue(body, url, "t");
  const subscriber = await subscriberForLink(env, token, "unsubscribe");
  if (!subscriber) {
    return pageResponse(
      simplePage({
        origin,
        title: "Unsubscribe link not valid",
        heading: "That link is not valid",
        body: "Open the unsubscribe link from a recent InterMux email and try again.",
      }),
      400,
    );
  }
  await unsubscribeSubscriber(env, subscriber.id);
  return pageResponse(unsubscribedPage({ origin }));
}

async function manageGet(env: Env, url: URL): Promise<Response> {
  const origin = siteOrigin(env);
  const token = formValue(null, url, "t");
  const subscriber = await subscriberForLink(env, token, "manage");
  if (!subscriber) {
    return pageResponse(
      simplePage({
        origin,
        title: "Preferences link not valid",
        heading: "That link is not valid",
        body: "Open the preferences link from a recent InterMux email and try again.",
      }),
      400,
    );
  }
  return pageResponse(
    managePage({ origin, token, name: subscriber.name ?? "", channel: subscriber.channel }),
  );
}

async function managePost(request: Request, env: Env, url: URL): Promise<Response> {
  const origin = siteOrigin(env);
  const body = await readJson(request);
  const token = formValue(body, url, "t");
  const subscriber = await subscriberForLink(env, token, "manage");
  if (!subscriber) {
    return pageResponse(
      simplePage({
        origin,
        title: "Preferences link not valid",
        heading: "That link is not valid",
        body: "Open the preferences link from a recent InterMux email and try again.",
      }),
      400,
    );
  }

  if (str(body?.action, 20) === "unsubscribe") {
    await unsubscribeSubscriber(env, subscriber.id);
    return pageResponse(unsubscribedPage({ origin }));
  }

  // Provenance fields (signup_build_channel and signup_version) are intentionally not
  // editable here: they describe the build that first created the subscription.
  const name = normalizeName(body?.name);
  const channel: Channel = normalizeChannel(body?.channel);
  await run(
    env.DB,
    "UPDATE subscribers SET name = ?, channel = ?, updated_at = ? WHERE id = ?",
    name,
    channel,
    now(),
    subscriber.id,
  );
  return pageResponse(manageSavedPage({ origin, token, name: name ?? "", channel }));
}
