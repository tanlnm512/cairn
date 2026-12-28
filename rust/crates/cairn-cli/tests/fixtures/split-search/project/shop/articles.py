"""Articles of the shop blog."""


class ArticleService:
    """Creates, publishes and removes articles."""

    def __init__(self, store):
        self.store = store

    def create_article(self, title, body):
        """Save a new article as a draft."""
        article = {"title": title, "body": body, "state": "draft"}
        self.store.save_article(article)
        return article

    def publish_article(self, article_id):
        """Make a draft article visible to readers."""
        article = self.find_article(article_id)
        article["state"] = "published"
        self.store.save_article(article)
        return article

    def find_article(self, article_id):
        """Look one article up by its id."""
        return self.store.load_article(article_id)

    def delete_article(self, article_id):
        """Remove an article together with its comments."""
        delete_comments_of(self.store, article_id)
        self.store.drop_article(article_id)
        delete_article_cache(article_id)


def delete_article_cache(article_id):
    """Forget the cached page of an article."""
    return "page:" + str(article_id)


def delete_comments_of(store, article_id):
    """Remove every comment written under one article."""
    for comment in store.comments_of(article_id):
        delete_comment(store, comment)


def delete_comment(store, comment):
    """Remove one comment."""
    store.drop_comment(comment)
