import type { Env } from "./env";

const enc = new TextEncoder();

async function bucketId(env: Env, ip: string, action: string, windowStart: number): Promise<string> {
  const key = await crypto.subtle.importKey(
    "raw",
    enc.encode(env.SESSION_SECRET),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const sig = await crypto.subtle.sign("HMAC", key, enc.encode(`${ip}|${action}|${windowStart}`));
  return [...new Uint8Array(sig)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

export function clientIp(request: Request): string {
  return request.headers.get("cf-connecting-ip") ?? request.headers.get("x-forwarded-for") ?? "0.0.0.0";
}

/**
 * Fixed-window counter. Returns true when the caller is still under the limit.
 * The IP is never stored: the bucket key is an HMAC of ip+action+window.
 */
export async function allow(
  env: Env,
  request: Request,
  action: string,
  limit: number,
  windowSeconds: number,
): Promise<boolean> {
  const nowMs = Date.now();
  const windowStart = Math.floor(nowMs / 1000 / windowSeconds) * windowSeconds;
  const bucket = await bucketId(env, clientIp(request), action, windowStart);
  const db = env.DB;

  await db
    .prepare(
      `INSERT INTO rate_limits (bucket, window_start, count) VALUES (?, ?, 1)
       ON CONFLICT(bucket) DO UPDATE SET count = count + 1`,
    )
    .bind(bucket, windowStart)
    .run();

  const row = await db
    .prepare("SELECT count FROM rate_limits WHERE bucket = ?")
    .bind(bucket)
    .first<{ count: number }>();

  // Opportunistic cleanup keeps the table tiny without a separate job.
  if (Math.random() < 0.02) {
    await db
      .prepare("DELETE FROM rate_limits WHERE window_start < ?")
      .bind(windowStart - 86_400)
      .run();
  }

  return (row?.count ?? 1) <= limit;
}
