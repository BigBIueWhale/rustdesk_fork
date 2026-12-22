# What changed

For people who use the program. How to read the numbers is in [docs/VERSIONING.md](docs/VERSIONING.md), what works today in
[HARDENING_STATUS.md](HARDENING_STATUS.md).

### In the source, not released yet

**Getting in.** The host stays reachable for you while strangers flood its port. A viewer that has connected before is served first and is not
stopped by the wrong passwords of others. The viewer says why a connection failed and how long to wait. A changed password ends all
sessions of the old one. A damaged settings file does not lose the password.

**Files.** Copying works to and from every place that the account may use: FAT, exFAT, NTFS, network drives, linked folders. Folders can have
any size and depth. One bad file no longer ends the job, an interrupted copy goes on, and nothing is replaced without a question.

**Copy and paste.** Clips up to 256 MiB, any number of files, what was copied before connecting, and from one remote computer to the next. A
large clip no longer ends the session. A paste waits for the copy that belongs to it.

**Picture and input.** A picture that stayed frozen while input worked is corrected. The keyboard goes only to the window that you look at.
Touch screens and viewers in virtual machines work.

**Linux.** The service runs on ordinary Ubuntu and Debian desktops, no longer limits what you do in the terminal (`sudo`, network tools, mounts),
and can be updated from its own terminal.

**Windows.** The service comes back after every fault. Privacy mode is new and covers the login screen as well. Files and pipes of the service are
protected against other users. Not finished yet.

**Android.** The app shows whether the phone can be reached and why not, keeps recordings and logs private, and is closed against other apps. Not
finished yet.

**Libraries.** New versions of the video, sound and encryption libraries, built from source. Many unused ones are gone.

**Updating to it.** Over a RustDesk connection, update a Linux computer this time only with the command from
[Update](docs/DEPLOYMENT.md#update): the usual `apt install` in the RustDesk terminal ends itself, and the computer can be reached again only
after a restart. The passwords go on, each only for the desktop of its account. Set a new one afterwards, which opens the whole computer:
`sudo rustdesk --password`. Then update the viewer as well: for the picture, both sides need this version.

## 1.4.7-hardened.6 - 2026-07-14

- The password of an installed computer belongs to its system service. Other programs of the user can no longer replace it.
- Windows is installed by Windows Installer only.
- Keys and buttons that a session holds down are released when it ends.
- Tunnels accept only programs on the viewer's own computer and have fixed limits.
- The program no longer keeps passwords for Windows Remote Desktop; its client asks for them.

## 1.4.7-hardened.5 — 2026-07-11

- On macOS too, the password belongs to the system service.
- A password that is equal to a preset one is stored when it is set.

## 1.4.7-hardened.4 — 2026-07-08

- The windows of RustDesk on the host can be used over a connection without an extra option.

## 1.4.7-hardened.3 — 2026-07-08

- The connection window on the host can be used over a connection too.

## 1.4.7-hardened.2 — 2026-07-08

- Pasting files works again on Linux with the service.

## 1.4.7-hardened.1 — 2026-07-07

The first release, based on RustDesk 1.4.7.

- Connections only by address, to TCP port 21118. No servers, no relay, no UDP, no automatic updates, no extensions, no accounts.
- The permanent password is the only way in, proved with CPace. Everything after it is encrypted, with a key for each direction.
- Remote control, files, terminal, tunnels and camera, each limited to what its kind of session needs.
- An Android phone can be controlled while its service runs.
