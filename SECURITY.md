# Security

## Reporting a problem

Please report security problems privately: use **Report a vulnerability** on the repository's Security tab if it is there, or contact the owner directly. Don't open a public issue. Leave out real server addresses and credentials.

## What Shanty protects

**Your sign-in.** Passwords and API keys go to Windows Credential Manager, the macOS Keychain or the Linux Secret Service. Settings hold only your server's address and user name. Secrets are not written to logs.

**The connection.** `https` is required except to your own computer, unless you allow `http` for a server. Certificates are verified by the operating system, and verification can't be turned off. Requests that carry a sign-in don't follow redirects. A saved password isn't carried over if you change a server's address or sign-in method.

**Your computer, from the server.** What a server sends is treated as untrusted:

* Control characters and text direction overrides are removed from what is shown.
* Download names are reduced to a plain file name, can't replace an existing file, and keep their ending only if it is an audio or video one.
* Only `http` and `https` links without embedded credentials are opened in a browser.
* HTML in biographies and notes is reduced to text.
* API answers, event lines and playlists have size limits.

## What it can't protect against

* **The Subsonic sign-in.** The usual method sends an MD5 hash of your password and a random salt with each request. Anyone who can read a request can try to guess the password from it, and can reuse it. This is how the protocol works. `https` keeps requests private on the way, but your server's access logs, or a proxy's, may still record them. Use an API key where your server offers one, and a password you use nowhere else.
* **Password sent as it is.** This option, for servers that need it, puts the password itself, only encoded, in most requests.
* **Unencrypted connections**, once you allow them.
* **A malicious server** can still send you anything it likes as music, and audio is decoded in Shanty's own process. The decoders are written in Rust, but have not been audited as part of this project.
* **Other software running as you** can use your credential store and read your settings.
* **Internet radio** connects to whatever address the station has, without your sign-in. That station sees your network address.
* **Portable copies** keep settings and logs beside the program. Don't unpack one into a folder other people can write to.

## Builds

Release builds made with `cargo xtask release` use the dependency versions in `Cargo.lock` and remove the builder's folder names. On Windows they are built with Control Flow Guard and load system libraries only from the system folder. Nothing is code signed with a publisher's certificate.

Dependencies are checked for known vulnerabilities, licences and sources with `cargo deny check`.

## Review

Shanty was written with AI help and has not had an independent security review.
