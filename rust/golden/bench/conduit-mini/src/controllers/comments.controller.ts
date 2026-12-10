import { Response } from "express";
import { AuthedRequest } from "../middleware/auth.middleware";
import { postComment } from "../services/comment.service";

export function addComment(req: AuthedRequest, res: Response): void {
  const comment = postComment(req.userId as number, req.params.slug, req.body.comment?.body);
  res.status(201).json({ comment });
}
