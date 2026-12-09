import {
  ArticleRecord,
  deleteArticleById,
  findArticleBySlug,
  insertArticle,
} from "../repositories/article.repository";
import { countFavorites, hasFavorited, insertFavorite } from "../repositories/favorite.repository";
import { deleteCommentsForArticle } from "../repositories/comment.repository";
import { slugify } from "../lib/slug";
import { forbidden, notFound, unprocessable } from "../lib/errors";

export interface ArticleInput {
  title?: string;
  description?: string;
  body?: string;
  tagList?: string[];
}

export interface ArticleView extends Omit<ArticleRecord, "id" | "authorId"> {
  favorited: boolean;
  favoritesCount: number;
}

function toArticleView(article: ArticleRecord, viewerId?: number): ArticleView {
  const { id, authorId: _author, ...rest } = article;
  return {
    ...rest,
    favorited: viewerId !== undefined && hasFavorited(viewerId, id),
    favoritesCount: countFavorites(id),
  };
}

export function requireArticle(slug: string): ArticleRecord {
  const article = findArticleBySlug(slug);
  if (!article) {
    throw notFound("article");
  }
  return article;
}

export function publishArticle(authorId: number, input: ArticleInput): ArticleView {
  if (!input.title || !input.title.trim()) {
    throw unprocessable("title", "can't be blank");
  }
  if (!input.body || !input.body.trim()) {
    throw unprocessable("body", "can't be blank");
  }
  const article = insertArticle({
    slug: slugify(input.title),
    title: input.title,
    description: input.description ?? "",
    body: input.body,
    tagList: [...new Set(input.tagList ?? [])].sort(),
    authorId,
  });
  return toArticleView(article, authorId);
}

export function removeArticle(userId: number, slug: string): void {
  const article = requireArticle(slug);
  if (article.authorId !== userId) {
    throw forbidden("only the author can delete this article");
  }
  deleteCommentsForArticle(article.id);
  deleteArticleById(article.id);
}

export function favoriteArticleForUser(userId: number, slug: string): ArticleView {
  const article = requireArticle(slug);
  if (!hasFavorited(userId, article.id)) {
    insertFavorite(userId, article.id);
  }
  return toArticleView(article, userId);
}
