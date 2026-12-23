# Security policy

## Reporting a problem

Please report security problems privately: use **Report a vulnerability** on the repository's Security tab. Don't open a public issue. Leave out real server addresses and credentials.

## Security controls

**Your sign-in.** Passwords and API keys go to Windows Credential Manager, the macOS Keychain or the Linux Secret Service. Settings hold only your server's address and user name. Secrets are not written to logs.

**The connection.** `https` is required except to your own computer, unless you allow `http` for a server. Certificates are verified by the operating system, and verification can't be turned off. Requests that carry a sign-in don't follow redirects. A saved password isn't carried over if you change a server's address or sign-in method.

**Your computer, from the server.** What a server sends is treated as untrusted:

* Control characters and text direction overrides are removed from what is shown.
* Download names are reduced to a plain file name, can't replace an existing file, and keep their ending only if it is an audio or video one.
* Only `http` and `https` links without embedded credentials are opened in a browser.
* HTML in biographies and notes is reduced to text.
* API answers, event lines and playlists have size limits.

## Limitations and risks

* **The Subsonic sign-in.** The usual method sends an MD5 hash of your password and a random salt with each request. Anyone who can read a request can try to guess the password from it, and can reuse it. This is how the protocol works. `https` keeps requests private on the way, but your server's access logs, or a proxy's, may still record them. Use an API key where your server offers one, and a password you use nowhere else.
* **Password sent as it is.** This option, for servers that need it, puts the password itself, only encoded, in most requests.
* **Unencrypted connections**, once you allow them.
* **A malicious server** can still send you anything it likes as music, and audio is decoded in Shanty's own process. The decoders are written in Rust, but have not been audited as part of this project.
* **Other software running as you** can use your credential store and read your settings.
* **Media servers** (UPnP and DLNA) have no sign-in and use plain `http`, so others on your network can see what you play. Shanty only connects to media servers at local network addresses, and only fetches songs from the server that listed them.
* **Internet radio** connects to whatever address the station has, without your sign-in. That station sees your network address.
* **Portable copies** keep settings and logs beside the program. Don't unpack one into a folder other people can write to.

## Build and signing security

Release builds made with `cargo xtask release` use the dependency versions in `Cargo.lock` and remove the builder's folder names. On Windows they are built with Control Flow Guard and load system libraries only from the system folder.

From 0.7.2, the Mac app and disk image use Developer ID signatures. The disk image carries Apple's notarisation ticket. Earlier releases used a local certificate. The Windows files aren't code signed.

When you update from an earlier Mac release, open the verified disk image and copy Shanty to Applications. macOS may ask you to allow access to your existing Keychain items again. Shanty checks the Apple team, Developer ID certificate type, bundle identifier and version before installing subsequent Mac updates.

## Updates

A build has updates only if it was given a releases repository and a public key (see [releasing](docs/releasing.md)). It then reads that repository's releases from GitHub, and installs a download only if its [Minisign](https://jedisct1.github.io/minisign/) signature matches the key built into the app. This covers the update itself, not your first download.

Limits worth knowing:

* Whoever has the secret key and its password can send code to every copy.
* If the key is stored in GitHub for the release build, anyone who can change this repository's workflows, or take over an account that can, is able to use it.
* The signature covers a file's contents, not its version. Someone who controls the releases repository, without the key, could offer an older signed build as if it were newer.
* Release notes are not signed.
* Checking for updates tells GitHub your network address and the version you run. **Check for updates when Shanty starts** in Settings turns the automatic check off.

Dependencies are checked for known vulnerabilities, licences and sources with `cargo deny check`.

## Review

Shanty was co-authored with Claude Sonnet 5.5 and has not had an independent security review. Automated dependency checks and functional testing are not a substitute for a security audit.
