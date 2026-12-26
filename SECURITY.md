# Security

## Reporting a problem

Please report a security problem privately, not in a public issue. On the repository's **Security** tab, choose **Report a vulnerability**, or go straight to <https://github.com/fantomc0der/ampline/security/advisories/new>. Only the maintainer sees the report.

Say what you did, what happened, and which version and system you used (`ampline --version`). A file or a stream address that shows the problem helps most.

This is a project with one maintainer, so an answer can take a while. A confirmed problem is fixed in a new release.

## Which versions get fixes

The latest release. Older releases are not patched; the fix is to update.

## What the program reaches

Ampline opens no network connection until you ask for one: an internet radio address you play, or Spotify once you choose `Spotify playlist`. The Spotify sign-in is kept in `spotify.json` in the configuration folder. On Linux and macOS only your user can read it; on Windows it has the permissions of your profile folder.
