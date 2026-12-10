import { Response } from "express";
import { AuthedRequest } from "../middleware/auth.middleware";
import { followProfile } from "../services/profile.service";

export function followUser(req: AuthedRequest, res: Response): void {
  const profile = followProfile(req.userId as number, req.params.username);
  res.json({ profile });
}
