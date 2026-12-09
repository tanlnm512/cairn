import { table } from "../lib/db";

interface FavoriteRecord {
  userId: number;
  articleId: number;
}

function favorites(): FavoriteRecord[] {
  return table("favorites") as unknown as FavoriteRecord[];
}

export function hasFavorited(userId: number, articleId: number): boolean {
  return favorites().some((f) => f.userId === userId && f.articleId === articleId);
}

export function insertFavorite(userId: number, articleId: number): void {
  favorites().push({ userId, articleId });
}

export function countFavorites(articleId: number): number {
  return favorites().filter((f) => f.articleId === articleId).length;
}
