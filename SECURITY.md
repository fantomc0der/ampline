# Security

## Reporting a problem

Please report a security problem privately, not in a public issue. On the repository's **Security** tab, choose **Report a vulnerability**, or go straight to <https://github.com/fantomc0der/ampline/security/advisories/new>. Only the maintainer sees the report.

Say what you did, what happened, and which version and system you used (`ampline --version`). A file or a stream address that shows the problem helps most.

This is a project with one maintainer, so there is no promised response time. You can expect an answer within about a week, and a fix in a new release when the problem is confirmed.

## Which versions get fixes

The latest release. Older releases are not patched; the fix is to update.

## Checking a download

Each release lists a `SHA256SUMS` file beside the downloads. It shows that a download arrived whole. To check that a file is the one this repository's release workflow built, and that the release has not been changed since it was published, use the [GitHub CLI](https://cli.github.com):

```sh
gh release verify v1.0.0 --repo fantomc0der/ampline
gh release verify-asset v1.0.0 ampline-x86_64-unknown-linux-gnu.tar.gz --repo fantomc0der/ampline
gh attestation verify ampline-x86_64-unknown-linux-gnu.tar.gz --repo fantomc0der/ampline
```

Put the version and the file you downloaded in place of the ones shown.

## What the program reaches

Ampline opens no network connection until you ask for one: an internet radio address, or a Spotify playlist after the one-time setup. The Spotify sign-in is kept in the per-user configuration folder, readable only by you where the system allows it.
