# Install and run

This guide covers computers. For a phone that is to be controlled, see [ANDROID-SERVER.md](ANDROID-SERVER.md). Before you install a
package, [check it](RELEASE-VERIFICATION.md).

The program is needed on both sides, best in the same version; `hardened.1` and later ones work together
[with some limits](RELEASE-NOTES.md#while-not-all-are-updated). The computer that you want to reach is called *host* here, the one in front of
you *viewer*.

## Debian and Ubuntu

```sh
sudo apt install ./rustdesk-1.4.7-hardened.7.deb
sudo rustdesk --password
```

The first command installs the program and starts its service, now and at every start of the computer. The second one asks twice for the
password that opens this computer. **Until a password is set, nothing listens.** From a script, use `sudo rustdesk --password-stdin` and
send the password to its standard input, never as an argument.

Give each computer its own long password. Whoever knows it has the whole computer. If two have the same, somebody on the line can lead you to
the one when you want the other, and neither of you notices. A password that is easy to guess is refused, with the
reason and an example of a good one; one that is in use already keeps working.

**The desktop can run on Xorg or on Wayland.** On Wayland, picture and keys go through the kernel, so the login screen and the lock screen
work as well. That has been tried with GNOME and KDE Plasma in virtual machines only. `sudo /usr/share/rustdesk/rustdesk-screen test` says in a few
seconds whether it works with your graphics card. With an NVIDIA card, `nvidia_drm.modeset=1` is needed.

**Do not let the computer sleep.** Nobody can connect to a sleeping computer. KDE Plasma puts it to sleep after 15 minutes without a
user, also on mains power, and so does GNOME in some distributions. Switch that off in the settings, under *Power Management* or *Power*, for each account and for the
login screen, or for all at once: `sudo systemctl mask sleep.target suspend.target hibernate.target hybrid-sleep.target`.

## Windows

There are three files. `-setup.exe` is the one to install. The `.msi` contains the same program, for administrators who distribute it. `-viewer.exe`
installs nothing and [only controls others](#on-a-computer-that-is-not-yours).

64-bit Windows 10 version 1607 or later, or Windows 11. Run `rustdesk-setup.exe` or the MSI as an administrator, then set the password in
the window of the program.

- The original RustDesk has to be uninstalled first. The two do not install over each other.
- `hardened.1` to `.6` are replaced only by the setup program, not by the MSI ([what happens then](RELEASE-NOTES.md#windows)).
- `rustdesk-setup.exe --silent-install` asks nothing and returns 0 for success, and another number for a failure. 3010 is a success as
  well, with something left for the next start of Windows: mostly old files that go then. If new files wait for it, setup says in the terminal
  and in the event log that Windows has to be restarted. Setup restarts Windows by itself in one case only: while `hardened.1` to `.6` are
  replaced, another program deletes the service of RustDesk, and Windows cannot make it again.
- **An update tries itself.** The new version logs in to itself with your password before the service starts, and Windows Installer looks for
  another 15 seconds whether the service stays. If either fails, the version before comes back by itself, with its settings, after five minutes
  at most. The start page and the first viewer say so. The reason is in the event log of Windows, under *Application*:
  `Get-WinEvent -FilterHashtable @{LogName='Application'; ProviderName='RustDesk'} -MaxEvents 3 | % { $_.Properties.Value }`
- **If another program has a file of RustDesk open** and Windows cannot end it, the update waits for five minutes at most, and you can connect
  meanwhile. After that it is refused, and nothing has changed. The event log names the program. End it, or restart Windows, and update again.
- **If the power fails** during an update, the version before is back about a minute after Windows has started. Then update once more.

### Without a monitor

If no monitor is connected, Windows has no desktop that could be shown. The viewer then says that the other computer has no screen. Files and
the terminal work all the same. For a picture put a **dummy plug** into a video output of the computer, HDMI or DisplayPort as it has them. It costs
a few euros, and Windows takes it for a monitor. A monitor that is only switched off is often enough too, but some of them disappear for
Windows when they are off.

## On a computer that is not yours

To reach your computers from there, nothing has to be installed, and you need no rights on it.

**On Windows,** open `rustdesk-1.4.7-hardened.7-viewer.exe`, for example from a stick. It can only control others; nobody can reach the computer
through it. It does not touch a RustDesk that is installed there. When you close it, it has forgotten all addresses, passwords and settings, and removes its
own files and what you had copied in it or on the other computer. It says so if there was something in the clipboard. What you want to take along, paste
before.

- *Take your computers along:* "Keep settings beside this file" in the settings puts them into a folder on the stick: addresses, names of computers and of
  users, the addresses of network cards for waking, the paths of unfinished transfers, the address of a proxy, and how you like the windows. Passwords never get there. The one for a
  login screen can only be typed, not saved. Whoever finds the stick can read the rest. If there is such a folder already, for example because somebody else has opened the same file in *Downloads*, the start page
  says so, and "Keep nothing this time" leaves it as it was. Opened for one computer, as with `--connect 192.0.2.10`, the viewer only reads the folder.
- *Windows warns of the file* because nobody known to Microsoft has signed it: *More info*, then *Run anyway*. [Check it](RELEASE-VERIFICATION.md)
  before, on a computer of yours. If the rules of a company allow only installed programs, or *Smart App Control* is on, it does not start.
- *If it could not clean up,* because the power failed or somebody ended it in the task manager, the files of the program stay in
  `%LOCALAPPDATA%\RustDesk Viewer`, with nothing of yours in them. The next start there removes them, or you do.
- *As administrator* it is not needed. It then puts its files below `%ProgramFiles%\RustDesk Viewer` meanwhile, and only reads the settings beside the file.

**What no program can prevent:** the computer belongs to somebody else. It can record what you type and see, the password too. So set a different password
on the host afterwards, from a computer that you trust. The network sees which address you connect to.

**What stays there:** recordings and files that you have saved, the names of files and folders that you have chosen in a window for that, a note of Windows
that a program with this name has run, and what the driver of the graphics card keeps to draw faster, which contains no picture.

**On Debian and Ubuntu,** unpack the package instead of installing it, and give the program an empty home folder:

```sh
dpkg-deb -x rustdesk-1.4.7-hardened.7.deb viewer
export XAUTHORITY=${XAUTHORITY:-$HOME/.Xauthority}
export HOME=$PWD/viewer/home XDG_CONFIG_HOME=$PWD/viewer/home XDG_CACHE_HOME=$PWD/viewer/home
mkdir viewer/home
viewer/usr/share/rustdesk/rustdesk
rm -r viewer
```

All that it keeps lies in `viewer/home` until the last line. Close the terminal afterwards, because it has the empty home folder too. The program needs
the libraries of an ordinary desktop.

## Make it reachable

The program listens on **TCP port 21118**, IPv4 and IPv6, and on nothing else.

- *Firewall of the host:* `sudo ufw allow 21118/tcp`. To allow only your own network:
  `sudo ufw allow from 192.0.2.0/24 to any port 21118 proto tcp`.
- *Router:* for IPv4, forward TCP port 21118 to the host. For IPv6, the host has an address of its own, and most routers have to
  be told to let connections to it in. Some let them in already, so a host that IPv4 hides behind the router can be reachable by
  IPv6. No UDP is needed.

It is made to stand in the open internet. A firewall that lets in only addresses you know makes it still safer.

### Another port

1. Let the new port in at the router and at the firewall of the host, as above. On Windows the service does the second part itself.
2. Choose it, here 4443. On Windows, open the terminal as an administrator and leave out `sudo`. The settings can do it as well, on the
   page "Security".

   ```sh
   sudo rustdesk --port 4443
   ```

   It takes effect at once, and open sessions go on. If another program has the port, nothing changes.
3. Connect from outside of your network, over a mobile phone for example, now with the port in the address, as in `203.0.113.7:4443`.

Until somebody has logged in that way, the former port stays open too. So you can change the port from afar, and a firewall that you forgot
does not lock you out. A login from the same network, a VPN or a container does not count, because it does not pass the router. Routers treat IPv4 and
IPv6 apart, so a host that has both waits for a login over each of them. If one of them never comes, enter the command once more, and the
former port closes at once. `rustdesk --port` alone shows how it stands and what is still missing.

## Connect

Type the address of the host in the viewer, for example `203.0.113.7`, `2001:db8::7` or `home.example.org`, with `:PORT` behind it if your
router uses another port. An IPv6 address with a port needs brackets, as in `[2001:db8::7]:PORT`, and one that begins with `fe80` the
network behind it, as in `fe80::7%eth0`. Then type the password.

`rustdesk --connect ADDRESS` does the same from a command line. `--file-transfer`, `--terminal`, `--view-camera` and `--port-forward` open the
other kinds of session.

**Saved passwords.** Every program that runs under your account can read the passwords that the viewer has saved, and log in to those computers. No system
prevents that without asking you each time. So do not save the password of an important computer, or use an account of its own for RustDesk. If the
computer in front of you was infected, set new passwords on all computers that were saved there.

**From a network that only lets a proxy out,** as in many companies: choose the proxy in the settings under *General*, SOCKS5 or HTTP CONNECT. All connections
of this viewer go through it then, also those in your own network, and never around it. Many proxies only allow port 443, so [choose that one](#another-port)
at the host. The proxy sees which address you connect to. The password and the session stay between the two computers. RustDesk does not look for a proxy
by itself, and does not use the one of the system. Waking a computer directly only reaches your own network then; through
[another computer](WAKE-ON-LAN.md) it works from anywhere. If the proxy refuses your user name and password, for example because the password has
expired, RustDesk sends them only once, so that your account there is not locked. It tries again when you change the settings or click "Reconnect" or
"Try again". Proxies that only take NTLM or Kerberos do not work. The login crosses the network unencrypted, and in a foreign network somebody can pose
as the proxy and gets it.

Your own SSH server is a proxy as well: `ssh -D 1080 me@server.example` on the computer in front of you, and then SOCKS5 with `127.0.0.1:1080`.

**The login screen.** "Type system password" in the menu of the session types the password of your account there, so that you do not have to do it after
each restart. The first time it asks for the password, and saves it if you want that; the pencil beside it changes or deletes it. Click into the field for the
password on the remote computer first, and press Enter yourself: the password goes to wherever the cursor is. It is never typed without that click. What was
said about saved passwords holds here as well. If the login screen of GNOME has several
keyboard layouts, the first one has to be active; the short name at the top right says which one is.

## Wake it from afar

A computer that sleeps can be woken with "Wake up" in its menu. Another of your computers that is awake in the same network sends the
packet for you. The computer has to be set up for it: [WAKE-ON-LAN.md](WAKE-ON-LAN.md).

## Does it run?

```sh
systemctl status rustdesk
rustdesk --port
sudo ss -lntp | grep rustdesk
```

The service can run while nothing listens: then no password is set. The start page of the program says so. A wrong password, a pause
after too many wrong ones, and an unreachable address each have their own message in the viewer.

Logs are in `~/.local/share/logs/RustDesk/` of the account that runs a part, for the service of root and of the user of the desktop;
`journalctl -u rustdesk` shows the messages of the service manager.

## Update

Install the new package in the same way, also in the RustDesk terminal over a connection. The old version works until the installation has
finished; a few seconds later the new one starts and the viewer connects again. If the connection breaks on the way, repeat the command.

**After a power cut** during the update the old or the new version runs, but `apt` may refuse every other work. This finishes the update, with the full
path of the file:

```sh
sudo sh -c 'dpkg --configure -a; apt install /home/me/rustdesk-1.4.7-hardened.7.deb'
```

On Ubuntu, a double click on the package only installs RustDesk where it is not there yet. It does not update: the App Center shows the number of
the new version and "Installed", and the old one stays. Use `apt`.

**From 1.4.7-hardened.6 or older.** These versions end everything in their own terminal when they are updated. `apt` notices that and starts
the update once more outside of it; `sudo journalctl -u rustdesk-update` shows what it has said. `dpkg -i`, or `apt` on a system without
`apt-utils`, would die halfway, and nobody could connect until a restart. After such an attempt, or to avoid it, with the full path of the file:

```sh
sudo systemd-run --collect --unit=rustdesk-update --setenv=DEBIAN_FRONTEND=noninteractive sh -c 'dpkg --configure -a; apt-get install --yes /home/me/rustdesk-1.4.7-hardened.7.deb'
```

The former password goes on, but it opens less. In these versions it was in the settings of the account that had set it, where all programs of this
account can read it. So after the update it opens only the desktop of this account. It can open more in two cases: the login screen with GDM or SDDM on
Wayland, and the desktops of other accounts if the settings once came from the official RustDesk. After a restart, mostly nobody can connect
until somebody has logged in at the computer itself. So set a **different** one before that:

```sh
sudo rustdesk --password
```

It opens the whole computer, with the login screen and also when no desktop runs. The former one opens nothing any more, and each account loses it from
its settings, at the latest at its next login. The same one is refused, because programs may have read it, and it may still be in the history of a
terminal or in a backup. RustDesk only recognizes the one of the desktop that is open at that moment. So do not take one either that another account of this
computer has had.

If you removed the old version before you installed this one, all of this is the same. After `apt purge`, nobody can connect until you set a password; choose a
different one then too.

**If the new version does not serve,** the former one comes back by itself, on systems with systemd. Before the new one serves anybody, it logs
in to itself with the stored password. If that has not worked after five minutes, it gives its place back, with the settings of before. Once it has
worked, nothing leads back any more, so nobody can bring an older version with its holes back by crashing the new one.

- *What you see.* For these five minutes nobody can connect. Then the start page of the program, `rustdesk --fork-version` and a message in the viewer name
  the version that failed, and `sudo journalctl -u rustdesk` says why. `hardened.1` to `.6` cannot show a message; there each terminal of the viewer
  still begins with the line that the computer has an older version.
- *What to do.* Install a better version soon, because whatever the new one was to repair is open again. To try the same package once more, write
  `sudo apt install --reinstall` and the full path of the file; without that word `apt` thinks that it is installed.
  Do not run `apt autoremove` before that: `apt` counts the libraries of the old version as no longer needed.

**If the desktop ends RustDesk again and again,** or the service crashes, three times in a row, or if the server hangs twice, it goes on without the
desktop: the terminal and the files work, the picture does not, and the viewer says so. It serves the account whose session is on the screen, with the
same password as before. After an update from `hardened.6` or older, that is the password of this account until you set a different one. When nobody has
been connected for ten minutes and no terminal is open, it tries the desktop again. After each failure it waits twice as long, up to a day. To try it at
once: `sudo systemctl restart rustdesk`. That ends the terminals.

There are no automatic updates. An older version does not install over a newer one; [VERSIONING.md](VERSIONING.md#going-back) says how to
go back.

## Stop, remove

| | |
| --- | --- |
| Stop it for good | `sudo systemctl disable --now rustdesk` |
| Remove it, keep the password | `sudo apt remove rustdesk` |
| Remove everything | `sudo apt purge rustdesk` |

On Windows, uninstalling keeps the password, the recordings and the logs in `%ProgramData%\RustDesk`. To delete them, run this as an
administrator in PowerShell afterwards: `Remove-Item -Recurse -Force "$env:ProgramData\RustDesk"`.

## Other ways to run it on Linux

*Other service managers.* `/usr/share/rustdesk/files/` contains files for OpenRC, runit and any manager that runs a program in the
foreground. Only one manager may run the service, so disable the one of systemd first. The package cannot stop a service that another
manager runs; stop it yourself before you update or remove the package.

*Your own systemd unit* in `/etc/systemd/system/rustdesk.service` is respected and never changed. Keep `RuntimeDirectoryPreserve=yes` in it.

*Without installation*, under your own account: start `rustdesk --server` with `DISPLAY` and `XAUTHORITY` of the X server that it should
show, for example below a supervisor of your own, and set its password with `rustdesk --password` under the same account.

## In a container

This is for a desktop with an X server of its own in a container, without systemd. There is no service then: the ordinary account that owns the
desktop runs the server itself. The examples are for Docker, with `desktop` as the name of the container.

- *Image.* `apt-get install -y ./rustdesk-1.4.7-hardened.7.deb` works while the image is built, and starts nothing.
- *Start.* The server ends together with the X server, and nothing else starts it again. So start it in a loop, as this account, once the
  desktop is there. If the X server uses a cookie, `XAUTHORITY` has to name its file.

  ```sh
  export DISPLAY=:0
  while true; do rustdesk --server; sleep 1; done
  ```

- *Password.* Set it in the running container, as this account or as root: `docker exec -it desktop rustdesk --password`. In a script,
  `printf '%s\n' "$PASSWORD" | docker exec -i desktop rustdesk --password-stdin`. The password as an argument, as `hardened.1` and `.5` took
  it, is refused, and so is one that is easy to guess. Look at the exit status: until a password is set, nothing listens.
  If other accounts use the container as well, say which one you mean: `runuser -u me -- rustdesk --password`. Root alone means whoever
  runs a server at that moment, and that is somebody else while yours is down.
- *Port.* Leave it alone inside, and choose the one outside: `-p 4443:21118`. Viewers then need `:4443` in the address.
- *Home folder.* Keep it outside of the image. The password and the settings are in `.config/rustdesk`. If an account of the host uses the same
  folder, and the host has RustDesk as well, give the container an `/etc/machine-id` of its own. With the one of the host, the password of the container
  counts as the former one of that account, and is removed when you set a different one on the host after its [update](#update).
- *Update.* Build the image with the new package and start it with the same home folder. The password goes with it, with one exception: **after
  the change from `hardened.1` or `.5`, set it again** if the new image has another `/etc/machine-id`, as a newly built one mostly has. The
  former password cannot be read there, and nobody can connect until then. So do this where you can enter a command in the container.
- *Copied files.* Pasting files into the container needs `--device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined`. With them, the
  container protects its host much less. Without them the viewer says that it cannot paste, and the file transfer brings the files as well.
  Everything else works without them; for sound, PulseAudio has to run in the container.
- *Addresses.* Look at the address that the window for incoming sessions shows when you connect from outside. If it is your real one, all is well.
  If it is one of the container network, such as `172.17.0.1`, all strangers share it with you. Docker does that when it runs without root
  rights, on Windows and macOS, and for IPv6 if the container has none. Then one stranger who keeps trying passwords keeps out every viewer that has not
  been connected since the last change of the password; the others get in. Let the container see the real addresses, for example with an ordinary
  Docker on Linux and the port published for IPv4 only, `-p 0.0.0.0:4443:21118`. Or let in only addresses that you know at the firewall of
  the host, which sees the real ones.
