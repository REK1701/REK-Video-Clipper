# Putting REK Video Clipper on GitHub and publishing updates

REK Video Clipper started from FilmCraft (MIT or Apache-2.0) and is its own product now. This is how it has a GitHub home
of its own, and how releases reach a friend's copy of the app.

State (2026-12-11): the repository `REK1701/REK-Video-Clipper` exists (public, empty); this folder's commit emails are
rewritten to the GitHub no-reply address; `UPDATE_REPO` names the repository. The first push is still to do (section 3).

## 1. The repository

It is a new, empty repository, not a fork. A fork would copy FilmCraft's history, which this folder's history does not
share, and nothing is meant to go back to FilmCraft. It is public: the updater reads releases without signing in, and a
fork of a public repository could not be private anyway.

## 2. Before the first push (done)

- **Your email.** Every commit carries the email address it was made with, and a public repository shows it. The 268
  commits that had the real address were rewritten to the GitHub no-reply address
  (`<id>+<name>@users.noreply.github.com`), and `git config user.email` here is set to it for new commits.
  A backup of the old history is `Installer Build Files\git backup\before-email-rewrite-2026-12-11.bundle`. It still has
  the real address, so keep it private and never push it.
- **Only `main` was rewritten.** The `upstream*` and `sync-*` branches and the `rek-*` tags still point at the old
  commits, which carry the real address. Do not push them (`git push origin main` pushes `main` alone; never use
  `--all` or `--tags`).
- **Check what would go up.** `git status` should show nothing under `Installer`, `Installer Build Files`, `target`,
  `target-agent`, `plan` or any `.gguf` / model / media file. They are in `.gitignore`.
- **GitHub's own safety net.** Settings ▸ Emails ▸ "Block command line pushes that expose my email" makes GitHub refuse a
  push that has your real address in it.
- **Licence files stay.** Keep `LICENSE-MIT`, `LICENSE-APACHE`, `NOTICE` and `ATTRIBUTION.md` as they are.
- **Assets.** Every image, preset and texture needs an open licence and an entry in `ATTRIBUTION.md`
  (`cargo xtask assets` checks this).

## 3. Connect this folder and push

From `K:\Programs\REK Video Clipper`:

```powershell
git remote add origin https://github.com/REK1701/REK-Video-Clipper.git
git push -u origin main
```

GitHub may open a browser window to sign in the first time. The push sends the whole history of `main` (about 300
commits).

## 4. Where updates are published

The app asks the repository named in `crates/ui-egui/src/updates_ui.rs` (`UPDATE_REPO`, now `REK1701/REK-Video-Clipper`) for its
newest GitHub **Release**. The repository the updates come from must be **public**, or the app cannot read it. A setup
built before `UPDATE_REPO` was set does not check for updates, so rebuild once.

The app only compares the release's version number with its own; it does not need any particular file attached to
notice a newer release. Each release:
1. Bump the version (`Cargo.toml`), build the app (`tools\build-release.ps1`) and the setup
   (`Installer Build Files\build_installer.ps1`). The setup is `Installer\REK_Video_Clipper_V<version>_Setup.exe`.
2. Push, and tag it with the same version, three numbers: `git tag v1.12.0; git push origin v1.12.0`.
3. GitHub, Releases, **Draft a new release**, choose the tag, attach the Setup `.exe` (about 550 MB; GitHub allows
   2 GB a file), **Publish**.

## 5. What your friend does

First time: download the Setup from the Releases page and run it (Windows asks for administrator permission).

After that the app checks for a newer release each time it starts, and Help, Check for Updates... checks on request.
When there is one, a prompt says so. This build is not code-signed, so the prompt cannot install the update by itself:
its **Download** button opens the release page, and your friend runs the new Setup, which replaces the old version.

## Later: one-click updates

Two things would let the prompt install and restart by itself, and neither is done:
- **Code signing.** The updater's install on Windows requires the program and the installer to carry a valid
  signature from the same publisher. A signing certificate (or Microsoft's Trusted Signing service) costs money per
  year or month. It also removes Windows SmartScreen's "unknown publisher" warnings.
- **A per-user Windows Installer package.** The updater swaps in `rek-video-clipper-<version>-windows-x64.msi` for a copy
  installed per user; it does not know how to run our Setup. Draft WiX files for the program and for the tools and
  models are in `Installer Build Files\msi` with `build_msi.ps1`. They have never been built: WiX 7 asks for its
  licence terms (the Open Source Maintenance Fee, https://wixtoolset.org/osmf/) to be accepted first, and WiX 5 is the
  last version without that. The updater also expects the program to be named `rek-video-clipper.exe`.
