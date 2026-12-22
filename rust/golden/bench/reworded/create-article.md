# Publish a bulletin

As a columnist, I want to publish a bulletin with a title, description, body and labels so that readers can find and read it.

## Acceptance criteria

1. Only signed-in users can publish a bulletin.
2. A bulletin without a title is rejected with a validation error.
3. The bulletin URL slug is generated from the title.
4. Labels are saved without duplicates, in alphabetical order.
