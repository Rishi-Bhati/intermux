-- InterMux newsletter: initial schema.
-- Timestamps are ISO-8601 UTC strings. Emails are stored lowercased.

CREATE TABLE subscribers (
  id          TEXT PRIMARY KEY,
  email       TEXT NOT NULL COLLATE NOCASE,
  name        TEXT,
  status      TEXT NOT NULL DEFAULT 'pending'
              CHECK (status IN ('pending','subscribed','unsubscribed','bounced','complained')),
  channel     TEXT NOT NULL DEFAULT 'stable'
              CHECK (channel IN ('stable','beta')),
  signup_build_channel TEXT NOT NULL DEFAULT 'unknown'
              CHECK (signup_build_channel IN ('stable','beta','website','unknown')),
  source      TEXT NOT NULL DEFAULT 'unknown'
              CHECK (source IN ('website','linux','windows','android','unknown')),
  signup_version TEXT,
  confirm_hash       TEXT,
  confirm_expires_at TEXT,
  confirmed_at       TEXT,
  unsubscribed_at    TEXT,
  last_seen_at       TEXT,
  created_at         TEXT NOT NULL,
  updated_at         TEXT NOT NULL
);
CREATE UNIQUE INDEX subscribers_email_uq ON subscribers(email);
CREATE INDEX subscribers_status_idx ON subscribers(status);
CREATE INDEX subscribers_channel_idx ON subscribers(channel);
CREATE INDEX subscribers_signup_build_idx ON subscribers(signup_build_channel);
CREATE INDEX subscribers_created_idx ON subscribers(created_at);

CREATE TABLE subscriber_platforms (
  subscriber_id TEXT NOT NULL REFERENCES subscribers(id) ON DELETE CASCADE,
  platform      TEXT NOT NULL,
  last_version  TEXT,
  last_build_channel TEXT
                CHECK (last_build_channel IN ('stable','beta','unknown') OR last_build_channel IS NULL),
  last_seen_at  TEXT NOT NULL,
  PRIMARY KEY (subscriber_id, platform)
);

CREATE TABLE install_events (
  install_id TEXT NOT NULL,
  event      TEXT NOT NULL
             CHECK (event IN ('prompt_shown','deferred','never','settings_opened','subscribed')),
  platform   TEXT,
  version    TEXT,
  build_channel TEXT,
  created_at TEXT NOT NULL,
  PRIMARY KEY (install_id, event)
);
CREATE INDEX install_events_event_idx ON install_events(event, created_at);

CREATE TABLE subscriber_installs (
  install_id    TEXT PRIMARY KEY,
  subscriber_id TEXT NOT NULL REFERENCES subscribers(id) ON DELETE CASCADE,
  linked_at     TEXT NOT NULL
);
CREATE INDEX subscriber_installs_sub_idx ON subscriber_installs(subscriber_id);

CREATE TABLE campaigns (
  id           TEXT PRIMARY KEY,
  subject      TEXT NOT NULL,
  preview      TEXT NOT NULL DEFAULT '',
  body_md      TEXT NOT NULL DEFAULT '',
  audience     TEXT NOT NULL DEFAULT 'all'
               CHECK (audience IN ('all','stable','beta')),
  platform     TEXT,
  status       TEXT NOT NULL DEFAULT 'draft'
               CHECK (status IN ('draft','queued','sending','sent','cancelled')),
  total        INTEGER NOT NULL DEFAULT 0,
  sent_count   INTEGER NOT NULL DEFAULT 0,
  failed_count INTEGER NOT NULL DEFAULT 0,
  queued_at    TEXT,
  sent_at      TEXT,
  created_at   TEXT NOT NULL,
  updated_at   TEXT NOT NULL
);
CREATE INDEX campaigns_status_idx ON campaigns(status, created_at);

CREATE TABLE campaign_recipients (
  campaign_id   TEXT NOT NULL REFERENCES campaigns(id) ON DELETE CASCADE,
  subscriber_id TEXT NOT NULL REFERENCES subscribers(id) ON DELETE CASCADE,
  email         TEXT NOT NULL,
  status        TEXT NOT NULL DEFAULT 'queued'
                CHECK (status IN ('queued','sent','failed','skipped')),
  provider_id   TEXT,
  error         TEXT,
  attempts      INTEGER NOT NULL DEFAULT 0,
  sent_at       TEXT,
  PRIMARY KEY (campaign_id, subscriber_id)
);
CREATE INDEX campaign_recipients_pending
  ON campaign_recipients(campaign_id, status);

-- One row per day so the provider cap cannot be exceeded across campaigns.
CREATE TABLE send_days (
  day  TEXT PRIMARY KEY,
  sent INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE mail_events (
  id          INTEGER PRIMARY KEY AUTOINCREMENT,
  provider_id TEXT,
  event       TEXT NOT NULL,
  created_at  TEXT NOT NULL
);
CREATE INDEX mail_events_provider_idx ON mail_events(provider_id);

-- Fixed-window rate limiting. bucket = HMAC(ip + action + window) so no IP is stored.
CREATE TABLE rate_limits (
  bucket       TEXT PRIMARY KEY,
  window_start INTEGER NOT NULL,
  count        INTEGER NOT NULL
);

CREATE TABLE settings (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
INSERT INTO settings (key, value) VALUES
  ('from_name', 'InterMux'),
  ('from_address', 'news@intermux.me'),
  ('reply_to', 'hello@intermux.me'),
  ('footer_address', 'InterMux, India'),
  ('daily_send_limit', '90'),
  ('public_signup', 'on');

-- Local/dev transport: when MAIL_MODE=outbox every message is stored here instead of sent.
CREATE TABLE mail_outbox (
  id         TEXT PRIMARY KEY,
  to_address TEXT NOT NULL,
  subject    TEXT NOT NULL,
  html       TEXT NOT NULL,
  text       TEXT NOT NULL,
  purpose    TEXT NOT NULL DEFAULT 'other',
  created_at TEXT NOT NULL
);
CREATE INDEX mail_outbox_created_idx ON mail_outbox(created_at);
