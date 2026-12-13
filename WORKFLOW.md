---
# What Tack's Superagent (the tack-bot GitHub App) does in this repository.
# Tack reads this file from the default branch; nothing about the repository
# is configured on Tack's side. Mention @tack-bot in an issue or a pull
# request to ask for anything else.
watch:
  issues: true            # answer each new issue once, in a comment (read-only)
  pull_requests: true     # review each pull request's new commits (read-only)
  ci: [master, dev]       # when CI fails on these branches, fix it in a pull request
agent:
  driver: codex
  max_turns: 8
codex:
  network_access: true    # cargo fetches crates while fixing; replies and reviews stay offline
---
