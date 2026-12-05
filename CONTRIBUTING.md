# Contributing to Shanty

Bug reports, suggestions and pull requests are welcome, particularly from people using screen readers or other Subsonic-compatible servers.

## Reporting a bug

Open a GitHub issue and include:

- The Shanty version from Help > About Shanty.
- Your operating system, screen reader and their versions, if relevant.
- Your server software and version, if relevant.
- The steps to reproduce the problem, including which keys you pressed.
- What you expected to happen and what actually happened. For accessibility issues, include what the screen reader announced and where focus ended up.

Help > Open the settings and log folder gives you access to the logs. Check them before attaching anything. Remove private server addresses, usernames, credentials, personal file paths and other sensitive information.

Report vulnerabilities privately as described in [SECURITY.md](SECURITY.md), rather than opening a public issue.

## Sending changes

Read the [build instructions](docs/building.md) and [architecture notes](docs/architecture.md). Work on a separate branch and open a pull request against main.

Run the formatting, Clippy and test commands in the build guide. If your changes affect the interface, test them with a screen reader where possible and state which one you used. If you couldn't test a platform or feature, say so.

Update the user guide when behaviour, menus or shortcuts change. Use plain English, exact control names and keyboard instructions rather than directions that rely on seeing the screen. If you've used AI to help with your contribution, please mention it.

Never commit real credentials, private server details or signing keys.
