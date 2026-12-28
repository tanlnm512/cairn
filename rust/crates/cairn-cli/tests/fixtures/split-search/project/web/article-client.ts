export interface ArticleSummary {
  id: string;
  title: string;
}

export type ArticleState = "draft" | "published" | "archived";

export enum ArticleSort {
  Newest,
  Oldest,
}

export const ARTICLE_PAGE_SIZE = 20;

/** Splits a raw HTTP request line into method and path. */
export function parseHTTPRequest(line: string): { method: string; path: string } {
  const [method, path] = line.split(" ");
  return { method, path };
}

export class ArticleClient {
  constructor(private readonly base: string) {}

  /** Loads one page of articles. */
  async fetchArticles(page: number): Promise<ArticleSummary[]> {
    return this.request(`${this.base}/articles?page=${page}`);
  }

  async deleteArticle(id: string): Promise<void> {
    await this.request(`${this.base}/articles/${id}`, "DELETE");
  }

  private async request(url: string, method = "GET"): Promise<any> {
    const response = await fetch(url, { method });
    return response.json();
  }
}

/** Title as shown in the article list. */
export function formatArticleTitle(article: ArticleSummary): string {
  return article.title.trim();
}
