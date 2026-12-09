import { Response } from "express";
import { AuthedRequest } from "../middleware/auth.middleware";
import { authenticate, loadCurrentUser, registerAccount } from "../services/user.service";

export function register(req: AuthedRequest, res: Response): void {
  const { email, username, password } = req.body.user ?? {};
  const user = registerAccount(email, username, password);
  res.status(201).json({ user });
}

export function login(req: AuthedRequest, res: Response): void {
  const { email, password } = req.body.user ?? {};
  const user = authenticate(email, password);
  res.json({ user });
}

export function currentUser(req: AuthedRequest, res: Response): void {
  const user = loadCurrentUser(req.userId as number);
  res.json({ user });
}
