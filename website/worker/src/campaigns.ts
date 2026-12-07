import type { Env } from "./env";
import { now, siteOrigin } from "./env";
import { all, one, run, type CampaignRow, type SubscriberRow } from "./db";
import { linkToken } from "./tokens";
import { renderEmail } from "./template";
import { sendMessages, sentToday, type Message } from "./mail";
import { mailConfig } from "./settings";

const BATCH_MAX = 40;

export async function estimate(
  env: Env,
  audience: CampaignRow["audience"],
  platform: string | null,
): Promise<number> {
  const where = ["s.status = 'subscribed'"];
  const args: unknown[] = [];
  if (audience === "beta") {
    where.push("s.channel = 'beta'");
  } else if (audience === "stable") {
    where.push("s.channel = 'stable'");
  }
  if (platform) {
    where.push("EXISTS (SELECT 1 FROM subscriber_platforms p WHERE p.subscriber_id = s.id AND p.platform = ?)");
    args.push(platform);
  }
  const row = await one<{ n: number }>(
    env.DB,
    `SELECT COUNT(*) AS n FROM subscribers s WHERE ${where.join(" AND ")}`,
    ...args,
  );
  return row?.n ?? 0;
}

export async function queueCampaign(env: Env, campaignId: string): Promise<{ total: number }> {
  const campaign = await one<CampaignRow>(env.DB, "SELECT * FROM campaigns WHERE id = ?", campaignId);
  if (!campaign) throw new Error("campaign_not_found");
  if (campaign.status !== "draft" && campaign.status !== "cancelled") throw new Error("already_queued");

  const where = ["s.status = 'subscribed'"];
  const args: unknown[] = [];
  if (campaign.audience === "beta") where.push("s.channel = 'beta'");
  if (campaign.audience === "stable") where.push("s.channel = 'stable'");
  if (campaign.platform) {
    where.push("EXISTS (SELECT 1 FROM subscriber_platforms p WHERE p.subscriber_id = s.id AND p.platform = ?)");
    args.push(campaign.platform);
  }

  const recipients = await all<{ id: string; email: string }>(
    env.DB,
    `SELECT s.id, s.email FROM subscribers s WHERE ${where.join(" AND ")} ORDER BY s.created_at ASC`,
    ...args,
  );

  const stmt = env.DB.prepare(
    `INSERT OR IGNORE INTO campaign_recipients (campaign_id, subscriber_id, email, status)
     VALUES (?, ?, ?, 'queued')`,
  );
  for (let i = 0; i < recipients.length; i += 50) {
    const chunk = recipients.slice(i, i + 50);
    await env.DB.batch(chunk.map((r) => stmt.bind(campaignId, r.id, r.email)));
  }

  await run(
    env.DB,
    `UPDATE campaigns SET status = 'queued', queued_at = ?, total = ?, sent_count = 0,
       failed_count = 0, sent_at = NULL, updated_at = ? WHERE id = ?`,
    now(),
    recipients.length,
    now(),
    campaignId,
  );
  return { total: recipients.length };
}

export interface BatchOutcome {
  campaignId: string;
  attempted: number;
  sent: number;
  failed: number;
  skipped: number;
  remaining: number;
  status: CampaignRow["status"];
  cappedByDailyLimit: boolean;
}

