# Content rules

Rules every published post and reply follows. Editors and the API enforce the same rules, so a post accepted by one is accepted by the other.

## Slugs

A slug is derived from the title: lowercased, every run of characters other than letters and digits becomes one hyphen, leading and trailing hyphens are trimmed, and a base36 timestamp suffix keeps slugs unique. A slug never changes after publishing, even when the title is edited later.

## Tags

The tag list is deduplicated and sorted alphabetically before it is stored, so two posts with the same tags in a different order carry identical lists. Tags are free text; there is no fixed vocabulary and no limit on their number.

## Blank fields

Titles, bodies and replies may not be blank. A value made only of whitespace counts as blank and is refused with 422 naming the field, before anything is written.
