import { createHash, randomBytes, timingSafeEqual } from "crypto";

export function hashPassword(plain: string): string {
  const salt = randomBytes(16).toString("hex");
  const digest = createHash("sha256").update(salt + plain).digest("hex");
  return `${salt}:${digest}`;
}

export function verifyPassword(plain: string, stored: string): boolean {
  const [salt, digest] = stored.split(":");
  const candidate = createHash("sha256").update(salt + plain).digest("hex");
  return timingSafeEqual(Buffer.from(candidate), Buffer.from(digest));
}
