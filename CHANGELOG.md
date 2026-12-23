# What changed

For people who use the program. How to read the numbers is in [docs/VERSIONING.md](docs/VERSIONING.md), what works today in
[HARDENING_STATUS.md](HARDENING_STATUS.md).

## 1.4.7-hardened.7 - 2026-12-22

How to update, what is different and what does not work yet: [docs/RELEASE-NOTES.md](docs/RELEASE-NOTES.md).

**Getting in.** The host stays reachable for you while strangers flood its port, by IPv4 and IPv6. A viewer that has connected before is served
first and is not stopped by the wrong passwords of others. The viewer says why a connection failed and how long to wait. A changed password ends
all sessions of the old one. A damaged settings file does not lose the password.

**Waking.** "Wake up" in the menu of a saved computer wakes it through its network, also from far away, through another of your computers that is
awake there. [How](docs/WAKE-ON-LAN.md).

**Through a proxy.** A viewer in a network that only lets a proxy out can use it, with SOCKS5 or HTTP CONNECT.

**When the network goes away.** The window says so within seconds, and nothing that you type meanwhile is carried out later. As soon as the network
is back, the session goes on where it was: picture, files, terminal, tunnels, a call.

**Files.** Copying works to and from every place that the account may use: FAT, exFAT, NTFS, network drives, linked folders. Folders can have any
size and depth. One bad file no longer ends the job, an interrupted copy goes on, and nothing is replaced without a question. Thousands of small
files no longer wait for each other, also over a slow connection. After a power failure on either side the transfer goes on, and a file that has
its name has its content. On a Windows computer, sticks with FAT and exFAT work now, too.

**Copy and paste.** Clips up to 256 MiB, any number of files, and from one remote computer to the next. When you connect, the newest copy is on
both sides, wherever you made it: what you copied at the office can be pasted at home. A large clip no longer ends the session. A paste waits for
the copy that belongs to it. Before several lines go to a program in the terminal that would run each at once, such as the command prompt of
Windows, the viewer shows them and asks. On Windows, programs that read a pasted file in very large pieces work.

**Picture and input.** The picture stays fresh on a slow line, behind a far one, on a slow computer and while you copy something large.
Four 4K displays no longer end the program or the service of a computer with little memory. A picture that stayed frozen while input worked is
corrected. The keyboard goes only to the window that you look at. Touch screens and viewers in virtual machines work.
"Type system password" types the password at the login screen with one click.
"Send clipboard keystrokes" and whole words from the keyboard of a phone are typed again; hardened.6 lost them.

**Linux.** The service runs on ordinary Ubuntu and Debian desktops, no longer limits what you do in the terminal (`sudo`, network tools, mounts),
and can be updated from its own terminal. If nobody could log in after an update, the version before it comes back by itself. Wayland works with
GNOME, the login screen included.

**Windows.** The service comes back after every fault and keeps its port. Files and pipes of the service are protected against other users.
Privacy mode is new, and nobody has tried it on a real computer yet. The viewer also comes as a single file that needs no installation and keeps
nothing on the computer. [How](docs/DEPLOYMENT.md#on-a-computer-that-is-not-yours).

**Android.** A phone can be reached again by itself after a restart, also before its PIN. The app shows whether it can be reached and why not, keeps
recordings and logs private, and is closed against other apps. It has a new signature.

**Libraries.** New versions of the video, sound and encryption libraries, built from source. Many unused ones are gone.

## 1.4.7-hardened.6 - 2026-07-14

Never published. Only whoever has built it has it.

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
