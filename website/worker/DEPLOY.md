# Deploy the InterMux newsletter Worker

**Current deployment (2026-12-08).** Live at `https://intermux-newsletter.nagger.workers.dev`
(`/admin` for the UI, `/health` for a check). D1 `intermux-newsletter` is created and migrated on the
InterMux Cloudflare account, and `ADMIN_PASSWORD_HASH`, `SESSION_SECRET`, `MANAGE_SECRET` are set as
Worker secrets. Steps 1–4 below are therefore already done; they stay written down for a rebuild or a
second environment. Still to do: step 6 (Resend) and then step 7 (attach `intermux.me`).

Everything happens in `website/worker/`. The account is pinned in `wrangler.jsonc`
(`account_id`), so a deploy cannot accidentally land in another Cloudflare account.

The API, data meanings, settings and remaining work are documented in `docs/newsletter-backend.md`;
this file only covers deployment and operations.

The API token you use needs, on that account:

- Account → **Workers Scripts: Edit**
- Account → **D1: Edit**
- Zone → **Workers Routes: Edit** and **Zone: Read** (only for step 7)

Export it once per shell:

```sh
cd website/worker
export CLOUDFLARE_API_TOKEN=...      # from dash.cloudflare.com/profile/api-tokens
npx wrangler whoami                  # must print Radheyradhey15.jodhpur@gmail.com's Account
```

## 1. Create the database

```sh
npx wrangler d1 create intermux-newsletter
```

Copy the `database_id` it prints into `wrangler.jsonc`, replacing `"PENDING"`.
The name stays `intermux-newsletter`.

## 2. Apply the schema, remotely

```sh
npx wrangler d1 migrations apply intermux-newsletter --remote
```

It applies `migrations/0001_init.sql` once. `npx wrangler d1 migrations list intermux-newsletter --remote`
shows what has run.

## 3. Secrets

Three are required before `/admin` can log anyone in.

```sh
# 1. Admin password: generate the hash, keep the password in a password manager.
node scripts/hash-password.mjs 'the password you choose'
npx wrangler secret put ADMIN_PASSWORD_HASH      # paste the pbkdf2$... line
# 2 and 3. Signing keys.
openssl rand -base64 32 | npx wrangler secret put SESSION_SECRET
openssl rand -base64 32 | npx wrangler secret put MANAGE_SECRET
```

`MANAGE_SECRET` signs every unsubscribe and manage link in old emails. Do not rotate it
without accepting that every link already sent will stop working.

`hash-password.mjs` emits 100,000 PBKDF2 iterations on purpose: Workers WebCrypto rejects anything
above 100,000, so a hash with the usual 210,000 would make every login fail with a 500.

## 4. Deploy

```sh
npx wrangler deploy
```

It prints `https://intermux-newsletter.<your-subdomain>.workers.dev`. Open `/admin` there,
sign in with the password from step 3, and check Overview, Subscribers, Campaigns, Outbox
and Settings.

The deployed hostname for this project is `https://intermux-newsletter.nagger.workers.dev`.

## 5. Verify

```sh
BASE_URL=https://intermux-newsletter.<your-subdomain>.workers.dev \
ADMIN_PASSWORD='the password from step 3' \
node scripts/smoke.mjs
```

It creates a throwaway campaign, previews it, test-sends into the outbox and deletes it.
It never queues a campaign for real subscribers.

## 6. Mail (when Resend is ready)

Until this is done, `MAIL_MODE=outbox` in `wrangler.jsonc`: every message is stored in the
`mail_outbox` table and visible in the admin's Outbox tab, and nothing is sent. That is
deliberate — a confirmation email that is never delivered would leave signups stuck at
`pending`.

1. In Resend, verify `intermux.me` (DKIM + SPF), then:

   ```sh
   npx wrangler secret put RESEND_API_KEY
   npx wrangler secret put RESEND_WEBHOOK_SECRET
   ```

2. Add the webhook endpoint in Resend: `https://intermux.me/api/webhooks/resend`,
   events `email.delivered`, `email.bounced`, `email.complained`.
3. In `wrangler.jsonc` change `"MAIL_MODE": "outbox"` to `"resend"` and deploy again.
4. Send a campaign test to a Gmail and an Outlook address from the admin.

`RESEND_WEBHOOK_SECRET` is the `whsec_...` value; the Worker verifies the Svix signature
before writing anything.

## 7. Put it on intermux.me

Only after step 6. Add to `wrangler.jsonc`:

```jsonc
"routes": [
  { "pattern": "intermux.me/admin*", "zone_name": "intermux.me" },
  { "pattern": "intermux.me/api/newsletter/*", "zone_name": "intermux.me" },
  { "pattern": "intermux.me/subscribe/*", "zone_name": "intermux.me" },
  { "pattern": "intermux.me/api/webhooks/*", "zone_name": "intermux.me" }
],
```

then `npx wrangler deploy`. Worker routes only intercept traffic while the `intermux.me`
DNS record stays proxied (orange cloud). If it is ever set to "DNS only", those paths fall
through to Vercel.

## 8. Backups and rollback

```sh
npm run export:remote     # writes to the data drive, backups/intermux-YYYY-MM-DD.sql
```

D1 also has Time Travel: `npx wrangler d1 time-travel restore intermux-newsletter --timestamp=...`.
Export before any future schema migration.

## Local development

```sh
npx wrangler d1 migrations apply intermux-newsletter --local
npx wrangler dev
```

`.dev.vars` (gitignored) holds the local `ADMIN_PASSWORD_HASH`, `SESSION_SECRET` and
`MANAGE_SECRET`. Local D1 state and backups live on the data drive:
`/run/media/rishi/1452477D5247629A/Users/Open/tests/intermux-newsletter/`.
