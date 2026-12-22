# From hardened.1 or hardened.5 to 1.4.7-hardened.7

This is for you if you use one of the two published releases. A build of your own that calls itself `hardened.6` behaves like `hardened.5`.

**In short.** Update your computers in any order: old and new ones can control each other, only without what is new. Saved computers, passwords
and settings stay on Linux and Windows. **On a phone everything is lost once**, see [below](#android). Give yourself another way to an important
computer before you update it from afar, for example SSH, or somebody who is there.

[Check each package](RELEASE-VERIFICATION.md) before you install it.

## Linux

```sh
sudo apt install ./rustdesk-1.4.7-hardened.7.deb
```

**Over a RustDesk connection only with `apt`, never with `dpkg -i`.** The former releases end their own terminal when they are updated. `apt` notices
that and starts the update once more outside of it. The connection breaks and comes back after a few seconds; `sudo journalctl -u rustdesk-update`
shows what the update has said. `dpkg` would die halfway, and nobody could connect until a restart. If `apt` says that it delays the package
configuration because `apt-utils` is not installed, stop it with Ctrl+C and install that first.

**Then set a new password:** `sudo rustdesk --password`, or in the window. Until then, the passwords of the former release open what they have opened
there: each only the desktop of its own account. The new one opens the whole computer, with the login screen.

## Windows

**Do not update from hardened.1 or .5 yet.** The new setup cannot replace these releases.

The files have no signature, because a certificate costs money every year. So Windows warns you:

- *After the download.* The browser may say that the file is not commonly downloaded; choose to keep it. When you start it, a blue window may say
  "Windows protected your PC". Compare the checksum first. Then right-click the file, *Properties*, *Unblock*, or type
  `Unblock-File .\rustdesk-setup.exe` in PowerShell. That is for this one file, and the protection stays on for all others.
- *At the question for administrator rights* it says "Publisher: Unknown". That is expected.
- *Smart App Control*, which is on in some new installations of Windows 11, blocks every program without a signature and
  [knows no exception](https://support.microsoft.com/en-us/windows/smart-app-control-frequently-asked-questions-285ea03d-fa88-4d56-882e-6698afdb7003).
  RustDesk runs there only while you leave it switched off. *Windows Security*, *App & browser control* shows whether it is on.

## Android

The key that signed the former app is lost, and Android refuses an update with another one: “App not installed as package conflicts with an
existing package.” Nothing is lost by trying. Remove the old app, then install the new one.
**That deletes everything in it: saved computers, their passwords, favourites and settings.** The old app cannot export them. Write down before:

- *Addresses.* The list shows them. For a computer that you have given a name, open ⋮ beside it: the first line, *Connect*, has its address.
- *Passwords.* The app cannot show them, because it stores only a value made from each. If you do not know one any more, set a new one at that
  computer first, while you still get in.
- *Settings* that you have changed.

Recordings stay. They are in the folder under *Settings*, *Recording*, usually `RustDesk/ScreenRecord` on the phone. The new app keeps its own in
a private folder, with *Save all to a folder*.

A phone that is controlled needs somebody beside it for this: the connection ends with the old app, and the new one needs its password and the
permissions again ([how](ANDROID-SERVER.md)).

## What is different

- **IPv6.** The host listens on IPv4 and IPv6. Look at your router: a computer that was hidden behind it for IPv4 can now be reachable from the
  internet by IPv6. The password protects it in the same way.
- **When the network goes away,** the window says so after three seconds. What you type or click then is not carried out later, and a key that was
  held is let go. The session goes on by itself, for half a minute with remote control and five with files, terminals and tunnels. After that the
  viewer logs in again.
- **Passwords.** A new one that is easy to guess is refused; the one that you have keeps working. A changed password ends every open session of the
  former one, tunnels included.
- **Windows: setting the password** opens a small window that asks for administrator rights. `rustdesk --password` needs them too.
- **Windows: `rustdesk-setup.exe` installs.** The former one also ran the program without installing it when you just opened it. That is gone for now.
- **Linux without a desktop and without a login screen,** for example after a failed update of a graphics driver: after 30 seconds the terminal and
  the files are there, with the rights of **root**.
- **The port can be chosen:** `rustdesk --port`, or *Security* in the settings. The former one stays open until you have come in by the new one.
- **Copied folders** now bring what their links lead to, wherever that is, so they can be larger than you expect. What cannot be read is named at the end.
- **Names that a drive refuses,** such as `12:30.log` on a USB stick, are adapted, and the job list says so.
- **The window for incoming sessions** on a controlled computer waits in the taskbar and no longer opens over your work.
- **Android: Stop holds.** A phone that you have stopped stays stopped, also after a restart or an update, until somebody starts it there. Otherwise it
  comes back by itself, also before its PIN is entered.

## What does not work yet

- *Never tried on real devices:* a real phone, a real graphics card with Wayland, Windows 10. On Windows also sound, the file manager, camera, tunnels,
  several monitors and privacy mode.
- *Windows:* a computer without a monitor shows no picture. The terminal has no administrator rights.
- *Android:* the window of a banking app and others that are protected stay black, and so does the field for the PIN. You type the PIN on your keyboard, and the phone shows how many digits there were.
- *Copy and paste:* what was copied on the other computer before you connected does not come. A file whose path, from the copied folder on, has
  more than 259 characters is left out and named, between all systems, also from Linux to Linux. The file transfer has no such limit.
- *Slow or far connections:* above a round trip of about half a second, the picture needs up to three seconds after an outage.
- macOS and iOS are no part of this release.

[The status](../HARDENING_STATUS.md) has the complete list.
