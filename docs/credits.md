# Credits

Shanty uses a number of open-source libraries. Thanks to everyone who's contributed to them, particularly the developers working on accessible desktop applications.

The full licence texts of everything built into the program are in `THIRD-PARTY-LICENSES.txt`, which comes with every package.

## accessware

[accessware](https://github.com/accessware) makes libraries for accessible desktop programs. Shanty relies on these, all under the MIT licence:

* [quiet-list](https://github.com/accessware/quiet-list): the main list on Windows and Linux, whose rows can change without being read out again
* [live-region](https://github.com/trypsynth/live-region): messages spoken by your screen reader
* [wx-utils](https://github.com/accessware/wx-utils): dialogs, shortcut editing and global shortcuts
* [key-chord](https://github.com/trypsynth/key-chord): reading and writing keyboard shortcuts
* [homeport](https://github.com/trypsynth/homeport): finding where settings belong
* [logkeeper](https://github.com/accessware/logkeeper): log files
* [doorbell](https://github.com/accessware/doorbell): keeping one copy running
* [shipfitter](https://github.com/accessware/shipfitter): building the documents and packages
* [ship-shape](https://github.com/accessware/ship-shape): checking for, verifying and installing updates
* [patois](https://github.com/accessware/patois): translations, used by the libraries above

## Interface

* [wxWidgets](https://wxwidgets.org/): the native controls, under the [wxWindows Library Licence](https://wxwidgets.org/about/licence/)
* [wxDragon](https://github.com/AllenDang/wxDragon): Rust bindings for wxWidgets, MIT or Apache 2.0
* [objc2](https://github.com/madsmtm/objc2): talking to macOS, MIT

This software is based in part on the work of the Independent JPEG Group.

## Sound

* [Symphonia](https://github.com/pdeljanov/Symphonia): the audio decoders, under the Mozilla Public License 2.0, used unmodified
* [rodio](https://github.com/RustAudio/rodio) and [cpal](https://github.com/RustAudio/cpal): playback
* [ebur128](https://github.com/sdroege/ebur128): measuring loudness to the EBU R128 standard, MIT
* [souvlaki](https://github.com/Sinono3/souvlaki): media keys and the now-playing panel

## Network and security

* [ureq](https://github.com/algesten/ureq) and [rustls](https://github.com/rustls/rustls): HTTP and TLS
* [quick-xml](https://github.com/tafia/quick-xml): reading what network players send, MIT
* [keyring](https://github.com/open-source-cooperative/keyring-rs): the system's credential store
* [Minisign](https://jedisct1.github.io/minisign/) and [minisign-verify](https://github.com/jedisct1/rust-minisign-verify): signatures on updates

## Servers

Shanty talks to [Navidrome](https://www.navidrome.org/) and other [OpenSubsonic](https://opensubsonic.netlify.app/) servers. It contains none of their code.

## Development and documentation

Shanty was co-authored by kieranlittle667 and Anthropic's Claude Sonnet 5.5, using Claude Code. The documentation was rewritten with help from OpenAI's GPT-6.2.
