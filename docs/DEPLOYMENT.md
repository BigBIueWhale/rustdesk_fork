# Install and run

This guide covers computers. For a phone that is to be controlled, see [ANDROID-SERVER.md](ANDROID-SERVER.md). Before you install a
package, [check it](RELEASE-VERIFICATION.md).

The same package is needed on both sides. The computer that you want to reach is called *host* here, the one in front of you *viewer*.

## Debian and Ubuntu

```sh
sudo apt install ./rustdesk-1.4.7-hardened.7.deb
sudo rustdesk --password
```

The first command installs the program and starts its service, now and at every start of the computer. The second one asks twice for the
password that opens this computer. **Until a password is set, nothing listens.** From a script, use `sudo rustdesk --password-stdin` and
send the password to its standard input, never as an argument.

Give each computer its own long password. Whoever knows it has the whole computer. A password that is easy to guess is refused, with the
reason and an example of a good one; one that is in use already keeps working.

**The desktop can run on Xorg or on Wayland.** On Wayland, picture and keys go through the kernel, so the login screen and the lock screen
work as well. That has been tried with GNOME in virtual machines only. `sudo /usr/share/rustdesk/rustdesk-screen test` says in a few
seconds whether it works with your graphics card. With an NVIDIA card, `nvidia_drm.modeset=1` is needed.

## Windows

64-bit Windows 10 version 1607 or later, or Windows 11. Run `rustdesk-setup.exe` or the MSI as an administrator, then set the password in
the window of the program.

- The original RustDesk has to be uninstalled first. The two do not install over each other.
- `rustdesk-setup.exe --silent-install` asks nothing and returns 0 for success, 3010 if Windows has to be restarted to finish, and
  another number for a failure. It never restarts Windows itself.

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
3. Connect from another computer, now with the port in the address, as in `203.0.113.7:4443`.

Until somebody has logged in that way, the former port stays open too. So you can change the port from afar, and a firewall that you forgot
does not lock you out. After that login, the former port closes. `rustdesk --port` alone shows how it stands.

## Connect

Type the address of the host in the viewer, for example `203.0.113.7`, `2001:db8::7` or `home.example.org`, with `:PORT` behind it if your
router uses another port. An IPv6 address with a port needs brackets, as in `[2001:db8::7]:PORT`, and one that begins with `fe80` the
network behind it, as in `fe80::7%eth0`. Then type the password.

`rustdesk --connect ADDRESS` does the same from a command line. `--file-transfer`, `--terminal`, `--view-camera` and `--port-forward` open the
other kinds of session.

## Wake it from afar

A computer that sleeps, or is switched off but still on the mains, can be woken through its network. The packet for that has to start in the
same network, so another of your computers that is awake there sends it: a small server, for example, or a phone that you control.

1. Connect to the computer once while it is awake. The viewer remembers its network cards.
2. Later, choose "Wake up" in its menu, and the computer that sends the packet. The next time one click is enough. At home, "This computer"
   does it.

The computer has to be ready for it. "Port" on the page "Security" of its settings says whether its network card is allowed to wake it,
if the system tells that.

- *BIOS or UEFI:* switch on "Wake on LAN", "Power on by PCI-E" or something like that, and switch off "ErP" or "Deep Sleep".
- *Linux:* `sudo ethtool eth0 | grep Wake-on` should say `g`. `sudo ethtool -s eth0 wol g` switches it on until the next start. For good, with
  NetworkManager: `sudo nmcli connection modify NAME 802-3-ethernet.wake-on-lan magic`.
- *Windows:* in the device manager, in the properties of the network card: "Wake on Magic Packet" under "Advanced", and "Allow this device to
  wake the computer" under "Power Management". After a shutdown it often works only without "Fast Startup".
- Use a cable. Few cards wake a computer through Wi-Fi.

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
After a power cut, `apt` may ask for `sudo dpkg --configure -a` first.

**From 1.4.7-hardened.6 or older.** These versions end everything in their own terminal when they are updated. `apt` notices that and starts
the update once more outside of it; `sudo journalctl -u rustdesk-update` shows what it has said. `dpkg -i`, or `apt` on a system without
`apt-utils`, would die halfway, and nobody could connect until a restart. After such an attempt, or to avoid it, with the full path of the file:

```sh
sudo systemd-run --collect --unit=rustdesk-update sh -c 'dpkg --configure -a; apt-get install --yes /home/me/rustdesk-1.4.7-hardened.7.deb'
```

The passwords go with the update. In these versions, each account had one of its own, which opened only the desktop of this account. They go
on like that: at the desktop of an account, connect with its password. Set a new one as soon as you can:

```sh
sudo rustdesk --password
```

It opens the whole computer, with the login screen and also when no desktop runs, and ends the former ones. All programs of an account can read the old value in its
settings, and only a new password makes that useless.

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
