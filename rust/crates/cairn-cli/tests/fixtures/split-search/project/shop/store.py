"""Keeps articles and comments in memory."""


class ArticleStore:
    """In-memory storage used by the article service."""

    def __init__(self):
        self.articles = {}
        self.comments = {}

    def save_article(self, article):
        self.articles[article["title"]] = article

    def load_article(self, article_id):
        return self.articles.get(article_id)

    def drop_article(self, article_id):
        self.articles.pop(article_id, None)

    def comments_of(self, article_id):
        return self.comments.get(article_id, [])

    def drop_comment(self, comment):
        for listed in self.comments.values():
            if comment in listed:
                listed.remove(comment)


def count_articles(store):
    """Number of articles kept."""
    return len(store.articles)
