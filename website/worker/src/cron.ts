import type { Env } from "./env";
import { all } from "./db";
import { sendBatch } from "./campaigns";

/**
 * Every five minutes: advance one queued campaign by one batch.
 * Bounded so a cron run never approaches the Worker CPU or provider limits.
 */
export async function runCron(env: Env): Promise<void> {
  const campaigns = await all<{ id: string }>(
    env.DB,
    `SELECT id FROM campaigns WHERE status IN ('queued','sending') ORDER BY queued_at ASC LIMIT 3`,
  );

  for (const campaign of campaigns) {
    try {
      const outcome = await sendBatch(env, campaign.id);
      if (outcome.cappedByDailyLimit && outcome.attempted === 0) break;
    } catch (error) {
      console.error("cron: campaign batch failed", campaign.id, error);
    }
  }
}
