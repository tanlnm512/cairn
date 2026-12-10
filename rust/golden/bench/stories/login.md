# Log in

As a registered user, I want to log in with my email and password so that I get a token for authenticated requests.

## Acceptance criteria

1. A wrong email or a wrong password is rejected as unauthorized, without saying which one was wrong.
2. A successful login returns the user with a fresh auth token.
