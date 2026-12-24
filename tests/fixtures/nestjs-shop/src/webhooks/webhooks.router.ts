import { Request, Response, Router } from "express";

export const router = Router();

export function acceptPayment(req: Request, res: Response): void {
  res.status(req.body ? 202 : 400).end();
}

router.post("/webhooks/payment", acceptPayment);
