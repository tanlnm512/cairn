"""Scheduled jobs that remove stale content."""


def remove_expired_drafts(service, drafts):
    """Delete each article that stayed a draft too long."""
    for draft in drafts:
        service.delete_article(draft)


def archive_old_articles(service, articles):
    """Move articles nobody reads out of the listing."""
    for article in articles:
        article["state"] = "archived"
    return articles


def удалить_черновик(service, article_id):
    """Удалить черновик статьи."""
    service.delete_article(article_id)
