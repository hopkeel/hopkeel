import { expect, it } from "vitest";
import { looksSecret } from "./looksSecret";

it.each([
  ["DB_PASSWORD", "x"],
  ["GITHUB_TOKEN", "x"],
  ["API_KEY", "x"],
  ["AWS_SECRET_ACCESS_KEY", "x"],
  ["PRIVATE_KEY_PATH", "/home/me/.ssh/id"],
  ["DATABASE_URL", "postgres://app:hunter2@db.internal:5432/app"],
  ["MYSQL_PWD", "x"],
  ["PGPASSWORD", "x"],
  ["APIKEY", "x"],
  ["SMTP_CREDENTIALS", "x"],
  ["BASIC_AUTH", "x"],
  ["SENTRY_DSN", "https://abc:def@o1.ingest.example/1"],
])("seals %s", (name, value) => expect(looksSecret(name, value)).toBe(true));

it.each([
  ["DATABASE_URL", "postgres://db.internal:5432/app"],
  ["KEYBOARD_LAYOUT", "us"],
  ["LANG", "en_US.UTF-8"],
  ["AUTHOR", "me"],
  ["MONKEY", "x"],
  ["HOME_URL", "https://example.com/a@b"],
])("leaves %s plain", (name, value) => expect(looksSecret(name, value)).toBe(false));
