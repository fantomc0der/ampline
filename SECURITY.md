# Security

## Reporting a problem

Please report a security problem privately, not in a public issue. On the repository's **Security** tab, choose **Report a vulnerability**, or go straight to <https://github.com/fantomc0der/ampline/security/advisories/new>. Only the maintainer sees the report.

Say what you did, what happened, and which version and system you used (`ampline --version`). A file or a stream address that shows the problem helps most.

This is a project with one maintainer, so an answer can take a while. A confirmed problem is fixed in a new release.

## Which versions get fixes

The latest release. Older releases are not patched; the fix is to update.

## Checking a download

Each release has a `SHA256SUMS` file beside the downloads. It shows that a download arrived whole. On Linux, with both files in one folder:

```sh
sha256sum --check --ignore-missing SHA256SUMS
```

On macOS, `shasum -a 256 <file>` prints the number, and in PowerShell on Windows `Get-FileHash <file>` does. Compare it with the file's line in `SHA256SUMS`.

To check that a file is the one this repository's release workflow built, and that the release has not been changed since it was published, use the [GitHub CLI](https://cli.github.com):

```sh
gh release verify v1.0.0 --repo fantomc0der/ampline
gh release verify-asset v1.0.0 ampline-x86_64-unknown-linux-gnu.tar.gz --repo fantomc0der/ampline
gh attestation verify ampline-x86_64-unknown-linux-gnu.tar.gz --repo fantomc0der/ampline --signer-workflow fantomc0der/ampline/.github/workflows/release.yml --source-ref refs/heads/main
```

Put the version and the file you downloaded in place of the ones shown. These commands need a recent GitHub CLI that is signed in (`gh auth login`).

## What the program reaches

Ampline opens no network connection until you ask for one: an internet radio address you play, or Spotify once you choose `Spotify playlist`. The Spotify sign-in is kept in `spotify.json` in the configuration folder. On Linux and macOS only your user can read it; on Windows it has the permissions of your profile folder.
