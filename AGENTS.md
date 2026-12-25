# AGENTS.md

## Website copy

The project page is `https://archplusplus.com/bimplot/`. Its source is not in this repository: it lives in
the maintainer's `archplusplus` repository, checked out next to this one.

Before changing the page, or suggesting text for it, read `../archplusplus/AGENTS/site-style.md`
(in Russian). From a git worktree, resolve that path from the main checkout: the first line of `git worktree list`.

If you cannot open that file, follow the short version:

- Write for architects and BIM managers. Say what the tool does for them, in short plain sentences.
- No lists of programming languages, frameworks or libraries.
- No program version numbers. Link to `https://github.com/mytischi/bimplot/releases/latest`.
- No middle dots as separators and no unexplained internal terms.
- A new release alone is not a reason to edit the page. Release notes belong in GitHub Releases.
- Show the maintainer a local preview and get approval before publishing.

The same rules apply to `README.md`, the first page visitors see on GitHub. Keep it short and say what becomes easier.
Technical details go to `docs/commands.md` (formats, commands), `docs/development.md` (architecture, build) and the agent skill.

## Pull requests

Every PR into `main` from a branch of this repository is reviewed automatically by a separate agent.

- Do not merge your own PR. When the review and CI pass, the reviewer posts a short summary and a merge recommendation; the maintainer merges the PR manually.
- If the reviewer sends findings, fix them on the same branch and push. The push starts a new review.
  If a finding is wrong, explain why in the PR.
- Drafts are not reviewed. Mark the PR ready when it is finished.

## Agent skill

`skill/SKILL.md` is the source for `https://archplusplus.com/bimplot/skill.md`. The site copy does not update itself.

- When CLI commands or options change, update `skill/SKILL.md` in the same change.
- After a release, run `node apps/landing/scripts/sync_skills.mjs` in `../archplusplus` and tell the maintainer
  that the site copy needs publishing.
