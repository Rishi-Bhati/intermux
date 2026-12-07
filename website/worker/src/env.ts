export interface Env {
  DB: D1Database;
  ASSETS: Fetcher;
  ENVIRONMENT?: string;

  /** All secrets are Worker secrets. See README.md for how they are generated. */
  ADMIN_PASSWORD_HASH: string;
  SESSION_SECRET: string;
  MANAGE_SECRET: string;

  /** Resend is used when MAIL_MODE is "resend" and a key is present. */
  MAIL_MODE?: "resend" | "outbox";
  RESEND_API_KEY?: string;
  RESEND_WEBHOOK_SECRET?: string;

  MAIL_FROM?: string;
  MAIL_REPLY_TO?: string;
  MAIL_FOOTER_ADDRESS?: string;
  DAILY_SEND_LIMIT?: string;
  PUBLIC_SIGNUP?: string;
  /** Public origin used in links inside emails and pages. */
  SITE_ORIGIN?: string;
}

export const now = (): string => new Date().toISOString();

export const uuid = (): string => crypto.randomUUID();

export const sendLimit = (env: Env): number => {
  const n = Number.parseInt(env.DAILY_SEND_LIMIT ?? "90", 10);
  return Number.isFinite(n) && n > 0 ? n : 90;
};

export const siteOrigin = (env: Env): string =>
  (env.SITE_ORIGIN ?? "https://intermux.me").replace(/\/+$/, "");

export const publicSignupOn = async (env: Env, db: D1Database): Promise<boolean> => {
  const row = await db
    .prepare("SELECT value FROM settings WHERE key = 'public_signup'")
    .first<{ value: string }>();
  return (row?.value ?? env.PUBLIC_SIGNUP ?? "on") === "on";
};
