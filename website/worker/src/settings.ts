import type { Env } from "./env";
import { all } from "./db";

/** Sending identity and policy, read from the settings table with vars as defaults. */
export interface MailConfig {
  fromName: string;
  fromAddress: string;
  replyTo: string;
  footerAddress: string;
  dailySendLimit: number;
  publicSignup: boolean;
}

export async function mailConfig(env: Env): Promise<MailConfig> {
  const rows = await all<{ key: string; value: string }>(
    env.DB,
    "SELECT key, value FROM settings",
  );
  const values = new Map(rows.map((row) => [row.key, row.value]));

  const limit = Number.parseInt(
    values.get("daily_send_limit") ?? env.DAILY_SEND_LIMIT ?? "90",
    10,
  );

  return {
    fromName: (values.get("from_name") ?? "InterMux").trim() || "InterMux",
    fromAddress: (values.get("from_address") ?? "news@intermux.me").trim() || "news@intermux.me",
    replyTo: (values.get("reply_to") ?? "hello@intermux.me").trim() || "hello@intermux.me",
    footerAddress:
      (values.get("footer_address") ?? env.MAIL_FOOTER_ADDRESS ?? "InterMux, India").trim() ||
      "InterMux, India",
    dailySendLimit: Number.isFinite(limit) && limit > 0 ? limit : 90,
    publicSignup: (values.get("public_signup") ?? env.PUBLIC_SIGNUP ?? "on") === "on",
  };
}
