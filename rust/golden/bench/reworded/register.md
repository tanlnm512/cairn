# Sign up for an account

As a visitor, I want to register with my email, a handle and a password so that I can start publishing and subscribing to other columnists.

## Acceptance criteria

1. Registering with an email that already belongs to an account is rejected with a validation error.
2. Registering with a handle that is already taken is rejected with a validation error.
3. The password is never stored in plain text; only a salted hash is saved.
4. A successful registration returns the new user together with an auth token.
