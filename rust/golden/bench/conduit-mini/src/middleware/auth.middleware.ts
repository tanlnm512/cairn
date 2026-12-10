import { Request, Response, NextFunction } from "express";
import { verifyToken } from "../services/token.service";
import { unauthorized } from "../lib/errors";

export interface AuthedRequest extends Request {
  userId?: number;
}

export function requireAuth(req: AuthedRequest, _res: Response, next: NextFunction): void {
  const header = req.header("authorization") ?? "";
  const token = header.startsWith("Token ") ? header.slice(6) : "";
  if (!token) {
    throw unauthorized("missing authorization token");
  }
  req.userId = verifyToken(token);
  next();
}

export function optionalAuth(req: AuthedRequest, _res: Response, next: NextFunction): void {
  const header = req.header("authorization") ?? "";
  if (header.startsWith("Token ")) {
    req.userId = verifyToken(header.slice(6));
  }
  next();
}
