import { Response } from "express";
import { AuthedRequest } from "../middleware/auth.middleware";
import { favoriteArticleForUser, publishArticle, removeArticle } from "../services/article.service";

export function createArticle(req: AuthedRequest, res: Response): void {
  const article = publishArticle(req.userId as number, req.body.article ?? {});
  res.status(201).json({ article });
}

export function deleteArticle(req: AuthedRequest, res: Response): void {
  removeArticle(req.userId as number, req.params.slug);
  res.status(204).end();
}

export function favoriteArticle(req: AuthedRequest, res: Response): void {
  const article = favoriteArticleForUser(req.userId as number, req.params.slug);
  res.json({ article });
}
