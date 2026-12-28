---
type: tribal-decision
title: Purge the cached page on delete
memory_tier: tribal
memory_type: decision
---
Deleting an article with delete_article must also call `delete_article_cache`, or readers keep seeing it.
