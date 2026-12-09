import { insertComment, CommentRecord } from "../repositories/comment.repository";
import { requireArticle } from "./article.service";
import { unprocessable } from "../lib/errors";

export function postComment(authorId: number, slug: string, body: string | undefined): CommentRecord {
  const article = requireArticle(slug);
  if (!body || !body.trim()) {
    throw unprocessable("body", "can't be blank");
  }
  return insertComment(article.id, authorId, body.trim());
}
