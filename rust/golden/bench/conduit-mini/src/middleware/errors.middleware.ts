import { Request, Response, NextFunction } from "express";
import { HttpError } from "../lib/errors";

export function handleErrors(err: unknown, _req: Request, res: Response, _next: NextFunction): void {
  if (err instanceof HttpError) {
    res.status(err.status).json({ errors: { body: [err.message] } });
    return;
  }
  res.status(500).json({ errors: { body: ["internal error"] } });
}
