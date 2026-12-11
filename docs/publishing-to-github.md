# Putting REK Video Clipper on GitHub (a fork of FilmCraft) and publishing updates

REK Video Clipper started from FilmCraft (MIT or Apache-2.0) and is its own product now. This is how to give it a
GitHub home of its own, and how releases reach a friend's copy of the app.

Nothing here has been done yet: no remote is set, nothing has been pushed.

## 1. Make the repository

1. Sign in to GitHub. Open `https://github.com/storytold/filmcraft` and click **Fork** (top right).
   - Owner: your account. Repository name: `rek-video-clipper` (a fork can be renamed at any time).
   - Leave "Copy the main branch only" ticked.
2. In the fork: **Settings ▸ General ▸ Repository name** to rename it if you did not on creation.
3. **Visibility.** A fork of a public repository is public, and GitHub does not let you make it private. Two ways round it:
   - Keep it public. Then the source is public too (it is MIT or Apache-2.0 licensed, so that is allowed).
   - Or make a brand-new, empty repository (**New repository**, no README) instead of forking. It can be private, and
     the updater can still read releases from it only if it is public, so a private source repository needs a separate
     public one just for releases (section 4). A fork gains nothing for you, since nothing goes back to FilmCraft.

## 2. Before the first push

- **Your email.** Every commit carries the email address you committed with, which becomes public. To use GitHub's no-reply
  address instead: GitHub ▸ Settings ▸ Emails ▸ "Keep my email addresses private", copy the
  `<id>+<name>@users.noreply.github.com` address, then set it for new commits:

  ```powershell
  git config user.email "<id>+<name>@users.noreply.github.com"
  ```

  Old commits keep the old address unless the history is rewritten (ask, and I will do it for you).
- **Check what would go up.** `git status` should show nothing under `Installer`, `Installer Build Files`, `target`,
  `target-agent`, `plan` or any `.gguf` / model / media file. They are in `.gitignore`; confirm it with
  `git status --ignored | more`.
- **Licence files stay.** Keep `LICENSE-MIT`, `LICENSE-APACHE`, `NOTICE` and `ATTRIBUTION.md` as they are.
- **Assets.** Every image, preset and texture needs an open licence and an entry in `ATTRIBUTION.md`
  (`cargo xtask assets` checks this).

## 3. Connect this folder and push

From `K:\Programs\REK Video Clipper` (use your own account and repository name):

```powershell
git remote add origin https://github.com/<your-account>/rek-video-clipper.git
git push -u origin main
```

If you forked, the fork already has FilmCraft's history on `main` and this folder's history is unrelated to it, so the
first push is refused. Because the fork is yours and nothing is meant to go back to FilmCraft, replace its `main`:

```powershell
git push --force-with-lease -u origin main
```

(`--force-with-lease` refuses if the fork's `main` changed since you last looked.) Then in GitHub ▸ Settings ▸
Branches, make `main` the default branch. The `upstream*` and `sync-*` branches here are local notes of FilmCraft
versions; push them only if you want them public.

## 4. Where updates are published

The app asks the repository named in `crates/ui-egui/src/updates_ui.rs` (`UPDATE_REPO`, currently empty) for its newest
GitHub **Release**. Set it to `<your-account>/rek-video-clipper` (or a releases-only repository) and rebuild. The
repository the updates come from must be **public**, or the app cannot read it.

Each release:
1. Bump the version (`Cargo.toml`), build the app, then run
   `Installer Build Files\build_msi.ps1`. It writes `rek-video-clipper-<version>-windows-x64.msi` into
   `Installer Build Files\GitHub Release`. Add `-Tools` the first time and whenever the tools or models change.
2. Push, tag it (`git tag v1.12.0; git push origin v1.12.0`).
3. GitHub ▸ Releases ▸ **Draft a new release**, choose the tag, attach the `.msi` (and the tools `.msi` the first time),
   **Publish**. The file name must stay `rek-video-clipper-<version>-windows-x64.msi`, with the same version as the tag.

## 5. What your friend does

First time: download and run both `.msi` files from the Releases page (the tools one first). After that the app checks for a
newer release when it starts, and Help ▸ Check for Updates… checks on request.

An unsigned copy cannot install the update by itself (see below): the update prompt's **Download** button opens the
release page, and your friend runs the new `.msi`, which replaces the old version. Code signing is what makes the
button install and restart the app on its own.

## Code signing

The updater's one-click install on Windows requires the program and the `.msi` to carry a valid Authenticode
signature from the same publisher. Without one it offers the download page instead, and Windows SmartScreen shows
"unknown publisher" warnings on first run. A signing certificate (or Microsoft's Trusted Signing service) costs money
per year or month; it is the one thing standing between "open the page and run the file" and "click Update".
