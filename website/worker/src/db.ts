export type SubscriberStatus = "pending" | "subscribed" | "unsubscribed" | "bounced" | "complained";
export type Channel = "stable" | "beta";
export type Source = "website" | "linux" | "windows" | "android" | "unknown";
export type BuildChannel = "stable" | "beta" | "website" | "unknown";

export interface SubscriberRow {
  id: string;
  email: string;
  name: string | null;
  status: SubscriberStatus;
  channel: Channel;
  signup_build_channel: BuildChannel;
  source: Source;
  signup_version: string | null;
  confirm_hash: string | null;
  confirm_expires_at: string | null;
  confirmed_at: string | null;
  unsubscribed_at: string | null;
  last_seen_at: string | null;
  created_at: string;
  updated_at: string;
}

export interface CampaignRow {
  id: string;
  subject: string;
  preview: string;
  body_md: string;
  audience: "all" | "stable" | "beta";
  platform: string | null;
  status: "draft" | "queued" | "sending" | "sent" | "cancelled";
  total: number;
  sent_count: number;
  failed_count: number;
  queued_at: string | null;
  sent_at: string | null;
  created_at: string;
  updated_at: string;
}

export const one = async <T>(db: D1Database, sql: string, ...args: unknown[]): Promise<T | null> =>
  (await db.prepare(sql).bind(...args).first<T>()) ?? null;

export const all = async <T>(db: D1Database, sql: string, ...args: unknown[]): Promise<T[]> => {
  const res = await db.prepare(sql).bind(...args).all<T>();
  return (res.results ?? []) as T[];
};

export const run = (db: D1Database, sql: string, ...args: unknown[]): Promise<D1Result> =>
  db.prepare(sql).bind(...args).run();

export const batch = (db: D1Database, statements: D1PreparedStatement[]): Promise<D1Result[]> =>
  db.batch(statements);

export const subscriberByEmail = (db: D1Database, email: string) =>
  one<SubscriberRow>(db, "SELECT * FROM subscribers WHERE email = ?", email);

export const subscriberById = (db: D1Database, id: string) =>
  one<SubscriberRow>(db, "SELECT * FROM subscribers WHERE id = ?", id);

/** Derive the build channel from a version string when the client did not send one. */
export function buildChannelFromVersion(version: string, fallback: BuildChannel = "unknown"): BuildChannel {
  if (!version) return fallback;
  return /-beta[.\-]/i.test(version) ? "beta" : "stable";
}

export const LIMITS = {
  email: 254,
  name: 100,
  subject: 200,
  preview: 250,
  body: 100_000,
  version: 60,
} as const;

export function normalizeEmail(raw: unknown): string | null {
  const value = String(raw ?? "").trim().toLowerCase();
  if (!value || value.length > LIMITS.email) return null;
  const parts = value.split("@");
  if (parts.length !== 2) return null;
  const [local, domain] = parts as [string, string];
  if (!local || !domain || local.length > 64) return null;
  if (!/^[^@\s]+$/.test(local)) return null;
  if (!domain.includes(".") || !/^[a-z0-9.-]+$/.test(domain)) return null;
  if (domain.startsWith(".") || domain.endsWith(".") || domain.includes("..")) return null;
  const tld = domain.split(".").pop() ?? "";
  if (tld.length < 2) return null;
  return value;
}

export function normalizeName(raw: unknown): string | null {
  const value = String(raw ?? "")
    // Control characters would corrupt headers and display.
    // eslint-disable-next-line no-control-regex
    .replace(/[\u0000-\u001f\u007f]/g, "")
    .replace(/\s+/g, " ")
    .trim()
    .slice(0, LIMITS.name);
  return value || null;
}

export function normalizeSource(raw: unknown, platform = ""): Source {
  const value = String(raw ?? "").trim().toLowerCase();
  if (value === "website" || value === "linux" || value === "windows" || value === "android") return value;
  const p = platform.trim().toLowerCase();
  if (p === "linux" || p === "windows" || p === "android") return p;
  return "unknown";
}

export function normalizeChannel(raw: unknown, fallback: Channel = "stable"): Channel {
  const value = String(raw ?? "").trim().toLowerCase();
  return value === "beta" ? "beta" : value === "stable" ? "stable" : fallback;
}
