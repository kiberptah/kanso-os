# Changelog Fragments

Every Tier 1 feature or fix PR adds a short markdown file in this directory:

* Filename convention: `<type>-<short-slug>.md` where `<type>` is one of: `feat`, `fix`, `perf`, `refactor`, `chore`, `security`, `docs`.
* Content: 1–3 concise bullet lines describing the user-visible or maintainer-visible change.

During a batched **Tier 2** release cut, all fragments here are aggregated into release notes for GitHub Releases and `kanso-settings` (`--page updates`) and cleared after tagging.
