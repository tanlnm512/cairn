import { table, nextId } from "../lib/db";

export interface ArticleRecord {
  id: number;
  slug: string;
  title: string;
  description: string;
  body: string;
  tagList: string[];
  authorId: number;
  createdAt: string;
}

function articles(): ArticleRecord[] {
  return table("articles") as unknown as ArticleRecord[];
}

export function findArticleBySlug(slug: string): ArticleRecord | undefined {
  return articles().find((a) => a.slug === slug);
}

export function insertArticle(fields: Omit<ArticleRecord, "id" | "createdAt">): ArticleRecord {
  const article: ArticleRecord = { ...fields, id: nextId(), createdAt: new Date().toISOString() };
  articles().push(article);
  return article;
}

export function deleteArticleById(id: number): void {
  const rows = articles();
  const index = rows.findIndex((a) => a.id === id);
  if (index >= 0) {
    rows.splice(index, 1);
  }
}
