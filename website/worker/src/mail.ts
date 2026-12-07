import type { Env } from "./env";
import { now, uuid } from "./env";
import { oneLine } from "./markdown";
import { mailConfig } from "./settings";

export interface Message {
  to: string;
  subject: string;
  html: string;
  text: string;
  replyTo?: string;
  headers?: Record<string, string>;
}

export interface SendResult {
  ok: { to: string; providerId: string }[];
  failed: { to: string; error: string }[];
  transport: "resend" | "outbox";
}

const BATCH = 50;

export const mailMode = (env: Env): "resend" | "outbox" =>
  env.MAIL_MODE === "resend" && env.RESEND_API_KEY ? "resend" : "outbox";

/** Records today's sends so the provider cap cannot be exceeded by any sender. */
export async function countSent(env: Env, n: number): Promise<void> {
  if (n <= 0) return;
  const day = new Date().toISOString().slice(0, 10);
  await env.DB.prepare(
    `INSERT INTO send_days (day, sent) VALUES (?, ?)
     ON CONFLICT(day) DO UPDATE SET sent = sent + excluded.sent`,
  )
    .bind(day, n)
    .run();
}

export async function sentToday(env: Env): Promise<number> {
  const day = new Date().toISOString().slice(0, 10);
  const row = await env.DB.prepare("SELECT sent FROM send_days WHERE day = ?")
    .bind(day)
    .first<{ sent: number }>();
  return row?.sent ?? 0;
}

async function storeInOutbox(env: Env, messages: Message[], purpose: string): Promise<SendResult> {
  const result: SendResult = { ok: [], failed: [], transport: "outbox" };
  const stmt = env.DB.prepare(
    "INSERT INTO mail_outbox (id, to_address, subject, html, text, purpose, created_at) VALUES (?,?,?,?,?,?,?)",
  );
  const statements = messages.map((m) => {
    const id = uuid();
    result.ok.push({ to: m.to, providerId: id });
    return stmt.bind(id, m.to, oneLine(m.subject), m.html, m.text, purpose, now());
  });
  if (statements.length) await env.DB.batch(statements);
  await countSent(env, messages.length);
  return result;
}

interface ResendResponse {
  data?: { id?: string }[];
  id?: string;
  message?: string;
  name?: string;
}

async function sendWithResend(env: Env, messages: Message[], purpose: string): Promise<SendResult> {
  const result: SendResult = { ok: [], failed: [], transport: "resend" };
  const config = await mailConfig(env);
  const from = `${config.fromName} <${config.fromAddress}>`;
  const replyTo = config.replyTo;

  for (let i = 0; i < messages.length; i += BATCH) {
    const chunk = messages.slice(i, i + BATCH);
    const payload = chunk.map((m) => ({
      from,
      to: [m.to],
      subject: oneLine(m.subject, 200),
      html: m.html,
      text: m.text,
      reply_to: m.replyTo ?? replyTo,
      ...(m.headers ? { headers: m.headers } : {}),
    }));

    try {
      const res = await fetch("https://api.resend.com/emails/batch", {
        method: "POST",
        headers: {
          authorization: `Bearer ${env.RESEND_API_KEY}`,
          "content-type": "application/json",
          // Batch sends are safe to retry with the same key for the whole chunk.
          "idempotency-key": `imx-${purpose}-${chunk.map((m) => m.to).join(",").length}-${chunk[0]?.to ?? ""}-${Math.floor(Date.now() / 1000)}`,
        },
        body: JSON.stringify(payload),
      });

      if (!res.ok) {
        const detail = await res.text().catch(() => "");
        const error = `${res.status} ${detail.slice(0, 300)}`;
        for (const m of chunk) result.failed.push({ to: m.to, error });
        continue;
      }

      const body = (await res.json().catch(() => ({}))) as ResendResponse;
      const ids = body.data ?? [];
      chunk.forEach((m, idx) => {
        const id = ids[idx]?.id;
        if (id) result.ok.push({ to: m.to, providerId: id });
        else result.failed.push({ to: m.to, error: body.message ?? "no provider id" });
      });
    } catch (error) {
      const message = error instanceof Error ? error.message : "network error";
      for (const m of chunk) result.failed.push({ to: m.to, error: message });
    }
  }

  if (result.ok.length) await countSent(env, result.ok.length);
  return result;
}

export async function sendMessages(env: Env, messages: Message[], purpose = "other"): Promise<SendResult> {
  if (!messages.length) return { ok: [], failed: [], transport: mailMode(env) };
  if (mailMode(env) === "resend") return sendWithResend(env, messages, purpose);
  return storeInOutbox(env, messages, purpose);
}

export async function sendMessage(env: Env, message: Message, purpose = "other"): Promise<SendResult> {
  return sendMessages(env, [message], purpose);
}
