/**
 * Generates the value for the ADMIN_PASSWORD_HASH Worker secret.
 *
 *   node scripts/hash-password.mjs 'the password'
 *
 * Format: pbkdf2$<iterations>$<saltB64url>$<hashB64url>
 *
 * Workers WebCrypto rejects PBKDF2 above 100,000 iterations, so 100,000 is the ceiling
 * here rather than the OWASP number. The admin password is long and login is rate limited.
 */
import { pbkdf2Sync, randomBytes } from "node:crypto";

const password = process.argv[2];
if (!password) {
  console.error("usage: node scripts/hash-password.mjs '<password>'");
  process.exit(1);
}

const iterations = 100_000;
const salt = randomBytes(16);
const hash = pbkdf2Sync(password, salt, iterations, 32, "sha256");
const b64url = (buf) => buf.toString("base64").replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");

console.log(`pbkdf2$${iterations}$${b64url(salt)}$${b64url(hash)}`);
