# RustDesk, hardened fork

Use your own computers from anywhere, over the open internet, with an address and a password and nothing else.

You see the screen of the other computer, type, click, hear it, copy and paste text, pictures and files in both directions, open a
terminal, or reach its network through a tunnel. Nobody has to sit there. No account, no company and no server of anybody is in
between: your viewer connects directly to your computer.

This is a fork of [RustDesk](https://github.com/rustdesk/rustdesk) 1.4.7. It keeps what RustDesk can do and changes how one gets in.

## Is it for you?

**Yes, if** you own both computers, and the one that you want to reach has an address you can connect to: a public address, a port that
your router forwards, or your own VPN.

**No, if** you want to help other people by exchanging a number, or to reach computers behind a router that you cannot change. That
needs servers in between, and this fork has none. The original RustDesk does that.

## What it does not do

- It has no ID numbers, no relay, no account, no address book in a cloud, and no search in the local network.
- It does not look for updates and does not report anything to anybody.
- It has no one-time passwords, and nobody at the computer is asked to accept a connection. Whoever has the password has the computer, as
  with SSH. Choose a long one.
- It does not work together with the original RustDesk: both computers need this fork.

## State

The packages for Debian and Ubuntu, Windows and Android are under [Releases](https://github.com/BigBIueWhale/rustdesk_fork/releases). This page
describes the version in [FORK_VERSION](FORK_VERSION). If the newest release there has a lower number, this one is still being prepared, and
`hardened.1` and `hardened.5` lack most of what is described here. macOS and iOS exist as source only.

Nearly everything has been tried on virtual computers and in emulators, not on real ones. Linux desktops can be controlled on Xorg and,
with GNOME and KDE Plasma, on Wayland.

To find out in a few seconds whether RustDesk can show and control a Wayland desktop with your graphics card, open a terminal on that
computer and run `sudo /usr/share/rustdesk/rustdesk-screen test`: it says for each monitor whether it works, or why not, and leaves nothing
behind.

No independent expert has reviewed the cryptography.

[HARDENING_STATUS.md](HARDENING_STATUS.md) says for each part what works, how that is known, and what is open.

## Why trust it?

- The only way in is the password, proved by both sides with [CPace](https://datatracker.ietf.org/doc/draft-irtf-cfrg-cpace/) before
  anything else is read. A recording of the connection does not help to guess it, and somebody on the way cannot take part.
- Everything after that is encrypted and protected against changes, tunnels included.
- Guessing is slowed down until it is hopeless, without keeping you out, also while thousands of addresses flood the port.
- Parts of the original that let others in, loaded programs or sent data out are deleted, not switched off.
- Two builds of the same source give the same package. Others will be able to check that when the images with the compilers are published.

[requirements.html](requirements.html) describes all of this completely, the protocol to the byte included.

## Where to go

| You want to | Read |
| --- | --- |
| install, set up, update or remove it | [docs/DEPLOYMENT.md](docs/DEPLOYMENT.md) |
| wake a sleeping computer | [docs/WAKE-ON-LAN.md](docs/WAKE-ON-LAN.md) |
| control a phone | [docs/ANDROID-SERVER.md](docs/ANDROID-SERVER.md) |
| check a package before you install it | [docs/RELEASE-VERIFICATION.md](docs/RELEASE-VERIFICATION.md) |
| build it, or run its tests | [scripts/README.md](scripts/README.md) |
| change something | [docs/CONTRIBUTING.md](docs/CONTRIBUTING.md) |
| update from an earlier release | [docs/RELEASE-NOTES.md](docs/RELEASE-NOTES.md) |
| know what changed | [CHANGELOG.md](CHANGELOG.md) |
| review the cryptography | [docs/CRYPTO-AUDIT-SCOPE.md](docs/CRYPTO-AUDIT-SCOPE.md) |

## License

[GNU AGPL 3.0](LICENCE), like the original. This project does not belong to the RustDesk project and is not endorsed by it. The name and
the logo RustDesk belong to their owners.
