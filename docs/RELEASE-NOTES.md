# From hardened.1 or hardened.5 to 1.4.7-hardened.7

This is for you if you use one of the two published releases. A build of your own that calls itself `hardened.6` behaves like `hardened.5`.

## In one minute

1. **Begin with the computers that are far away, one after the other. Update the one in front of you last.** Your present RustDesk can control
   the new version. The other way round, some things do not work until the far ones are updated ([below](#while-not-all-are-updated)).
2. **Linux:** open the RustDesk terminal of the far computer and type this. Compare the checksum before the last line.

   ```sh
   wget https://github.com/BigBIueWhale/rustdesk_fork/releases/download/v1.4.7-hardened.7/rustdesk-1.4.7-hardened.7.deb
   sha256sum rustdesk-1.4.7-hardened.7.deb
   sudo apt install ./rustdesk-1.4.7-hardened.7.deb
   ```

   The connection breaks and is back after 5 to 10 seconds.
3. **Then set a different password at once, before anything restarts that computer:** `sudo rustdesk --password`. That ends your connection. Come in with
   the new password, and only then go on to the next computer.
4. **Windows:** nobody has to be there. One line in the RustDesk terminal of the far computer downloads the setup program, and the rest is done in the
   remote window: compare the checksum, press Enter, and answer Yes when Windows asks. [Step by step](#windows). After half a minute you are in
   again with the same password.
5. **A phone** needs somebody beside it, and everything that is saved in the app is lost. [Write it down before](#android).

Saved computers, their passwords and settings stay on Linux and Windows. For an important computer, have a second way in before you begin, such as
SSH or somebody who is there. How to compare a checksum, and with what, is in [RELEASE-VERIFICATION.md](RELEASE-VERIFICATION.md).

## Linux

- **Only with `apt`, never with `dpkg -i`,** when you do it over a RustDesk connection. The former releases end their own terminal when they are
  updated. `apt` notices that and starts the update once more outside of it; `sudo journalctl -u rustdesk-update` shows what it has said. `dpkg` would
  die halfway, and nobody could connect until a restart. If `apt` says that it delays the package configuration because `apt-utils` is not
  installed, stop it with Ctrl+C and install that first.
- **Why a different password.** In the former releases, all programs of the account could read it. So the former one goes on opening only the desktop of
  this account, and after a restart mostly nobody gets in at the login screen with it. The new one opens the whole computer, with the login screen. The
  same one is refused. [More about it](DEPLOYMENT.md#update).
- *On Ubuntu, a double click* on the package does not update RustDesk, although the App Center then shows the new number. Use `apt`.
- *In a container* without systemd, set the password again after the change; the command no longer takes it as an argument.
  [How it runs there](DEPLOYMENT.md#in-a-container).
- *If nobody could log in to the new version,* the old one comes back by itself after five minutes. Each terminal of the viewer then still says that the
  computer has an older version, and `sudo journalctl -u rustdesk` says why the update did not work.
- *A power cut* during the update leaves the old or the new version running. This finishes the update, with the full path of the file:
  `sudo sh -c 'dpkg --configure -a; apt install /home/me/rustdesk-1.4.7-hardened.7.deb'`. With `dpkg -i` there is a moment of about 0.1 seconds, on
  a slow disk 1.5, in which the old release has deleted its service and a power cut leaves none. `apt` puts a guard there before.

## Windows

**Step by step,** with your present viewer or with the new one:

1. Open the remote window of the far computer. If Windows shows its sign-in page, sign in.
2. Open the RustDesk terminal of that computer, paste this one line with Ctrl+V, and press Enter:

   ```powershell
   Start-Process powershell '-NoExit curl.exe -L -O https://github.com/BigBIueWhale/rustdesk_fork/releases/download/v1.4.7-hardened.7/rustdesk-1.4.7-hardened.7-setup.exe; Get-FileHash rustdesk-1.4.7-hardened.7-setup.exe | Format-List Hash; pause; .\rustdesk-1.4.7-hardened.7-setup.exe --silent-install'
   ```
3. The remote window now shows a window of PowerShell with the download, and then the checksum. [Compare it](RELEASE-VERIFICATION.md). If it is right,
   click into that window and press Enter. If not, close it.
4. Windows asks for administrator rights, for a program of an unknown publisher. Click *Yes*. The connection breaks, and comes back by itself in the
   same window, usually within half a minute. The password, the options and the saved computers stay.

- **`hardened.5` breaks off every connection after about eight seconds** and comes back by itself. That is a fault of that release and ends with the
  update. What runs on the far computer goes on. Do each step just after the connection has come back, and never press Enter while "Connection error"
  is shown: that closes your viewer. If it happens, open it again and go on.
- **Before you have answered Yes,** nothing is changed. If the window of PowerShell or the question has gone, paste the line again.
- **At the sign-in page of Windows,** look before you type. Ten wrong passwords lock the account, usually for ten minutes.
- **Not with the `.msi`.** It cannot replace hardened.1 or .5, says so, and changes nothing. The third file, `-viewer.exe`, installs
  nothing.
- **With a double click** on the file instead, setup asks once more whether it may replace the old release, and says "RustDesk was updated." at the end.
- **Nobody can connect** for about ten seconds, and for some minutes on a slow computer. All sessions end, also those from this computer to others.
- Windows 10 before version 1803 has no `curl.exe`. Download the file there with the browser, in the remote window.
- **If the new release does not answer** within five minutes, setup brings the old one back by itself, and you come in as before. This tells you what
  happened: `Get-WinEvent -ProviderName "RustDesk Update" -MaxEvents 1 | Format-List Message`. Run setup again when the reason is gone.
- **If the power fails** during the update, it goes on by itself as soon as Windows starts again.
- **If another program holds a file of RustDesk,** for example a backup, setup waits up to an hour for it, and the old release goes on meanwhile.
  It names the file in the terminal and in the event log. After an hour it gives up and has changed nothing.
- *With hardened.5,* the service of the Windows firewall has to run, as it usually does. Otherwise Windows cannot remove that release. Setup says so
  and changes nothing.
- Shortcuts and `rustdesk://` links of the old release can be missing after it was brought back, until setup has run again. An update from
  hardened.2, .3 or .4 was never tried.

The files have no signature, because a certificate costs money every year. So Windows warns you:

- *After a download with the browser.* It may say that the file is not commonly downloaded; choose to keep it. When you start it, a blue window may say
  "Windows protected your PC". Compare the checksum first. Then right-click the file, *Properties*, *Unblock*, or type
  `Unblock-File .\rustdesk-1.4.7-hardened.7-setup.exe` in PowerShell. That is for this one file, and the protection stays on for all others. After the
  download with the line above, neither of them came.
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

## While not all are updated

These limits come from the former releases, and end when that computer is updated.

| You sit at | and control | Works | Does not |
| --- | --- | --- | --- |
| `hardened.1` or `.5` | the new version | picture, typing, copy and paste, files, terminal, camera | pasting a text of 2 MB or more; sending a file above 64 MB when the line is slower than your drive |
| the new version | `hardened.5` | picture, mouse, typing, copy and paste of text, terminal, camera | the file manager stays empty |
| the new version | `hardened.1` | picture, mouse, keys, terminal, camera | not tried: files, copy and paste |

## What is different

- **IPv6.** The host listens on IPv4 and IPv6. Look at your router: a computer that was hidden behind it for IPv4 can now be reachable from the
  internet by IPv6. The password protects it in the same way.
- **When the network goes away,** the window says so after three seconds. What you type or click then is not carried out later, and a key that was
  held is let go. The session goes on by itself, for half a minute with remote control and five with files, terminals and tunnels. After that the
  viewer logs in again.
- **Passwords.** A new one that is easy to guess is refused; the one that you have keeps working. A changed password ends every open session of the
  former one, tunnels included.
- **Windows, coming from `hardened.1`:** that release also left the password in the settings of the user who had set it, where every program of his
  could read it. This one removes it there. **Set a new password after the update, a different one.** Copies can remain in the PowerShell history,
  because `.1` took the password on the command line, and in backups.
- **Windows: setting the password** opens a small window that asks for administrator rights. `rustdesk --password` needs them too.
- **Windows: administrator rights** for the far files and the far terminal. In the menu of the file manager, or of the terminal's tab, choose
  "Administrator rights"; on a phone, in the menu of the computer. Nobody has to answer a question there. It is off until you choose it.
  The terminal is then Windows PowerShell without your profile, your own modules, `PATH` and history, because every program of yours could change
  those. What you start in it may load them again. Drive letters that only you have connected are missing, and most files in `System32` belong to
  Windows itself. If the user there has no such rights, or Windows keeps them for another account ("Administrator protection"), you get the
  ordinary ones and a message. Such a session cannot be ended in the window that shows the connections on that computer, and the window says so.
- **Windows: `rustdesk-setup.exe` installs.** The former one also ran the program without installing it when you just opened it. There is a file of its own
  for that now, `rustdesk-1.4.7-hardened.7-viewer.exe`. It can only control others, and keeps nothing on the computer
  ([more](DEPLOYMENT.md#on-a-computer-that-is-not-yours)). The former one left addresses and passwords behind.
- **Linux without a desktop and without a login screen,** for example after a failed update of a graphics driver: after 30 seconds the terminal and
  the files are there, with the rights of **root**.
- **Through a proxy:** the viewer can reach your computers from a network that only lets a proxy out, SOCKS5 or HTTP CONNECT, also `ssh -D`. Choose it under
  *General* in the settings. It is off, and RustDesk looks for none by itself.
- **A sleeping computer can be woken:** "Wake up" in its menu, through another of your computers that is awake there. Both need the new version, and
  you have to have been connected to the sleeping one with it before. [How to set it up](WAKE-ON-LAN.md).
- **The port can be chosen:** `rustdesk --port`, or *Security* in the settings. The former one stays open until you have come in by the new one.
- **Sharper text.** What rests on the screen becomes as sharp as the quality setting allows, usually within a second or two, on a slow line later.
  Typing does not wait for it.
- **Copying and typing at the same time:** beside a large paste or an upload on a slow line, the picture goes on, and a letter that you
  type usually appears within half a second. Before, both waited for the file. Both computers need the new version for that.
- **What you copy for a locked Windows computer** waits there until it is unlocked, and arrives then.
- **Dragging files** from your computer onto the list of the other one in the file window sends them. That did not work before.
- **Keys in the terminal:** Ctrl+A now goes to the far computer. Ctrl+Shift+A marks everything. Ctrl+V and Ctrl+Shift+V paste.
- **Copied folders** now bring what their links lead to, wherever that is, so they can be larger than you expect. What cannot be read is named at the end.
- **Names that a drive refuses,** such as `12:30.log` on a USB stick, are adapted, and the job list says so.
- **Linux with Wayland, as on Ubuntu:** such a computer can now be controlled. And when you sit at one, what you type in a session now reaches the
  other computer. In the former releases nothing of it did.
- **Recording incoming sessions** pauses while the only viewer is a phone whose app is in the background, because no pictures are made then.
- **The window for incoming sessions** on a controlled computer waits in the taskbar and no longer opens over your work.
- **Android: Stop holds.** A phone that you have stopped stays stopped, also after a restart or an update, until somebody starts it there. Otherwise it
  comes back by itself, also before its PIN is entered. You type the PIN on your keyboard, and a call can be answered from its notification.
  On the lock screen, a number that you type goes to the keys for the PIN, also while an app is open above it. Android does not say when such an app has left, and
  your PIN could land in it otherwise. Text goes into the app.
- **The licences** of RustDesk and of all libraries in it are under *About*.

## What does not work yet

- *Never tried:* a real phone, a real graphics card with Wayland.
- *Windows:* a computer without a monitor shows no picture, and the viewer says so. Files and the terminal work. What helps is
  [a dummy plug](DEPLOYMENT.md#without-a-monitor).
- *Android:* the window of a banking app and others that are protected stay black, and so does the field for the PIN. While
  you type it, the phone shows how many digits there were.
- *Copy and paste:* what was copied on a phone before you connected does not come by itself. A file whose path, from the copied folder on, has
  more than 259 characters is left out and named when you paste it on Windows. The file transfer has no such limit.
- *Slow or far connections:* above a round trip of about half a second, the picture needs up to three seconds after an outage.
- macOS and iOS are no part of this release.

[The status](../HARDENING_STATUS.md) has the complete list.
