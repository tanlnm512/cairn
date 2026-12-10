# Show the current user

As a logged-in user, I want the app to load my own account details when it starts so that it can show who is signed in.

## Acceptance criteria

1. A request without a token is rejected as unauthorized.
2. A request with a valid token returns the account that the token belongs to.
3. The response carries a refreshed auth token.