export async function sendBatch(env: Env, campaignId: string, requested?: number): Promise<BatchOutcome> {
  const campaign = await one<CampaignRow>(env.DB, "SELECT * FROM campaigns WHERE id = ?", campaignId);
  if (!campaign) throw new Error("campaign_not_found");
  if (campaign.status !== "queued" && campaign.status !== "sending") throw new Error("not_sendable");

  const config = await mailConfig(env);
  const limit = config.dailySendLimit;
  const used = await sentToday(env);
  const room = Math.max(0, limit - used);
  const size = Math.min(requested && requested > 0 ? requested : BATCH_MAX, BATCH_MAX, room);

  if (size === 0) {
    return {
      campaignId,
      attempted: 0,
      sent: 0,
      failed: 0,
      skipped: 0,
      remaining: campaign.total - campaign.sent_count - campaign.failed_count,
      status: campaign.status,
      cappedByDailyLimit: true,
    };
  }

  const pending = await all<{ subscriber_id: string; email: string }>(
    env.DB,
    `SELECT subscriber_id, email FROM campaign_recipients
     WHERE campaign_id = ? AND status = 'queued' ORDER BY rowid LIMIT ?`,
    campaignId,
    size,
  );

  if (!pending.length) {
    await run(
      env.DB,
      "UPDATE campaigns SET status = 'sent', sent_at = ?, updated_at = ? WHERE id = ?",
      now(),
      now(),
      campaignId,
    );
    return {
      campaignId,
      attempted: 0,
      sent: 0,
      failed: 0,
      skipped: 0,
      remaining: 0,
      status: "sent",
      cappedByDailyLimit: false,
    };
  }

  const origin = siteOrigin(env);
  const footer = config.footerAddress;

  const messages: Message[] = [];
  const skipped: string[] = [];

  for (const row of pending) {
    const sub = await one<SubscriberRow>(env.DB, "SELECT * FROM subscribers WHERE id = ?", row.subscriber_id);
    // Unsubscribes and bounces are honored right before sending, not only at queue time.
    if (!sub || sub.status !== "subscribed") {
      skipped.push(row.subscriber_id);
      continue;
    }
    const manageUrl = `${origin}/subscribe/manage?t=${await linkToken(env, sub.id, "manage")}`;
    const unsubUrl = `${origin}/subscribe/unsubscribe?t=${await linkToken(env, sub.id, "unsubscribe")}`;
    const rendered = renderEmail({
      subject: campaign.subject,
      preview: campaign.preview,
      markdown: campaign.body_md,
      name: sub.name,
      manageUrl,
      unsubscribeUrl: unsubUrl,
      footerAddress: footer,
    });
    messages.push({
      to: sub.email,
      subject: rendered.subject,
      html: rendered.html,
      text: rendered.text,
      headers: {
        "List-Unsubscribe": `<${unsubUrl}>, <mailto:unsubscribe@intermux.me>`,
        "List-Unsubscribe-Post": "List-Unsubscribe=One-Click",
      },
    });
  }

  if (skipped.length) {
    const stmt = env.DB.prepare(
      `UPDATE campaign_recipients SET status = 'skipped', error = 'not_subscribed', sent_at = ?
       WHERE campaign_id = ? AND subscriber_id = ?`,
    );
    for (let i = 0; i < skipped.length; i += 50) {
      await env.DB.batch(
        skipped.slice(i, i + 50).map((id) => stmt.bind(now(), campaignId, id)),
      );
    }
  }

  let sent = 0;
  let failed = 0;
  if (messages.length) {
    await run(env.DB, "UPDATE campaigns SET status = 'sending', updated_at = ? WHERE id = ?", now(), campaignId);
    const result = await sendMessages(env, messages, `campaign:${campaignId}`);

    const okIds = new Map(result.ok.map((r) => [r.to, r.providerId]));
    const errors = new Map(result.failed.map((r) => [r.to, r.error]));

    const markSent = env.DB.prepare(
      `UPDATE campaign_recipients SET status = 'sent', provider_id = ?, error = NULL,
         attempts = attempts + 1, sent_at = ? WHERE campaign_id = ? AND subscriber_id = ?
         AND status = 'queued'`,
    );
    const markFailed = env.DB.prepare(
      `UPDATE campaign_recipients SET status = CASE WHEN attempts >= 4 THEN 'failed' ELSE 'queued' END,
         error = ?, attempts = attempts + 1 WHERE campaign_id = ? AND subscriber_id = ?
         AND status = 'queued'`,
    );

    for (const row of pending) {
      // Rows skipped above have no message; leave their counters alone.
      if (!messages.some((m) => m.to === row.email)) continue;
      const providerId = okIds.get(row.email);
      if (providerId) {
        sent += 1;
        await markSent.bind(providerId, now(), campaignId, row.subscriber_id).run();
      } else {
        failed += 1;
        await markFailed.bind(errors.get(row.email) ?? "send failed", campaignId, row.subscriber_id).run();
      }
    }
  }

  const counts = await one<{ sent: number; failed: number; left: number }>(
    env.DB,
    `SELECT
       SUM(CASE WHEN status IN ('sent','skipped') THEN 1 ELSE 0 END) AS sent,
       SUM(CASE WHEN status = 'failed' THEN 1 ELSE 0 END) AS failed,
       SUM(CASE WHEN status = 'queued' THEN 1 ELSE 0 END) AS left
     FROM campaign_recipients WHERE campaign_id = ?`,
    campaignId,
  );

  const left = counts?.left ?? 0;
  const status: CampaignRow["status"] = left > 0 ? "sending" : "sent";
  await run(
    env.DB,
    `UPDATE campaigns SET sent_count = ?, failed_count = ?, status = ?,
       sent_at = CASE WHEN ? = 'sent' THEN ? ELSE sent_at END, updated_at = ? WHERE id = ?`,
    counts?.sent ?? sent,
    counts?.failed ?? failed,
    status,
    status,
    now(),
    now(),
    campaignId,
  );

  return {
    campaignId,
    attempted: messages.length,
    sent,
    failed,
    skipped: skipped.length,
    remaining: left,
    status,
    cappedByDailyLimit: room <= BATCH_MAX,
  };
}
