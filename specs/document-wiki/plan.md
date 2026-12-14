# Plan: document-wiki

### Rollout

none — cairn is a locally installed CLI; a release ships as a git tag and GitHub release artifacts, with no service deployment, migration, or feature flag. Users pick up the feature by updating their local install; importing documents is opt-in and creates its own store on first import. Rollback: revert the release commit.

### Deploy handoff

none — no deploy step exists beyond publishing the release artifacts; the software reaches users only through their own local install.
