import { table, nextId } from "../lib/db";

export interface CommentRecord {
  id: number;
  articleId: number;
  authorId: number;
  body: string;
  createdAt: string;
}

function comments(): CommentRecord[] {
  return table("comments") as unknown as CommentRecord[];
}

export function insertComment(articleId: number, authorId: number, body: string): CommentRecord {
  const comment: CommentRecord = {
    id: nextId(),
    articleId,
    authorId,
    body,
    createdAt: new Date().toISOString(),
  };
  comments().push(comment);
  return comment;
}

export function deleteCommentsForArticle(articleId: number): void {
  const rows = comments();
  for (let i = rows.length - 1; i >= 0; i -= 1) {
    if (rows[i].articleId === articleId) {
      rows.splice(i, 1);
    }
  }
}
