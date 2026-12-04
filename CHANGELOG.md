# VectorCraft Own

This is my own VectorCraft, based on ArtCraft's 0.24.1 (`v0.24.1`, f4922aa7ac). It lives on
`main` of the fork deepfold9118/vectorcraft. Changes from ArtCraft are brought in one at a time
with `git cherry-pick -x`, never by syncing the fork.

Each release has its own folder, `dist\<version>\`, made by `.\build-release.ps1`. The script
also points the Start menu shortcut "VectorCraft Own" at the newest one. Every release bumps the
patch number.

It runs separately from ArtCraft's VectorCraft, which can stay installed:

- Its settings live in `%APPDATA%\VectorCraft Own`. The first start copies ArtCraft's
  `%APPDATA%\VectorCraft` into that folder; ArtCraft's folder is never changed.
- It doesn't check ArtCraft for updates (Help › Check for Updates says so in the status bar).

## 0.24.2 (2026-12-04)

The first release, with everything added to 0.24.1 so far:

- **Anchor Point tool: Shift keeps handles pulled out of an anchor at 45° steps** (my ArtCraft
  PR #9162, merged there on 2026-11-28 and cherry-picked onto 0.24.1).
- **Eyedropper magnifier.** A magnifier follows the Eyedropper over the canvas and shows the
  colour a click there picks. Turn it off in Preferences › General › Show Magnifier While
  Sampling with the Eyedropper.
- **Eyedropper picks the artboard background.** A click on empty artboard picks its colour (or
  white), so cut-out shapes can match the paper. Shift-click does the same.
- **Pick colours anywhere on screen (Windows).** Press with the Eyedropper on the canvas and drag
  past its edge to sample panels or other apps, with their own magnifier. The Color Picker's
  Sample Color from Screen uses the same sampler.
- **Separate from ArtCraft's VectorCraft:** its own settings folder, no ArtCraft update check, and
  a release folder per version.
