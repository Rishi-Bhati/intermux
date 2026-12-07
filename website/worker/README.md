# InterMux newsletter Worker

The backend for the marketing engine: subscriber records, double opt-in, the anonymous
prompt stats, newsletters, and the admin at `/admin`. It is a single Cloudflare Worker with a
D1 database and Workers Static Assets for the admin UI.

Plan and rationale: `docs/newsletter-engine-plan.md`. Full API/data contract and handoff for website
and app work: `docs/newsletter-backend.md`. Deployment steps and the current live hostname are in
`DEPLOY.md`.

Deployed at `https://intermux-newsletter.nagger.workers.dev` (`/admin` for the UI). The transport
is `outbox` and the `intermux.me` routes are not attached yet, so the public pages are only on
`workers.dev` for now.

## Layout

```
worker/
  wrangler.jsonc          bindings, cron, vars
  migrations/             D1 schema migrations (0001_init.sql)
  src/index.ts            router, cron entry
  src/env.ts              binding types + small helpers
  src/http.ts             json/ok/fail/html/redirect helpers
  src/db.ts               typed D1 helpers, field normalisation
  src/auth.ts             admin password, session cookie, requireAdmin
  src/tokens.ts           confirm nonce + unsubscribe/manage HMAC tokens
  src/ratelimit.ts        fixed-window counters keyed by an HMAC, never an IP
  src/mail.ts             Resend transport + outbox transport
  src/template.ts         email shell + system emails
  src/markdown.ts         safe markdown -> email HTML
  src/campaigns.ts        audience estimate, queue, send batch
  src/cron.ts             every-5-minutes batch runner
  src/routes/public.ts    /api/newsletter/* and /subscribe/*
  src/routes/admin.ts     /api/newsletter/admin/*
  src/routes/webhook.ts   Resend delivery/bounce/complaint webhook
  public/admin/           admin single-page UI (plain HTML/CSS/JS modules)
```

## Commands

```sh
npm install
npx wrangler d1 migrations apply intermux-newsletter --local --persist-to "$IMX_DATA_DIR/wrangler"
npx wrangler dev --persist-to "$IMX_DATA_DIR/wrangler"
npm run typecheck
npx wrangler deploy
```

`IMX_DATA_DIR` defaults to the owner's data drive in `package.json`. It holds the local D1
state and the remote exports; nothing else should write there.

## Secrets

| Name | How |
|---|---|
| `ADMIN_PASSWORD_HASH` | `node scripts/hash-password.mjs '<password>'` |
| `SESSION_SECRET` | `openssl rand -base64 32` |
| `MANAGE_SECRET` | `openssl rand -base64 32` |
| `RESEND_API_KEY` | Resend dashboard (optional while `MAIL_MODE=outbox`) |
| `RESEND_WEBHOOK_SECRET` | Resend webhook endpoint |

Set with `npx wrangler secret put NAME`. `MAIL_MODE=outbox` (the default in `vars`) stores every
message in `mail_outbox` and shows it in the admin's Outbox tab instead of sending.

## Public API

All JSON; errors are `{ "ok": false, "error": "<code>" }`.

| Method | Path | Body / notes |
|---|---|---|
| POST | `/api/newsletter/subscribe` | `{email, name?, source, version?, build_channel?, channel?, install_id?}` |
| POST | `/api/newsletter/events` | `{install_id, event, platform?, version?, build_channel?}` |
| POST | `/api/newsletter/status` | `{install_id, platform?, version?, build_channel?}` → `{state, channel?}` |
| GET | `/subscribe/confirm?t=` | HTML page; the button POSTs |
| POST | `/subscribe/confirm` | form field `t` |
| GET | `/subscribe/unsubscribe?t=` | HTML page; the button POSTs |
| POST | `/subscribe/unsubscribe` | form field `t`, also one-click `List-Unsubscribe-Post` |
| GET | `/subscribe/manage?t=` | HTML page |
| POST | `/subscribe/manage` | form fields `t`, `name`, `channel`, or `action=unsubscribe` |

`subscribe` responses never reveal whether an address already exists: always `{ok:true}`.
`status` returns `state` as `not_asked | pending | subscribed | unsubscribed | bounced | complained`
and the subscriber's `channel` when one exists.

## Admin API

Session cookie `imx_admin` (HttpOnly, Secure, SameSite=Lax). Every non-GET call must also send
`X-InterMux-Admin: 1`.

| Method | Path |
|---|---|
| POST | `/api/newsletter/admin/login` `{password}` |
| POST | `/api/newsletter/admin/logout` |
| GET | `/api/newsletter/admin/session` |
| GET | `/api/newsletter/admin/overview?days=30` |
| GET | `/api/newsletter/admin/subscribers?query=&status=&channel=&signupBuild=&currentBuild=&platform=&source=&page=&limit=` |
| PATCH | `/api/newsletter/admin/subscribers/:id` `{name?,channel?,status?}` |
| DELETE | `/api/newsletter/admin/subscribers/:id` |
| GET | `/api/newsletter/admin/subscribers.csv?<same filters>` |
| GET/POST | `/api/newsletter/admin/campaigns` |
| GET/PATCH/DELETE | `/api/newsletter/admin/campaigns/:id` |
| POST | `/api/newsletter/admin/campaigns/:id/preview` `{subject?,preview?,body_md?,name?}` |
| POST | `/api/newsletter/admin/campaigns/:id/test` `{to}` |
| POST | `/api/newsletter/admin/campaigns/:id/queue` |
| POST | `/api/newsletter/admin/campaigns/:id/batch` `{size?}` |
| POST | `/api/newsletter/admin/campaigns/:id/cancel` |
| GET | `/api/newsletter/admin/outbox` |
| GET/DELETE | `/api/newsletter/admin/outbox/:id` |
| GET/PUT | `/api/newsletter/admin/settings` |

Overview shape:

```json
{
  "cards": { "subscribed": 0, "pending": 0, "skipped": null, "totalReached": 0,
             "betaPreference": 0, "betaSignups": 0, "betaCurrent": 0,
             "unsubscribed": 0, "bounced": 0, "complained": 0, "website": 0 },
  "funnel": { "promptShown": 0, "deferredOrNever": 0, "subscribedEvents": 0 },
  "series": [{ "day": "2026-12-01", "n": 0 }],
  "platforms": [{ "platform": "linux", "n": 0 }],
  "byBuild": [{ "channel": "stable", "n": 0 }],
  "recent": [ /* campaigns */ ],
  "sending": { "sentToday": 0, "dailyLimit": 90 }
}
```

`skipped` is `null` until any `prompt_shown` event exists; the UI shows an em dash, not a zero.

## Conventions

- Every input is length-capped and enum-checked before it reaches SQL; all SQL uses bound params.
- No CORS. Same-origin only. Mutations need the custom header.
- No IP addresses are stored; only HMAC buckets in `rate_limits`.
- The confirm link is a GET page that does not change state; the button sends a POST.
- Keep the Worker dependency-free: WebCrypto, `fetch`, D1 and the assets binding only.
