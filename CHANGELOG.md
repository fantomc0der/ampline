# Changelog

What changed in each release of Ampline, newest first. The layout follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

Ampline follows semantic versioning, read from the seat of the person using it. A patch release (1.0.x) only fixes things. A minor release (1.x.0) adds things, and your keys, command-line options, settings file and saved playlists keep working. Only a major release may remove or change one of those. A newer version always reads an older version's settings; going back to an older version is not promised.

The minimum Rust version, the Cargo features and the exact look of the screen are not part of that promise.

## Unreleased

## 1.0.0-rc.1 - 2026-12-26

A candidate for 1.0.0, published so that the downloads can be tried before the release itself. If nothing turns up, 1.0.0 will be the same program. A candidate promises nothing about the versions that follow it.

This is the first version that can be downloaded and run without building it:

- Windows 10 and 11 on x86-64: `ampline-x86_64-pc-windows-msvc.zip`
- macOS 11 and newer on Apple silicon: `ampline-aarch64-apple-darwin.tar.gz`
- macOS 11 and newer on Intel: `ampline-x86_64-apple-darwin.tar.gz`
- Linux on x86-64: `ampline-x86_64-unknown-linux-gnu.tar.gz`
- Linux on 64-bit ARM: `ampline-aarch64-unknown-linux-gnu.tar.gz`

Linux needs glibc 2.35 or newer (Debian 12, Ubuntu 22.04 and newer) and the ALSA library, which desktop systems already have. Each archive holds the program, its license and the licenses of the libraries inside it. Opus decoding is included.

To try it on macOS or Linux, with the file name for your computer:

```sh
curl -LO https://github.com/fantomc0der/ampline/releases/download/v1.0.0-rc.1/ampline-aarch64-apple-darwin.tar.gz
tar xzf ampline-aarch64-apple-darwin.tar.gz
./ampline-aarch64-apple-darwin/ampline
```

On Windows:

```powershell
curl.exe -LO https://github.com/fantomc0der/ampline/releases/download/v1.0.0-rc.1/ampline-x86_64-pc-windows-msvc.zip
tar -xf ampline-x86_64-pc-windows-msvc.zip
.\ampline-x86_64-pc-windows-msvc\ampline.exe
```

The README's "Install" section still describes building from source. It changes with 1.0.0.

Before you try it:

- Ampline was written and used on Windows. The macOS and Linux programs pass the whole test suite on those systems, but nobody has listened to them yet.
- The downloads are not signed, so Windows and macOS may warn about the program the first time it runs.

If you run it on macOS or Linux, [an issue](https://github.com/fantomc0der/ampline/issues) that says "it plays" is as welcome as one that reports a fault. If your system warned you, please include its words.
