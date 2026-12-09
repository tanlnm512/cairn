import jwt from "jsonwebtoken";
import { unauthorized } from "../lib/errors";

const SECRET = process.env.JWT_SECRET ?? "dev-only-secret";

export function signToken(userId: number): string {
  return jwt.sign({ sub: userId }, SECRET, { expiresIn: "7d" });
}

export function verifyToken(token: string): number {
  try {
    const claims = jwt.verify(token, SECRET) as { sub: number };
    return claims.sub;
  } catch {
    throw unauthorized("invalid token");
  }
}
