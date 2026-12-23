# Status

What this program is today: what works and how that is known, what is open, and which risks are accepted.
What it must be stands in [`requirements.html`](requirements.html). Git keeps the history.

Four words say how something is known, from weak to strong:

- **read**: somebody followed the code, and somebody else tried to break the reasoning
- **compiled**: it builds for the system named
- **tested**: an automatic test of the real code passes
- **used**: somebody did it in the finished program

When you change something, change its sentence here. No dates, commits, names of runs or stories: a point that is done
becomes a sentence under "works" or disappears.

## Current verdict

`1.4.7-hardened.7` is being prepared for Linux, Windows and Android. On all three, the program installs and works in both roles, on virtual
computers and in an emulator. Nobody has used it on real devices yet. macOS and iOS are no part of this release.

| System | Being controlled | As viewer | What exists |
| --- | --- | --- | --- |
| Linux, x86_64, Xorg | used | used | A Debian package. Two builds from the same source are equal. |
| Linux, Wayland | used with GNOME 46 to 50 and Plasma 6.6 | used with Plasma 6.6, read with GNOME | In the same package. Never tried with a real graphics card. See "Linux". |
| Windows 11, x86_64 | used | used | A setup program and an MSI, without a signature. Two builds from the same source are equal. The third file, the viewer without installation, has been used on Windows 11 in an ordinary account, from Downloads and from a stick. |
| Windows 10 22H2, x86_64 | used | used, with a Linux host | The same files. |
| Android, arm64 | used in emulators with Android 11, 14 and 16; the arm64 code itself on 11 and 14, translated | the same, arm64 on 14 | An app with a test signature. Two builds from the same source are equal. Not yet on a real phone. |
| macOS | read | read | The source is kept in step. No computer to build it on. |
| iOS | not offered | read | As macOS. |

The next steps are, in this order: the finished packages of one commit once more on every system; real devices; the open points marked **first**
below; the lost functions that have been decided; then everything else.

## What has been used

Two Debian 12 computers with Xfce, with the installed package, over a network that can be cut:

- first start, setting the password, connecting, a wrong password, typing, clicking, playing a video
- text in both directions, a picture from the remote computer, files and folders with odd names in both directions by copy
  and paste, a folder of 10,000 files, and pasting again after the remote service was killed
- the file manager in both directions with FAT, exFAT and NTFS drives, a folder with spaces, a system folder without
  permission, a full drive, an unreadable file, 20,000 files, a stick that was pulled out and put back, overwriting and
  skipping
- the network lost and back, the remote computer restarted, logged out, its login screen, and logging in over the
  connection
- the terminal with `sudo`, IPv6 tools, an update of RustDesk inside of it with `apt`, a program that prints without end and
  Ctrl+C, fast typing, and Korean with its input method
- a folder of 20,000 files opened over 800 kbit/s, a home folder with odd names sent to an SMB drive and to a FAT stick
- a photo of 42 MB pasted right after it was copied, and Esc while a larger one was on its way
- the installed service: a fresh installation, updates over the running one and inside the RustDesk terminal, a restart, login and
  logout, another user, a text console and back, a killed and a stopped server process, a crash of the service, a password that is
  changed or removed during a session, and damaged, empty and missing settings
- copies of 4,000 small files and a large one in both directions at once: with 50 seconds without a network, a closed window, a killed
  viewer and a killed server process in the middle; a file that is edited and a copy that is cancelled meanwhile; a stick that fills up
- a video while every processor of the remote computer is busy: 0.2 seconds behind, 0.7 at worst
- 20,000 files by copy and paste in 16 seconds, and a copied folder in which some things cannot be read: the rest arrives, and the
  viewer names what stayed behind
- typing with US, German, Hebrew and Russian layouts on either side, with AltGr, dead keys, the lock keys, held modifiers and
  shortcuts, in all three keyboard modes, and Ctrl+C in the terminal with each layout
- the viewer's own pointer on the remote screen
- five wrong passwords, the pause after them, and a viewer that knows the password during that pause
- a second and a third monitor, plugged in and out
- connecting by an IPv4 address, an IPv6 address with and without a port, and a name with addresses of both kinds, also with a viewer
  without IPv6 and with a remote computer whose system has none; two tabs, one of each kind, and files over IPv6
- 20 connections a second to the public port during an update from this version on, a killed service, a killed server process and a
  restart of the service: none was refused
- the chat in both directions with long, Hebrew and multi-line messages, copying out of it, and the restart from the viewer
- the update from the published `hardened.1` and `.5`, also in the RustDesk terminal: the connection was back after 5 to 10 seconds, and the
  former passwords went on opening the desktop of their accounts. With the power cut at a dozen points of it, also while `hardened.5` had deleted its own
  service, the old or the new version ran after the boot, and one command finished the update.

A Windows 11 and a Debian 12 computer, each controlling the other:

- picture, pointer and typing in both directions; the terminal, with an ordinary PowerShell of the user
- copy and paste in both directions: 5,000 small files with a large one, names that Windows does not allow, pictures of 60 and 96 MB,
  formatted text, 1.5 million lines, files from a search, and what was copied at the viewer before the connection
- a restart, the login screen, logging in over the connection, the lock screen, another user, Ctrl+Alt+Del, and the question for
  administrator rights, answered from the other computer
- a server process that was killed while new connections came every 50 ms: none was refused
- the sound and the camera of the Windows computer, seen and heard from Linux; a voice call in both directions
- the file manager from Windows to Linux over a line of 10 Mbit/s: 200 MB, 5,000 small files, two downloads of which one was cancelled, and the
  cable out for ten seconds; a tunnel with 300 MB
- the file manager in both directions with either one as the viewer, 40 ms apart: 3,000 small files in four to eight seconds, 186 MB in many
  sizes, sticks with FAT32 and exFAT, a drive of 3 MB/s with other folders opened meanwhile, a transfer that was cancelled, a window that was
  closed and opened again, and the cable out for 20 seconds
- the power of the Windows computer cut in the middle of an upload, nine times on NTFS, exFAT and FAT32, once with minutes at the login screen
  after it, and that of the viewer's computer in the middle of a download: the transfer went on by itself, and all 3,000 files arrived whole
- the file manager and the terminal of Windows with ordinary and with administrator rights: files and folders below `Program Files`, one with a
  path of 382 characters, created, renamed and deleted, an installer started in the terminal, and the files three seconds after a restart. A
  standard user gets ordinary rights and reads why. Nothing of a session runs on after it.
- folders with empty ones inside, in both directions, and paths above 259 characters by copy and paste
- a session that somebody at the computer has ended, and "Reconnect"
- privacy mode while the user logs off and another one logs on, with Ctrl+P typed by the viewer and pressed at the computer
- a recording of two monitors one after the other, one of them with another resolution in between: one file for each size of the picture
- a second monitor that was plugged in, chosen, given another resolution and unplugged while it was on view
- a viewer that comes back by itself after 77 seconds without a network
- a connection manager that was killed or hung: files copied before can still be pasted, and newer text stays
- setting the password: in the window that asks for administrator rights, with these rights refused, with a weak password, and as a standard
  user who enters the name of an administrator
- a standard user who tries to read the settings, to replace files of the program, to stop or change the service, to end its processes, to set
  the password, to take the port and to pretend to be the service: all refused
- the setup program by double click and without questions, updates from one build of this version to the next, also in the RustDesk
  terminal, and removing it. During an update the computer cannot be reached for 5 to 25 seconds.
- the update from the published `hardened.1`, installed by its setup program or its MSI, and from the MSI of `hardened.5`, with the new setup
  program: by hand, without questions, and in the RustDesk terminal of the former release while its server process hung. The password, the
  options, the choice about Remote Desktop and the port stayed. Nobody could connect for 5 to 10 seconds.
- the same update from afar with the viewers of `hardened.1` and `.5`: setup opened by a double click in the remote window, the question for
  administrator rights and that of setup answered there. The old viewer came back by itself and showed that RustDesk was updated.
- the same update with the power cut while no release was installed, in the middle of the installation, and right after it: after the boot the
  new release ran, also on a computer with one processor
- the same update with a damaged package, a password that could not be read, a server process that ended again and again, and a port that was
  still reserved: the former release came back by itself, after 5 seconds to 6 minutes, and setup worked when it was started again
- the same update while another program was being installed, with the firewall service off, with the service stopped, and without a password
- an ordinary user who starts a repair of the package to bring in a password of his own: Windows refuses, and nothing changes
- an older setup program over a newer release: it refuses and changes nothing
- a local user who opens the pipes of the service from eight threads, 43 million times in 20 minutes: the service and its server process went on,
  and a viewer could connect. The log says how many visitors it left out, and keeps what was written before.
- a package that Windows Installer takes for older than the installed files: it reports success and removes the program. Setup notices that and
  installs once more.
- an update of the MSI, good or failing, while another program has the service open, as the window "Services" does: the service stays, and after a
  failure the version before runs again with all its files and its firewall rule. Before, Windows deleted the service then, and nobody could
  connect any more.

What was found there and is still wrong:

- While a text console is in front on the remote computer, its picture is black, without a word.
- On a computer with 1 GB of memory and no swap, the system ended the viewer twice in ordinary use, at 510 and 570 MB.

Corrected since, and not used again yet: the list of suggestions covered the Connect button; a window ended for good when the remote
computer came back with fewer monitors; after a restart from the viewer one had to connect again by hand.

On Linux, viewer and host no longer grow with every session. In six sessions in a row between two desktops, each with 60,000 files copied in
both directions, the viewer stayed between 200 and 255 MB and the host below 100. A hidden session window keeps its last picture. (used)

An earlier build of this year ran longer in test computers, with Linux on both sides:

- Four hours of picture and four hours of input with a healthy network, and the same with jitter and little bandwidth: the
  picture was never older than 0.35 seconds while the network was healthy.
- The visible answer to a key took at most 0.2 seconds, and at most 1 second right after random loss, bursts of loss, jitter or
  32 kbit/s. No input was lost or came in another order.

## Getting in

**Works.** One TCP port, on all IPv4 and IPv6 addresses: 21118, or the one that an administrator has chosen. No server of anybody else is involved. The only way in is the
password, proved with CPace before anything else is read; everything after it is encrypted and authenticated in both
directions.

- Without a password, or with one that cannot be read, nothing listens. (tested)
- Strangers cannot keep the owner out. There are about 8,000 places for connections that have not proved the password,
  in three groups, and in the crowded ones the oldest connection of the source that takes the most gives way. A
  connection costs a socket and a few kilobytes until it has said something. A test floods the real listener from 5,000
  addresses while the owner logs in. (tested on Linux)
- Guessing: five wrong passwords are free, then there is a pause of 30 seconds after each one. Only for whoever has tried
  more than twenty it grows, up to ten minutes, with the number of guessers. That is some 2,900 guesses a day from one
  address and 720,000 from 5,000 addresses. An IPv6 network of the size /48 counts as one address, and
  so does the rest of a whole provider when 200 of its networks guess. A household (/56) keeps two guesses a day when its
  neighbours use up all others. A viewer that has proved the password once has a ticket: it comes first in
  line, and the wrong passwords of others at its address do not count against it. The ticket opens nothing, and it ends with the
  password. It crosses the network in the clear. Whoever has seen it can use up its guesses, and the viewer counts for its address
  then. A flood with it does not keep the owner out: a ticket goes ahead of the others 16 times at once and then once in 64 turns,
  and otherwise its connections wait like those without one. (tested)
- A new password that strangers try first is refused, with the reason and an offer of a random one: common words with a
  year or a few digits, rows of keys, the name of the computer or its user (`src/password_rules.rs`). Nothing but the
  dialog, `--password` and `--password-stdin` applies this, so a weak password in use keeps working. The desktop
  recommends another one if it is among some 6,800 common ones. (tested)
- A settings file that is empty, cut off, damaged or gone, or a new ID of the computer, does not lose the password. The last
  one that was set lies in a second file beside the settings and repairs them at the next start. A former password never
  comes back that way, and a change that fails leaves both files as they were. (tested on Linux; not with a full disk or a
  power cut)
- An update on Linux from `hardened.6` or older keeps the passwords. All programs of an account could read its password there, so it goes on opening
  only the desktop of this account, until a different one is set. Without a desktop, and mostly at the login screen, nobody is served until then. The
  exceptions: the login screen with GDM or SDDM on Wayland takes the password that `hardened.1` had copied to root (read), and settings that came
  from the official RustDesk had been copied to all accounts (read). The window, the log and the update say what to do. The same password is
  refused, but not the one of another account, which the guide says. After a different one, the server process of each account removes the former one
  from the settings of the account. A container that uses the same folder keeps its own if it has another `/etc/machine-id`. It is the same if the old
  version was removed before the new one was installed. (used with the published `hardened.1` and `.5` on Debian 12 with LightDM, two accounts and a
  container; the update also on Ubuntu 24.04 with GDM and GNOME on Wayland) A crash or an error in the middle of the change leaves either the former or
  the new password, never one that counts as both, and logins do not wait while an account removes its own. (tested)
- After `apt purge` of `hardened.1` to `.6`, the former password stays in the settings of the accounts, where it opens nothing. Nobody notices if the
  owner then sets the same one. The guide says that he should not.
- If the server process of a desktop on Linux fails three times in a row, hangs twice, or the service itself crashes three times, the next server runs
  without this desktop, as the same user and with the same password: the terminal and the files work, the picture does not, and the viewer says so.
  When nobody has been connected for ten minutes and no terminal is open, not even one without its viewer, the desktop is tried again. Each failure
  doubles this time, up to a day, until the desktop has worked for five minutes or another session comes to the screen: nobody can connect for some
  seconds while a server ends at the desktop, and for a minute while one hangs there. (used on Debian 12 and, at the login screen of GDM on Wayland,
  on Ubuntu 24.04, both also with the password of `hardened.5`)
- An update on Linux that does not serve gives its place back to the version before it. Before the new service opens anything for others, it logs
  in to a server process of its own with the stored password. If that has not worked after five minutes, because the program ends, hangs, refuses the
  password, does not find it or cannot open its port, the former version comes back with its settings. So it does if a power cut has left
  half of the new files. Once the login has worked, nothing leads back, whatever crashes later. No other account can reach the
  service before, so none can cause a way back, except by taking all memory or processor time for five minutes. The start page, a message in the
  viewer and the log say what happened. (used on Debian 12 with ten kinds of faulty versions, from `hardened.1`, `.5` and `.7`, with the power cut
  at many points of the update and of the way back, a full disk, 3 % of one processor, and two updates in a row; from `.5` and `.7` also on Ubuntu 24.04, from `.7` on 26.04)
- An update on Windows that does not serve gives its place back as well. The new version logs in to a server process of its own with the stored
  password before the service starts. Nobody else reaches that server: it opens no pipe, and gets its connections only from the program that
  tries it. Then Windows Installer looks for 15 seconds, while the computer can be reached already, whether the service stays. If either fails,
  the version before comes back with its settings, and the start page and the first viewer say so. Before anything is changed, the version
  before leaves a task with Windows, for the system and the administrators only, which undoes an interrupted update at the next start: for about a
  second, some new files are full of zeros on the disk, and then nothing of RustDesk starts at all. (used on Windows 11, from one build of this
  version to the next, with the MSI: a program that crashes at once, a lost password, a service that crashes at every start or after ten seconds, a
  server that ends at every start, a program that takes the port or holds the files, settings in use; with the power cut from the beginning to two
  seconds after the end, also with a bad version installed by setup. Hibernation is only tested, and Windows 10 was not tried)
- On Windows, a program that has files of RustDesk open and that Windows cannot end delays an update for five minutes at most. After that, the
  update is refused and names the program. Windows stops the service before that, so it is started again for the time of the waiting. (used: a
  file held for 70 seconds and one held for longer than the five minutes, each time with five seconds in which nobody could connect)
- The old version ends everything in its RustDesk terminal when it is updated. If `apt` runs there, the new package starts the
  same command once more outside of it before anything has changed. `dpkg -i` cannot do that, nor can `apt` without `apt-utils`:
  then nobody can connect until a restart. The viewer says so in every terminal that it opens on such a computer. (used on
  Debian 12 with `apt`; the line in the viewer only tested)
- An administrator chooses another port with `--port` or on the page "Security" of the settings; polkit asks for his password
  and names the port. It is opened first and stored then, so a port that another program has changes nothing. It takes a second,
  no restart, and sessions go on. The former port stays open too, by the same rules, until somebody has proved the password on
  the new one from the internet, also over a restart: a firewall that blocks the new port locks nobody out. A login from the same
  network, a VPN or a container does not count, and a host with IPv4 and IPv6 waits for one over each of them, because a router
  can let in only one. The window and `--port` say so, and the same number once more closes the former one. There is no time limit, because an owner who comes back after a week would
  stand before a closed door. The number lies beside the password in both files of the settings, so damage does not bring
  21118 back. (used between two Debian computers with the finished package: over IPv4 and IPv6, with a packet filter that dropped the
  new port, over a restart of the service and of the computer, with damaged settings, a taken port, open sessions, updates with
  a chosen port, and an older release and back; the same on Windows with `--port`, with its firewall, a taken port, a blocked one and a
  restart, but not in the window; on macOS it is a type check or less)
- A sleeping computer can be woken: another computer of the owner in the same network sends the packet for him, after it has
  checked its password, or the viewer does it itself at home. Computers name their network cards after each login, in the background, and
  the viewer remembers eight at most. The helper opens no session and no window. All that the viewer chooses is which cards the packet
  names, never where it goes. Nothing new listens. (used between three Debian computers: in the same network, and from another one through a
  helper that was the router, with its password and later with one click, each time in 6 seconds; also with a helper of an older version,
  with one that did not wake, and with one that had two ports open. The test played the network card, because the cards of QEMU do not wake
  a computer. No real card, no phone; on Windows and macOS it is a type check or less)
- The viewer takes an IPv4 or IPv6 address or a host name, each with or without a port. A name with addresses of both
  families is tried in turns, ten of them at most, so a network without IPv6 costs a quarter of a second. Looking up a
  name counts against the 18 seconds of a connection and ends with the session. A saved computer is found again however its
  address is written. (tested without a real name server)
- For a network that only lets a proxy out, the user can choose one, SOCKS5 or HTTP CONNECT, for all connections of the viewer: the first one, the
  search after an outage, tunnels and waking. None is taken from the system. If it cannot be used, there is no connection, and the message names it and the
  reason. Its answer is read byte by byte, 8 KiB at most and within the 18 seconds, so what comes behind it reaches the session whole. It looks names up
  itself. A packet that wakes a computer stays in the own network then. (tested with proxies that cut off, change or never end their answer, and with a tunnel over two outages; never with a real proxy of a company)
- A login that the proxy refuses is sent once, whatever the program has open: every session, search, tunnel and the wait for a computer that wakes ends
  with the sentence that names the proxy, and asks again only after a click or new settings. A few wrong ones would lock the account of the user at his
  company. One place in the program says when the next login may go out. SOCKS5: after the answer to the one before, or after ten seconds of silence. HTTP:
  after the answer, or after three seconds of silence, because such a proxy answers only when it has found the computer. If it has accepted one that was sent
  within the last minute, two may be without an answer. Within two seconds after a right login the connections of windows and tunnels go out at once, also if the
  password is changed in these two seconds; a search never does that. Somebody listens for each answer for up to a minute, also when the connection has been given up, so a proxy that waits nine seconds before
  it refuses gets one login with SOCKS5 and four at most with HTTP. A program that runs twice sends it twice. (tested; used with squid, which got one, two and four wrong logins
  when it refused after 2, 5 and 10 seconds, from a window that had lost its computer for over a minute) The login is a user name and a password
  (`Basic`, RFC 1929), unencrypted. NTLM and Kerberos do not work, and the message says so.
- Through an HTTP proxy that is silent about a computer that is away, its return is noticed up to three seconds and a pause later than R-F5 says. (tested:
  within five seconds)
- The choice of the proxy is in a file of its own, which every connection reads. Without the file, connections are direct. If it cannot be read, that is tried
  again for a second, and then the choice counts that this window has read before. A window that has read none connects to nothing until there is a new
  choice. (tested)
- A computer counts as awake when RustDesk answers there. A connection alone is no sign: `ssh -D` reports one before it has tried. The question ends before
  the proof of a password, so the host counts no attempt. (tested)
- A false computer learns no more from a forgotten window than a stranger from a host: some 2,900 guesses a day, and some
  5,800 if it sits on the line and lets the right computer answer now and then. A window has a store of 20 proofs of the
  password that may lead to nothing, and gets one more every 30 seconds. A right proof gives back only itself, and fills the
  store every ten minutes at most. On a train, where the network often goes away in the middle of the exchange, it does not
  stand still, and the hundred connections of a tunnel wait for each other for up to three seconds. On a line with a round trip
  of more than half a second, or when a bad line has emptied the store, the last of them try again a little later. (tested, but not
  such a line)
- The viewer says in plain words why a connection failed and how long to wait, and tries again by itself when the reason
  was the network.
- A changed password ends every session of the former one, tunnels included. Its terminals stop after ten minutes. (tested
  on Linux with the session loop, not with an installed service)

**Open.**

- An update on Linux that has let its owner log in once stays, also if it fails with the first picture or expects another value for the same
  password. Without systemd there is no way back at all. On Windows only the setup program has one, for `hardened.1` to `.6`, and on macOS
  there is none.
- When `hardened.1` or `.5` has come back, it cannot say so itself. The log does, and a line that a new viewer puts into each terminal (compiled). Do not run `apt autoremove` then: it
  removes libraries that only the old version needs.
- On macOS, any local account can occupy two sockets of the service (`run_service_ipc` in `src/ipc.rs`) and so delay a
  change of the password. The account has to be checked before a place is taken, as on Linux.
- If the disk is full when the second copy of a new password is written, there is none until the next start.
- Somebody who has seen the ticket of a viewer and floods from the same address, behind the same router for example, can still
  keep it waiting.
- Two computers with the same password can be exchanged by somebody on the line: the viewer proves the password to the
  other one and cannot notice it. Each needs a password of its own.
- A new viewer, or any after a change of the password, shares the pause with somebody who guesses from the same address.
- No installed service has met a flood of thousands of strangers. The test (`src/direct_service/flood_tests.rs`) floods the
  listener inside of one test process and does not show the limits of a service: its descriptors (`LimitNOFILE`,
  `resource_limits.rs`) and `net.core.somaxconn`, which cuts the queue of 4,096.
- The counts of wrong passwords (`GUESSES`) end with the server process, and each address gets its five free ones again. On
  Linux a program of the desktop's user can end that process as often as it likes, and so guess from the same computer much
  faster than the limit allows. The service has to keep the counts, for example in memory that it shares with each process.
- The system's resolver may use UDP to look up a host name.
- Nobody can tell whether a computer has heard the packet that wakes it, and the settings of its BIOS cannot be read. A viewer
  finds a woken computer only at its saved address or name.
- An open session finds its host again by the address that it was opened with. If the port has changed and somebody has logged in
  on the new one, a session of the old address does not come back after its next outage.
- On Linux, a window that was open during an update cannot change the port any more and does not name it. It says so.
- On macOS only `sudo rustdesk --port` changes the port, and it cannot say whether the port is open. On Android the port is fixed.
- If the system has no IPv6 yet when the port is opened, the port serves IPv4 only, and is opened again for both within a
  minute after IPv6 has come. Not so with an installed service on Windows, where the server process would have to end.

## Sessions

**Works.** The type that a session states at its login fixes what it may do: control, files, camera, terminal or tunnel. A
session of one type cannot use the functions of another. Clipboard, input, privacy mode and the restart belong to remote
control only. (tested on Linux; read elsewhere)

- Sixteen sessions at a time, four of them kept for remote control. Tunnels count separately, 256 connections.
- A session outlives its connection. After an outage the viewer opens a new one, and everything goes on where it was: files,
  the clipboard, a terminal, a tunnel, a call, privacy mode. The host waits 30 seconds for remote control and cameras, and 5
  minutes for the others. After that the viewer logs in again by itself for remote control, cameras and terminals. A window
  with files says that the connection is lost and continues its transfers after the next login. The connections in a tunnel
  end. (tested: the state of both sides in every order of a few messages, losses, delays, repetitions and takeovers; the
  transport over real sockets; 57 MB through a tunnel over two outages of 10 seconds; a terminal over 280 seconds. Not yet
  tried between two computers, and an older viewer or host was only read.)
- Until the first picture and the first answered key after an outage, in 20 runs each with real code on both sides but a
  modelled network and without a screen:

  | Round trip | Median, picture / key | Longest, picture / key |
  | --- | --- | --- |
  | 20 ms | 0.4 / 0.5 s | 0.6 / 0.6 s |
  | 100 ms | 0.7 / 0.8 s | 0.9 / 1.0 s |
  | 300 ms | 1.5 / 1.8 s | 1.7 / 2.1 s |
  | 600 ms | 2.7 / 3.4 s | 2.9 / 3.5 s |

  This is for outages of 5 to 60 seconds. After 300 seconds at 100 ms it was up to 1.8 seconds.
- What a healthy tunnel pays for this at 100 MB per second: one byte per frame, a report of some 80 bytes for each 64 KB, and
  2 to 11 percent more processor time than the encryption already needs (three comparisons on a busy computer).
- For the case that the network goes, all sessions of a program together keep up to 125 MB, on a phone 25 MB, and as much again
  while it is being sent. At that bound files and tunnels wait. Answers cannot wait: a session may exceed it by two of them, of
  32 MB each at most. What arrives in a tunnel and is not taken there is as much as the other side keeps. Somebody with the
  password and a program of his own can make it 10 MB for each of 256 tunnels.
- When nothing has come from the host for 3 seconds, the window says since when, and that keys and clicks are not sent. The
  host lets go of a silent viewer's keys after 3 to 4 seconds and carries out nothing that was typed before or during the
  silence. A key that repeats is let go after 1 to 2 seconds already, and the viewer's next repetition presses it again. Only
  the key that was pressed last repeats: an older one, such as W while Space is held too, stays up until it is pressed again.
  (tested on Linux with the parts, not in the finished program)
- When the sound server hangs, a session has no sound but begins, ends and reconnects as usual. (tested)
- When the sound device of either computer goes away or another one takes its place, the sound goes on there within a few
  seconds. (compiled; the rule is tested)
- While nobody is logged in there is no connection manager, and a session goes on without one. It learns the rest when somebody
  has logged in. (used on Windows: a login after two minutes at the login screen, then a paste of what was copied before connecting)
- If the connection manager does not start or is lost, control, camera, terminal and tunnels go on without it, and a running call ends.
  The viewer is told once, and the server tries again after half a minute, or after a second if the manager had worked for longer.
  Meanwhile there are no chat, no calls and, on Windows, no clipboard from there and no pasting of files into it, and somebody at the
  computer sees the number of connections only at the tray icon and can end none. A file transfer needs the manager, which reads and
  writes with the rights of the user, and ends. (tested)
- A manager is reached when it has answered the login of a session. One that has answered nobody for 45 seconds is ended, also under other
  sessions, and the next one gets twice as long, up to 12 minutes, so that a slow computer does not lose it each time. (tested; used on
  Windows with a manager that could not be reached) A file transfer waits that long and then ends, and the viewer connects again. A
  manager that hangs later is noticed by the next session; until then only the viewer can end a running call.
- After another manager has taken the place of a lost one, files that the viewer had copied can still be pasted into Windows, unless
  something else was copied since. (tested) What somebody copies in Windows itself just while there is none, they replace.
- The connection manager stays with a server that answers late, as on a computer that swaps, and ends only after ten missing answers in a
  row or when the server has ended. A running call and file transfers would end with it. (tested; the end of the server on Windows only
  compiled)
- A request for a display that has just been unplugged waits for it and does not end the session.
- When the main monitor is unplugged or switched off, the next session begins with the one that is left. With a host up to `hardened.6`,
  which goes on naming the former one, the viewer asks for the first. (tested on Linux with displays that do not exist; not with real
  monitors)
- While nobody is connected, the server process waits for events and does not look for them: a session, a new password or another port
  counts at once, and it looks once a minute all the same, also while no password is set. With a password but without an open port it goes on
  looking. On Windows and macOS it still looks once a second: the service of Windows counts that as a sign of life, and macOS does not tell of
  every change. The Linux service looks at the desktop twice a second. It starts one process each time while the desktop is on the screen, and
  some more without one or with xrdp. With Debian 12 and Xfce all processes together wake up ten times a second instead of 340. (used there:
  after 25 minutes of rest, a restart of logind, another address, a clock that jumped by days, and sleep, the next session began within 0.7
  seconds; elsewhere tested or compiled)
- A failed clean-up after a session, such as a resolution that cannot be restored, refuses nobody. It is logged and tried
  again.
- The window that shows the incoming sessions opens in the taskbar. It covers nothing and does not take the keyboard. A message
  or a call brings it to the front. Desktops of Linux may give it the keyboard with that, so there a message only marks its icon.
  In either case nothing in it takes keys until its owner clicks into it or comes back to it, and a line in it says so: what he types
  into another program, perhaps a password, never goes to the viewer. (tested; used with Plasma 6.6 and GNOME 50 on Wayland and with Xfce)
- While the network is away, the viewer tries to connect twice in a second, and more and more seldom after a minute, down to
  every 15 seconds after half an hour. (read) All connections of a tunnel together make three mistakes if the password was
  changed, or some more if a round trip takes longer than half a second. (three: tested) So do all programs that use a tunnel at
  once, also from several windows; within 30 seconds of a right proof, each of those that connect at the same moment makes the first
  mistake for itself. (tested) Two computers behind one router make three each, and the host lets their address wait 30 seconds
  after the fifth. (read)
- A refusal cannot be proved, so a session whose password was right believes only the third one, some 4 seconds after the first. One
  or two that somebody forges on the way, or a forged pause, end nothing. (used) If he stays longer, the window asks for the password.
  A right proof clears the refusals before it, and after 20 minutes they are forgotten. (tested)
- A program at either end of a tunnel gets a reset if its connection was cut, and the regular end only when the other end has said that
  this was all. (tested) With hardened.6 or older on the other side it cannot tell.
- Everything that a logged-in owner can do is switched on and cannot be switched off by a program on the computer.

**Open.**

- A viewer that was restarted does not take over its dead sessions. They stay for 30 seconds, or 5 minutes for files and
  terminals. The one that has been silent for the longest time ends sooner if a new session needs its place.
- With a round trip of 600 ms the limit of 2.5 seconds after an outage is not kept. The first picture needs four round trips
  (one to connect, two for the password, one for the question whether the session goes on), the first answered key five, and
  up to half a second passes before the next attempt. So the limit holds up to 500 ms for the picture and 400 ms for the keys
  (calculated; it fits all measured times). The question could travel with the proof of the password, but then it would have
  to be asked before the host has proved anything, and several attempts at once would each ask.
- A tunnel whose viewer is gone for good keeps its place for up to 20 minutes, and gives way to another one only after its
  connection has broken.
- What waits for a new connection stays readable in the memory of the program for up to 5 minutes.
- For ten minutes after a change of the password, 100 terminals of the former one can keep a new terminal out.

## Picture

The rule is R-F5: the picture is never behind for longer than a fixed time, whatever the network did.

**Works.** At most one frame per display waits at each stage, and an obsolete one is dropped. After a stall the viewer asks for
a fresh start. A path that froze the picture for good while input still worked is corrected: it needed a slow viewer without
texture rendering and a second viewer that joined. (tested; not yet seen on a phone)

- As many frames are under way as the way to the viewer holds without a queue, up to eight for each display, and displays do not
  wait for each other. So a viewer that is 80 ms away gets the full frame rate; one frame in each round trip would be 12 in a
  second for all displays together. On a slow line the pictures get smaller instead of older. (tested on a simulated line and with
  the host's real loop over a delayed connection, not yet used)
- After an outage the picture is fresh within 2.5 seconds because the session goes on with a new connection. TCP alone would take
  longer to notice that the network is back.
- If the old connection speaks again after an outage, it first delivers what has waited in it. So the viewer asks something on it and
  goes on looking for a new one until the answer comes, behind all that. The faster one wins, and until then the window says that the
  computer does not answer. Files, a terminal and a tunnel stay with the old connection if that speaks first. (tested with real code
  on both sides and a modelled network, not yet used) A line that falls silent for more than three seconds again and again moves the
  session each time, for the price of a key frame.
- Beside a paste the pictures get up to a third of the line. (used: up to 25 a second at 4 Mbit/s, and a letter that is typed is there
  after 0.4 seconds) The quality falls only if pictures have to wait and use a real part of the line, and then comes back to what it was
  before the paste. If one of two viewers pastes, the rate for both follows what his line takes. (used)
- When the network has room again, the quality is back within ten seconds, also if somebody only reads or types, and as far as the line
  is known to carry it. A new viewer does not begin with the quality that a dead one has left. (used)
- The pieces of a paste are as large as the line carries in a twelfth of a second, between 8 and 64 KiB. So at 1 Mbit/s a letter that is
  typed beside a paste and a film is there after 0.3 seconds mostly and 0.4 at most, and the paste gets nearly half of the line.
  At 4 Mbit/s a film has 24 of 27 pictures a second beside it. (used) With a peer up to 1.4.7-hardened.6 the pieces have 64 KiB, and
  that letter takes 1 to 2 seconds. A delay that fluctuates, as over Wi-Fi, does not slow a paste down. (simulated)
- Files that go from the viewer to the host leave 15 to 17 pictures a second of a film at 4 Mbit/s, and 27 after it. The host does not
  take the answers behind them for a bad network. (used for a paste)
- The viewer decodes only the displays that its windows show.
- A viewer whose decoder or window is slower than the line gets no queue: it tells the host which pictures its decoder has taken, and
  the host lets no more wait there than it takes in a round trip. The decoder waits until the window has taken the last picture, so a
  slow computer decodes nothing that nobody would see. A hidden window is not waited for. (simulated, tested and used: with 15 % of
  a processor core 4 to 7 pictures a second, 0.3 to 0.5 s old, and with a whole one 30) A viewer up to
  hardened.6 does not tell this. It asks for fewer pictures when its decoder falls behind, and until then up to eight can wait there,
  as between two old programs.
- A second viewer that becomes slow no longer restarts the video of the others. The host sees how fast its decoder is and limits the
  rate at once, and the capture gives a slower viewer half an interval more. If one misses a picture all the same, the running encoder
  makes a key frame, at most one in a second for all. When what held it up is over, everybody has the whole rate after one to two
  seconds. (simulated with the real rate control: a pause, a change of display, a viewer that joins or leaves; tested)
- A decoder that hangs for ten seconds is replaced, three times at most; then the display says so. (tested)
- A display that is watched and gets no new picture is covered, with a line on it that says why and goes away with the next picture: no
  memory here or at the host, a screen that the host cannot read, a decoder that hangs, or for three seconds nobody knows why. An
  old picture that stands still would look alive, and a viewer cannot tell a capture that has failed from a screen that rests. So
  the capture of the host notes each answer, also "nothing has changed", and the session, which does not wait for it, tells the
  viewer about one that has only failed or not answered for three seconds. (used on Linux: covered 3 to 4 seconds after the X server
  hung or refused each capture, uncovered within a second after it worked again, and a screen that rested for 40 seconds stayed
  uncovered; what is typed and clicked under the cover arrives. Tested: a camera that gives no picture, and one whose picture never
  changes. Compiled only: Windows)
- A phone says why it shows no picture: its screen is off, and a click turns it on, or nobody has allowed the screen capture and Input
  Control is off. In the dark it takes no pictures, and waits without beginning the capture anew. (used from Linux with Android 16, where
  that takes 0.4 % of a processor core instead of 5.7 %, and the dark screen also with 11 and 14)
- The viewer asks for a missing picture again after 5, 10, 20, 40 and then every 60 seconds, but not if the fault is its own: no
  memory, no codec, a decoder that hangs. The host answers the question of a decoder with a key frame, and begins its capture anew
  only if that does not work, because others may watch it too. "Refresh" in the menu still begins it anew, and so does the third
  question if the first two bring no picture. (tested)
- Not covered: a host of version hardened.6 or older says this for few reasons or none, and begins its capture anew for each
  question. And if an encoder takes pictures and gives none, without an error, while the viewer has a picture, that looks like a
  screen that rests.
- What is copied, a large clip or the content of pasted files, goes in pieces of 64 KiB, and only as much of it is on the line as
  waits there for some 40 ms. Pictures and input go between the pieces. (simulated: at 10 Mbit/s a key waits 0.12 s at most, and
  the copy uses nine tenths of the line; used: a picture of 8 MB copied beside a video at 10 Mbit/s left 23 pictures a second, and
  the longest standstill was 0.16 s; a file of 1 GB pasted from Windows beside a video left 18 pictures a second, in the middle 0.13 s old at
  10 Mbit/s and 0.25 s at 4 Mbit/s) With an older version at the other end the content of a file still goes in one message of up to
  8 MiB, when Windows pastes it. A file transfer has a connection of its own.
- The pictures of all sessions and windows together take at most two fifths of the memory of the computer, and no more than is
  free; swap and a page file count. A 4K display needs up to 190 MiB, and 350 where Dart draws it. A display that finds no
  room, or whose resolution is too high, says so on itself, and the others go on. It appears by itself when so much is
  free as it needs, whoever gives it back, or when its resolution changes. (tested with the real decoders; used with four 4K displays:
  a computer with 1 GB shows one of them, and the way back to one display works each time)
- One click on "all displays" no longer ends the server of a small host, and with it all sessions. A capture begins only if there is
  memory for it, also for a picture that is nothing but noise. If not, the display goes without 4:4:4, then with VP8 instead of VP9,
  and only then its viewers read that there is not enough memory. It is tried again every five seconds. A 4K display takes 160 to
  220 MiB with VP8, which hosts up to 4 GB use, and 280 to 360 with VP9. (measured with the encoders, tested, and used: a host with
  3 GB shows four 4K displays, also full of tiny moving letters, and 300 MB stay free. In hardened.5 the system ended its server.)
- How many processor cores the video uses depends on the size of the picture and the computer. Being busy at the moment of
  connecting no longer slows down the whole session. (measured on a PC)
- What rests becomes as sharp as the quality setting allows, after 0.3 seconds. Only what is coarse goes again, in parts that the slowest
  viewer's line carries in a tenth of a second, and then the line is free for as long, so a letter does not wait behind a page. A page of
  small text takes 270 KB at 1080p and up to 740 KB at 4K for that. (measured with the encoders; used at 1 and 4 Mbit/s, also beside a paste:
  one second after the last letter a page of text has no visible difference from the original, and a film costs no more than before)
  Beside a film that needs most of the line or of the bitrate, a text becomes sharp when the film stops. (tested)
- An area of one color stays even within 3 levels when the picture changes, also in a coarse key frame. (tested with our own libvpx)
- After a huge picture the next ones are left out for a second at most, and a picture that is larger than the viewers take is replaced by a
  coarser one. (tested)
- The picture goes on when the remote screen gets another resolution or a phone is turned. (tested with the real encoder and
  decoder)
- A computer that needs more than a second to decode a picture still shows it, and after a slow period the frame rate is
  measured anew each second. (the measurement is tested, the rest read)
- Android keeps the newest screen content, so a new viewer or a slow one also gets it when the screen no longer changes.
  (read)
- With a version up to `hardened.6` at the other end there is a picture too, in both directions. An old host waits for a plain sign that
  a picture has arrived, and sends one frame per round trip. An old viewer returns a small question that is sent behind each
  picture, and gets as many as a new one. (tested for the messages of both sides)
  Everything that protects a viewer from a hostile host stays the same. (used with the published `hardened.1` and `.5` on Debian: as viewers
  of the new version with picture, typing, clipboard, files, terminal and camera, `.5` also with two displays and 944 MB of files.) What does
  not work comes from the old versions: as viewers they send no text of 2 MB or more, the file manager stays empty for a host with `.5`, and a
  host with `.1` breaks off remote control after the first picture.

**Open.**

- **First: a phone that stays with an old picture.** An owner's report, and one failed run of an old build, are not
  explained. The corrected path fits the report but is not proved to be its cause. A run on a phone with a second viewer
  that joins during changing content would decide it. One way into that state was seen in the emulator with Android 16 and is closed: its
  graphics driver kept a file open for each picture, so after 17 minutes of video the app had none left and the picture stood still for
  good. From Android 14 on the app gives no driver such a file any more. (used on 16; 14 never had it) Whether the driver of the owner's phone
  made that mistake is not known. The same is open for a Windows viewer that was said to fall ten
  seconds behind after losing the focus.
- **Next: a slow second viewer slows down the first.** All viewers get the same pictures, so the slowest decides the rate for
  all (`pacing_users` in `src/server/video_qos.rs`): with a decoder that manages 12 pictures a second, both get 10, and with one that
  manages two, both get one. It was so in hardened.5. Pictures in layers would let it skip some without a key frame.
- **Next: text that scrolls does not move smoothly yet, on any line.** The quality setting is the upper limit of the bitrate, however fast
  the line is (`MAX_BR_MULTIPLE` in `src/server/video_qos.rs`, `base_bitrate` in `libs/scrap/src/common/codec.rs`), and the encoder leaves
  out what does not fit. Of 60 steps of a wheel in two seconds, three lines each, the viewer gets at the usual quality with VP9 (measured
  with the encoder alone):
  - small text: 12 at 1280x800, 14 at 1080p, 23 at 4K. Before the tuning for screens it was 8, 7 and 5, and more blurred.
  - text of twice that size: 16, 19 and 11 instead of 13, 12 and 8. With small steps of 60 pixels 43, 53 and 52 instead of 12, 11 and 7.
  - VP8, which hosts up to 4 GB use, has no such tuning: 9, 4 and 3 for small text.
  - Idea: while the picture changes and `FramePacer` sees that the line is free, the bitrate may rise above the setting. It falls back when
    the load rises. The setting then says how good a picture on a slow line is.
- A host cannot send a display in a lower resolution than it has. That would be the next thing to save when the memory is short,
  before a display is refused (`Saves` in `src/server/video_service.rs`).
- On macOS a display stream that the system ends looks like a screen that does not change
  (`libs/scrap/src/quartz/capturer.rs`).
- Dart runs on the thread of the windows, so every slow call into Rust stops all of them. The worst are
  `session_take_latest_rgba` (copies 8 MB for each software frame; phones draw all frames this way),
  `session_set_connect_password` (waits for the former connection without a limit), and settings that are written with
  `fsync` (`main_set_peer_flutter_option_sync`, `session_add_sync`).
- When the way through the network becomes longer for good, the host takes half of the difference for congestion and keeps the frame
  rate lower than necessary (`RttCalculator` in `src/server/video_qos.rs`). The picture stays fresh. `FramePacer` measures the way
  itself and could tell it.
- No measurement of the time from capture to the visible picture exists for Windows, macOS, Android or iOS.
- Only VP8 and VP9 in software are used, on purpose: see "Left out on purpose".

## Keyboard and mouse

**Works on Linux** (tested, used): the session under the pointer has the keyboard, and only while its window has the
focus. What is typed into another window stays there. A click into a dialog over the picture does not take the keyboard
away. The bar at the top and the floating phone buttons count as parts of the picture: what is typed after a click there
reaches the other computer. While a menu of the bar is open, the keys are the menu's, wherever the pointer rests, and go
back to the session when it closes (tested, not yet used). Touch screens and viewers inside of a virtual machine work.
View-only sessions take no keys.

- Mode "map", the default, presses the same keys there: what appears depends on the layout of the remote computer. "Translate" and
  "legacy" send the characters, for computers with different layouts. In "map", the remote Caps Lock follows the viewer's.

**Open.**

- On Windows and macOS the same rule is written but only type-checked or read. If the new window reports first, keys that are
  held down are released on the wrong session.
- A modifier that is held while the pointer changes between two sessions has to be pressed again.
- In "legacy", dead keys and AltGr of a layout that the remote computer does not have give wrong characters, as in the original.
- Once, a test that created several input contexts at the same moment with Debian's `libxdo` ended with a double free. It was not
  explained and did not come back in later runs.
- On the MATE desktop the grab itself may cause a loop of leave and enter events, as reported upstream. A brake limits it to
  ten rounds per second. Not tried there.

## Clipboard

**Works** (tested on Linux; type-checked for Windows and Android; used on Linux for text, pictures and files):

- Text, formatted text, pictures, files and folders in both directions, and from password managers. What the viewer has
  copied before connecting can be pasted too.
- A controlled phone sends the text that was copied on it when the user of the viewer leaves the picture. Only then the phone
  looks at its clipboard, because Android shows it only to the app that has the focus. A person at the phone reads "RustDesk
  pasted from your clipboard" then. (used from Linux with Android 14 and 16 in an emulator: 0.2 seconds)
- When a session begins, the newest copy wins, whichever computer it is on. What was copied at the office can be pasted at home:
  text, pictures, files and folders. The viewer says so, with the age. A clip keeps its age on its way, so nothing old comes
  back after a reconnect or goes on to another computer, and in doubt the viewer keeps its own. This needs the same version on
  both sides. (used between Linux desktops with X11, with two sessions, with an interruption of 75 seconds during which both sides
  copied, and with a host as in a container, without service and logind: a quarter of a second after connecting. Used with Windows
  11 as the host and as the viewer of a Linux computer, also in the first session after a start of the service, after the loss of the
  connection manager and over an interruption. Used with Plasma 6.6 and with GNOME 50 on Wayland, each as the viewer and as the
  host)
- It does not matter how long the host needs for its answer. Only a host that has nothing gets the older clip of the viewer. While the
  user chooses between several sessions of a Windows host, nothing is exchanged. (used with the choice made after 20 seconds, and made
  by itself after an interruption)
- What a session has brought to a computer keeps its age there, also files on Windows. A newer text on a second computer wins over them.
  (used with a Windows viewer of two computers) A viewer gets what another viewer has brought to the host, except files. (used on Linux and
  on Windows)
- A newer clip that the host cannot send, such as a drawing of one program, stays there; the older one of the viewer does not replace it.
  (used on Linux and Windows)
- A secret of a password manager keeps its mark on the other computer. When the manager puts an empty text with the same mark in its
  place, as KeePassXC does, it disappears there as well, as long as the session lasts. (used with KeePassXC on Linux; on Windows with
  the same formats, not with the program)
- A locked Windows computer lets no program at its clipboard. What a viewer has copied waits there and is put on it when the computer
  is unlocked, and what was copied there before the lock reaches the viewer then. The same holds while a program keeps the clipboard.
  Anything newer on either side takes its place. (used from Linux with X11 to Windows 11: text, pictures and files in both directions,
  locked for up to three minutes; tested on Windows also with a program that holds the clipboard)
- A program that hangs while it has the clipboard does not hold up the next copy. (used on Linux with X11)
- Several computers: what was copied on one is there to paste on the next one that the user enters. Files are the exception.
- A clip can have 256 MiB, on Windows 90 MiB for the list of files, which are about 159,000 files. Large ones travel in parts
  beside input and picture. A clip never ends a session.
- A paste that is pressed right after a copy waits for that copy. Nothing else waits.
- The newest copy wins on every way.
- On Linux files are pasted through a mount that belongs to the account; root and several accounts at once work.
- When a folder is copied, what cannot be pasted is left out, and the rest arrives. The viewer says on pasting how many files
  and folders it is, and names the first. Links follow the same rule as in a file transfer. (tested; used
  with 80,000 files in each direction between Windows and Linux; the Explorer needs some 8 ms for each)
- In a large copy on Windows, only the first files are tested before the list is sent, because the virus scanner looks at each file that is
  opened. A later one that cannot be read fails when it is pasted. The paste goes on with the others: `cp` on Linux names the file. (used)
- On Windows, the Explorer pastes in the background, so its window stays usable. A file that the other computer cannot read is skipped, an
  older one with its name stays, and Windows shows a message with the first such file at once and the others at the end. If the source
  vanishes in the middle, all older files that were not replaced yet stay whole. If the connection ends, nothing stays of the file that was
  on its way, and a message says that files are missing. The same folder can be pasted to two places at once, and whatever is copied
  meanwhile on either side does not disturb a running paste. If the user keeps his older files, almost nothing is transferred. After a crash
  of the Explorer the next paste works. A program without the interface of the Explorer gets an error for exactly the file that cannot be
  read, and another question for the list in the middle of a file changes nothing. (used, from Linux to a viewer on Windows 11)
- If a file breaks off in the middle, nothing of it stays, and an older one that it was to replace is gone too, as with any copy. If
  nobody has asked for two minutes, the next paste of the same copy brings what is in the copied folders then. If somebody pastes a newer
  copy while an older paste goes on, the older one ends with a message. Somebody at a controlled Windows computer sees these messages
  there, and the viewer shows them too. (used) After a crash of the Explorer, the list of that copy stays as it is until something else is
  copied. (read)
- Only a viewer on Linux or macOS keeps the list that it got right after the copy. There each file of the mounted folder is a place in that
  list, so another one would change the folder under a program that reads it.
- When a whole folder is pasted over one with the same name, the Explorer asks only once, for the folder, and then replaces the files in it
  without another question, although it announces one. It does so with any program that offers its files like this. (used)
- Pasted names stay as they are between Linux computers, also `a\b`. On Windows, what it cannot store is changed, for files and
  folders: `a\b` becomes `a_b`, and `README` beside `readme` is numbered. The viewer says how many names it is, with an example.
  (tested on Linux; the notice has not been seen on Windows)
- A paste that the other computer does not serve ends at once. A Windows program can read any length of a pasted file at once.
  (tested on Linux; the part in C is only type-checked)
- Many small files of a pasted folder come without a pause between them: when a program reads them in their order, up to 32 are
  asked for ahead, also from an older computer. A slow line gets fewer, because the picture uses it too. (used between two Linux
  computers with 40 ms of delay: 3,000 files in five seconds; on Windows only type-checked)
- On Linux, copied files are found under any name, also with `%`, `#` or `?` in it, and in all forms in which programs write
  their list. (tested with an emulated X server, not with the file managers themselves)
- On Wayland, no program can end ours or hold up the clipboard: not by adding a type to its copy while that is read, not by asking for ours without
  reading it, and not by copying without end. A desktop that has stopped is given up after five seconds. (tested with a small compositor of our own)
  A program outside a sandbox that hands over a file of a file system it serves itself can still hold the thread of that one copy; the next copy
  is served again. (read)

**Open.**

- Pictures above 32 MiB, large texts and thousands of files between Windows and Linux: never used.
- A path of more than 259 characters inside of a copied folder can be pasted on Linux and macOS, also if it was copied on Windows. (used
  on Linux) On Windows it is left out and named, because the Explorer takes the list in a format that has no more room. The file
  transfer has no such limit.
- A controlled phone can give an older copy only if the viewer has nothing or something still older, and only when its user
  leaves the picture. When a session begins, the phone gets the text of the viewer without being asked for its own: Android
  would have to take the focus from the app in front for that.
- A phone as the viewer does not ask for what was copied on the computer before; it sends its own text. An app that is not in
  front sees an empty clipboard, so "nothing is here" must first be told apart from "Android does not say".
- On macOS a program knows the age of a clip only from its own start. What was copied at the viewer before that wins over the clip of
  the host, also if it is older. It is the same on Windows and Wayland, and on X11 with programs that do not say since when they have the
  clipboard, if no host of the same desktop runs beside the viewer that could say it.
- A host on Windows takes a text or a picture that a viewer on the same computer has brought for newly copied: Windows does not show it
  our mark. A third computer that connects then can get something older than its own clip. Files are only taken for newer than the clip
  before them, if the viewer is the installed program. (read; the files tested)
- GNOME does not tell programs on Wayland about copies, so ours hears of them through X11. When a program ends that has copied something,
  GNOME keeps the text of it. We know that by the formats it offers then; a program that never offers more than a plain text looks as if it had
  copied that again. Never used there: a password manager.
- On GNOME, files copied in Nautilus stay on the clipboard only while Nautilus runs. After it has ended, only their paths are left as text,
  for a paste on that computer too, so the other computer gets the paths. While it runs, files cross both ways. (used with Windows 11)
- Plasma never leaves the clipboard empty: it puts something from its history there. That counts as copied at an unknown time, so the
  viewer keeps it. (used)
- A password manager that only empties the clipboard, without a mark, does not take its secret back from the other computer.
- Something that puts a clip back without saying so, such as the tools of a virtual machine, makes it look new.
- After a password manager at the viewer has emptied the clipboard, that counts as the newest copy there: something older of the host does not
  come by itself. A secret that the viewer has brought stays on the host if the session ends before the manager empties the clipboard.
- A controlled phone sends its clipboard only while Input Control is on and the screen is unlocked. Pictures stay on it.
  Never used: a phone, Windows or macOS as the viewer of a phone from which something is copied.
- The iOS viewer gets text only.
- No test has two processes exchange a clip through a real X server. `src/clipboard/write_native_tests.rs` reads what its own
  process owns.
- On Windows, two sessions of remote control share one stop flag. Files copied on the host while one of them has file copying
  off end a waiting paste of the other.
- A paste from a menu cannot be recognised and brings the previous clip. The viewer shows how far the new one is.

## Files

**Works** (tested on Linux, used there):

- Receiving into every place that the account may write to: any file system, sticks, network drives, linked folders. A file
  arrives under a temporary name beside its destination and gets its name when it is complete.
- Folders of any size and depth, also whole drives: they are listed in pieces while they are copied, so the first file moves
  at once, and the display says "10000+" until the total is known. An older version still sends one list of at most about
  325,000 files. A file that cannot be read or saved is skipped and named at the end; the rest arrives.
- A transfer goes on by itself after a lost network, a closed window, a crash or a restart, also when files at the source
  come, change and disappear meanwhile. A test breaks 200 transfers at random places, by either side: each file that was
  there all the time arrives whole and once, or is named. What has arrived of an unfinished file stays beside its
  destination for up to 14 days. Only cancelling the transfer, or an error of the file itself, removes it. (tested, not yet
  used)
- A transfer does its next step as soon as the line has taken the last one. A Windows host reads a file only as fast as the line
  takes it. (used)
- Many small files go as fast as large ones, also over a line that is slow to answer: up to 256 files are announced ahead, and
  small ones share a message. Before a file is written, the receiver looks again whether there is one with its name. With an
  older computer on the other side, each file waits for its answer. (used between two Linux computers with 40 ms of delay: 3,000
  files in two seconds, also with the cable pulled for 40 seconds, and with Windows on either side; tested in thousands of random
  courses with interruptions)
- Small files are written to the drive in groups. After a power failure, a file that has its name has its content, and a
  transfer goes on at the first file that has none. An unfinished file that has its size without its content begins again. (used with
  Linux and Windows computers that were reset, also with FAT, and tested with an emulated power cut at random places)
- A drive may be slower than the line. The computer that receives goes on answering while it saves, takes no more than some
  megabytes ahead, and a cancellation works at once. A large file goes to the drive while it arrives, so the progress is
  what is saved. (used on Linux and Windows with a drive of 3 MB/s, uploads and downloads) The process that has administrator rights on
  Windows works in the same way, and ends with its window. (used with 3,900 files in both directions, a power cut, and a drive of
  0.5 MB/s whose window was closed and opened again while the former process still saved)
- Sticks with FAT32, exFAT and NTFS in a Windows host, also with administrator rights: both directions, a power cut, deleting, and a
  stick on which there is nothing at all. (used with Windows 11; with Windows 10 a
  folder to FAT32 and exFAT and deleting there)
- Network drives in a Windows host, as a letter and as `\\server\share`, both directions. (used with Samba: 13 ms for each small file
  next to the server, and 0.5 s if each answer of the server takes 20 ms)
- If the drive with the files is pulled out while they are sent, the transfer ends with an error that says so. If some of the files were
  removed meanwhile, the end says how many, also with an older computer on the other side. (used with sticks in Linux and in Windows)
- Two files whose names differ only in their case both arrive on a drive that does not tell them apart, such as many network
  drives: one of them gets a number, and the end of the transfer says so. (used with ext4 without case, not with a network drive)
- Versions up to hardened.5 can be on the other side. They go file by file as before, and begin an interrupted file anew.
  (used with hardened.1 and .5 as the viewer, and with hardened.1 as a Windows host, also with an outage)
- A file session with a Windows computer on which nobody is logged on tries again until somebody is, and its transfers go on then. (used)
- A file that appears under the same name during a transfer stays, and the new one becomes `name (1)`. A transfer that goes on
  by itself does not replace what was changed at the destination since it began, also after "overwrite all": such a file
  stays and is named at the end. (tested)
- A file replaces another one only after a confirmation. A hostile computer cannot choose where a file lands, and it can read
  only files that the user has offered.
- A transfer as root is safe beside other local accounts: links and temporary files of others are not used.
- A folder that cannot be opened says why, and a large one on a slow line has a minute. Only the folder that was clicked last
  appears. The lists show at once what a copy has brought, also when it ended with an error, and keep the selection. (tested)
- Any number of selected items. 32 run at a time in each direction, and the others wait, also over a lost connection. (tested,
  not yet used)
- At "This PC" of Windows nothing is sent and no folder is made: the window says that a drive has to be opened first, and the selection stays. A
  Windows computer refuses the same from an older viewer. Before, such files landed in `C:\`. (used with a Linux viewer, an older one and a
  Windows viewer)
- Files and folders that are dropped onto the list of the other computer are sent to the computer of the shown tab, with odd names and empty
  folders; Ctrl+A and typing stay on the shown tab too. (used with Linux and Windows viewers, two tabs and two file windows, and closing the
  window in mid-drag and mid-transfer)
- A name that the receiving system does not allow is changed, also in a paste: `12:30.log` becomes `12_30.log`. Files that
  would then share a name are numbered. The job list says at the end what was changed. Only a name that leaves the chosen
  folder ends the item. (used from Linux to Windows, by the file window and by a paste in the Explorer; tested for both systems)
- A drive that refuses names although the system does not, such as a stick with FAT on Linux or Android, gets the names that
  Windows would get, and `README` beside `readme` is numbered there. (tested, not yet used)
- A link inside of a folder brings the file or the folder that it leads to, wherever that is. A folder is copied once: a link to
  one that is copied anyway, or that leads back up or nowhere, is named at the end. (used from Linux to Windows)
- A host can only list the folders that the viewer has asked for, and a list of deep paths, of files without names or of more
  than a million files does not fill the viewer's memory. (tested)
- Large folders are sorted by name, date, type or size without a pause. The newest and the largest come first. (tested)

**Open.**

- The window cannot show a single folder with more than about 325,000 entries, but it can copy one.
- A file that a program rewrites in place while it is sent arrives as a mix of both versions, as in any copy.
- If the receiving computer has an older version, a file that goes on in its middle can replace one that appeared there
  meanwhile. That version does not tell that there is one.
- A transfer that is cancelled while there is no connection leaves its unfinished file for up to 14 days.
- A Windows host refuses a fifth folder listing at the same time (`src/ui_cm_interface.rs`).
- File names from the other computer are shown as they are. Characters that turn the direction of writing can disguise the ending of
  a name.
- When the cancellation of a transfer fails, the button does nothing visible.
- Never run: NFS, shared storage on Android, macOS.
- *Still refused, on purpose:* on Windows, a process with administrator rights does not follow a link that other accounts can
  change, if it leads to a directory that they cannot change; the user himself counts as another one, because his programs
  without these rights have the same account. On Unix, root does not follow another user's link to a directory
  that is not his. Another account could lead the receiver elsewhere. The direct path works.

## Terminal, tunnels and other functions

**Works** (tested on Linux; terminal used there):

- A terminal as the user of the desktop, or as the account of the login screen while nobody has logged in, with the `PATH` and the language
  of the system and all rights of that user. It survives a lost connection and the end of the viewer.
- Tunnels to any address that the host reaches, encrypted, several mappings per computer. Remote Desktop through a tunnel.
- A connection that the system cannot hand over, as on Windows when a program resets it early, or without free descriptors, does not end
  the tunnel and its other connections. A tunnel that can accept nothing for good ends after some seconds and says so. (tested on Linux)
- A recording is one file, also when the encoder of the host starts anew or the viewer goes over to another monitor. Only another picture size
  or codec begins a new one, because a file has one of each. (used with a Windows host) The host records each monitor by itself, while somebody watches it. (tested)
- Camera, recording on both sides, chat, voice calls, screenshots, whiteboard, blocking of local input, changing the
  resolution on X11. All of them ran in component tests or older builds on Linux; none has been used in the current program.
- Whatever a program prints, the window of the terminal stays usable, and everyday programs look right. The program on the host
  waits when the viewer or the network is slower, so nothing is lost. (tested with random output and with recordings of vi,
  less, git, htop, tmux and others)
- Every letter arrives once in the terminal, however fast it is typed, with input methods and with keyboards on a screen.
  (tested)
- A pasted text cannot end the paste by itself and run as a command. A program that does not know pastes, such as the
  command prompt of Windows, gets a line break only after a question that shows the text and says how many lines it has. The
  same holds for a clipboard that a keyboard on the screen inserts. (tested, not yet used)
- A chat message of the host opens the chat in its own tab and is counted there. The window, the tab and the keyboard stay
  where they are. (tested, not yet used)
- During a voice call the other sessions keep the sound of the computer. The microphone goes only to the callers.
- Whether incoming sessions are recorded is decided by an administrator.

**Open.**

- A terminal size of zero or above 65,535 is cut without a check (`src/server/terminal_service.rs`).
- An older viewer cannot tell a new host how far its window is, so a slow network can still end its terminal connection.
- A tunnel ends as soon as the local program has finished sending, although the other side may still answer. Programs that close one
  direction first lose the answer (`run_forward` in `src/port_forward.rs`).
- On Linux a microphone that is unplugged leaves a call silent until it returns or another one is chosen.

## Windows of the program

**Works on Linux** (used; many parts tested with rendered windows): start page, sessions in tabs and windows, file manager, settings
with errors that are shown and can be repeated, all languages, right to left as well, large texts.

- On Windows, a session window that is still closing gets an error when it calls the main window after the engine of that one has ended. (used:
  36 closed terminals without a crash; before, about every fifth one crashed after its end)
- In the terminal, Ctrl+A reaches the program there, Ctrl+Shift+A marks everything, and Ctrl+Shift+V pastes like Ctrl+V. (used on Windows 11)
- "Insert lock" and "Ctrl + Alt + Del" work as often as somebody chooses them, also from older viewers. (used from Linux to Windows 11, Ctrl +
  Alt + Del twice and then the lock; before, each of them worked once in a connection)
- A link from a web page or another program is asked about in the main window, also on Windows. That one comes forward for it, also
  over a session in full screen, without taking the keyboard. (used on Windows 11 with a link) The program's own start, from a shortcut,
  the list of recent documents or the command line, connects without a question, also while the program runs.

**Open.**

- The start page says for a moment, or when it cannot ask the service, that no password is set. It should say that it does not know
  yet (`DirectListenerStatusWidget` in `flutter/lib/desktop/pages/connection_page.dart`).
- With the stock Flutter engine on Linux:
  - A screen reader can wait for a second for the place of an element and then get a wrong one, can act on elements that are gone, and
    inserts text with letters outside of ASCII incorrectly.
  - The memory of a viewer grows by up to 150 MB while the network is gone, and is not given back.
  - Closed textures have to be kept for ten seconds.
  - An answer to a plugin's message that cannot be sent frees its error twice (`fl_method_call_respond`). The plugin for several
    windows avoids that; the others rely on it that their answers can be sent.
  `res/flutter/linux-accessibility-retirement.patch` corrects the first three. It was tested with the former Flutter version.
- When several windows of the program run for a long time, the start of more than 31 others deletes their log files.

## Linux

**Works.** The package installs a service that starts at boot. It runs one server process, as the user of the desktop or as
the account of the login screen, for example `gdm-greeter`, and replaces it when it ends or when the desktop changes. (used with systemd)

- Ordinary desktops of Debian and Ubuntu with GDM, LightDM or SDDM and Xorg. A session for which the system names no display is
  found through its X server. (tested; used with LightDM)
- What the server process needs to know of a desktop is read from other programs of it, such as `xdg-desktop-portal`. When one of these
  starts again or names nothing for a moment, the former values stay, and sessions go on. Another value, another login or the end of the
  desktop still replace the server process. (tested without a desktop)
- A changed password is in use within 4 seconds, also when an intruder with the old one stops the server process or removes its
  sockets: a server process that does not confirm the change is replaced. (tested with an installed service)
- The service holds the public port open while a password is set. It accepts the connections, reads nothing from them and
  passes each one to the server process. Whoever connects while that one is being replaced, as at the login or after a crash,
  waits for the next. Systemd keeps the port while the service itself starts again, and at boot the service starts before the
  programs of other accounts. So nobody else gets the port or a connection, not even an intruder who had taken over a
  server process before, and he cannot make the service wait either. (used on Debian 12 with LightDM: login, logout, killed
  processes, `pkill`, a restart of the service and of the computer, with another account that tried to take the port all the
  time; the flood and the waiting are tested without an installed service)
- A server process that has taken no connection for a minute is replaced. (used) One that is stuck in the kernel, for example
  by a network folder, stays behind, and the next one starts beside it (used), up to twenty for each account. If another program had the port before, the
  service tries again every five seconds (used), and the main window says so. (read)
- Without a desktop and a login screen, for example when an update of a driver leaves only a text prompt, root serves after
  30 seconds, with a terminal and the files of root. Only a desktop ends that, and not somebody who logs in at the text prompt.
  (used)
- A server that the user has started by hand does not keep the one of the service from starting. (used)
- When the login manager answers late, everything stays as it was. Without somebody at the screen, the desktop that is
  controlled stays when another account logs in through xrdp or VNC, and only its user can change the password and the
  recording in the program. (tested) It also stays when somebody uses or logs in on the text console. (only the rule is
  tested)
- Another account cannot become the desktop with an SSH login that it calls one. Nor can it hide the desktop with thousands of
  short logins, or with files where X servers have theirs. A second X server in the session, Xephyr for example, changes
  nothing. A desktop that has ended is given up even while the others cannot be looked at. (tested without an installed service)
- Root sets the password and the port also where polkit does not run, in a container for example. (tested) Only the server
  process itself can say that somebody has logged in on a new port, which closes the former one. (tested; on macOS every program
  of the user can)
- In a container without a service, where an account runs `rustdesk --server` itself, the password, the port and the settings can be
  changed as this account and as root, and in the window. (used, with the home folder of `hardened.1` in an imitation of Docker on Debian
  12) If the container hides the real addresses, one stranger who keeps guessing keeps every viewer out that has not been connected
  since the last change of the password. (used)
- The server process starts as root and gives root up as its first step. Programs of the desktop's user cannot stop it before
  that, which would have held up the service for good. Stopped later, it goes on after ten seconds. (tested as root with a
  second account; installed services start it this way)
- Root can always change the password, also while somebody holds every other place with prompts that he does not answer.
  (tested for the places, not with real prompts)
- A user without a home folder can be controlled; his settings are not kept. (type check only)
- The kernel ends the server process when the service ends, however that happens. After a crash, the next one starts and
  lets its owner in. (tested with an installed service)
- systemd starts the service again whatever ended it, also after `pkill rustdesk` by root and when its loop has not turned for
  five minutes. Only `systemctl stop` ends it for longer. (used)
- The settings are found and saved when the home folder or `~/.config` is a link to another disk. A folder that cannot be
  synchronized gives an entry in the log; the settings count as saved. (tested)
- Neither the unit nor the service takes rights from the owner's programs: `sudo`, mounts, network tools and services work in
  the terminal.
- Another local account can neither stop logins nor the start of the server, nor read the password. The server process cannot
  be inspected by programs of the desktop's account. (tested; logins also while another account floods an installed service)
  The local sockets lie where only root can create something, and not in `/tmp`, where another account could take the name first
  and keep the server from starting. (used: with a program of another account that takes these names all the time, also at the
  start of the computer) Those of the service belong to the user of the desktop, so no other account can connect to
  them. While sixteen of his
  own processes send connections that take an hour to close, root still changes the password within a second or two. (used on
  Linux 6.1)
- An update does not interrupt itself, also when it is started in the RustDesk terminal and the connection breaks. A service
  that was running runs again afterwards. (tested with the real `dpkg`, `apt` and systemd; used)
- Wayland: picture, pointer, keys and text at the login screen, on the desktop and at the lock screen, and text through the clipboard.
  A dark monitor lights up when somebody connects. Without any monitor, one connector of the graphics card pretends to have one while a
  viewer is there. Two small processes read the picture from the kernel and type through it, each with one right of root and a short
  list of system calls, and only while their session is on display. A key brings the desktop back from an empty text console. (used with
  GNOME 48 on Debian 13, and most of it with GNOME 46 and 50 on Ubuntu 24.04 and 26.04, in virtual machines)
- Wayland: several monitors, turned and scaled ones, one that is plugged in or pulled out during a session, also the last one, changing the
  resolution, files and folders by copy and paste in both directions. (used in the same way, with GNOME 50 at 125, 150 and 200 %)
- Wayland with Plasma 6: the same, at SDDM's login screen on Wayland and on X11, also when accounts are switched and after a logout or restart
  from Plasma's own menu, with sound, and without a question to anybody at the computer. (used with Kubuntu 26.04, KWin 6.6, in a virtual machine)
- KWin keeps a changed resolution for good. If the desktop or the computer ends during a session, the monitor gets its own one back at the next login,
  with its refresh rate. (used: a logout and a power cut in the middle of a session) Another monitor, or one that somebody has set since, is left
  alone. (tested)
- A viewer on Wayland: typing with an English, a German and a Hebrew layout, AltGr, dead keys, a held key, the shortcuts of the desktop, full
  screen, a turned monitor at 150 %, a call, and text, pictures and folders in both directions. What is typed at the viewer's own lock screen stays
  there. (used with Plasma 6.6, and with GNOME 50 on two monitors at 100, 125 and 150 %, none of them turned)
- The relative mouse of a viewer on Wayland: the desktop holds the pointer in place and tells how the mouse moves. Ctrl+Alt frees it, also when
  the host hangs, and it is free when the viewer dies. It works towards Linux computers too, from every viewer. (used with Plasma 6.6, towards
  and from X11, and with GNOME 50 towards X11)
- When the viewer itself hangs on Wayland, the desktop gets the pointer and its own shortcuts back after about five seconds. (used with Plasma 6.6
  and GNOME 50, with a main thread that was halted) If its whole process is halted, it keeps both.
- "Restart remote device" restarts at once, also when a program with an unsaved document holds the shutdown up. The service does it. If the
  computer is still there after 90 seconds, the viewer says so. (used on Wayland; on X11 the part of the service was tried)
- Only an update by `apt` or `dpkg` is not cut off: the restart waits for it, ten minutes at most, and the viewer says so. (used on Wayland)
- Whoever has taken over the server process can restart the computer in this way, as the owner can.
- `sudo /usr/share/rustdesk/rustdesk-screen test` tells an owner in a few seconds whether a Wayland desktop can be shown and controlled with
  his graphics card. (used in a virtual machine)
- The package can be removed and installed again, and the service runs as before. (used)
- An administrator's own unit, a mask or another service manager (SysV, OpenRC, runit) stays untouched. The templates for
  these managers are in the package. (OpenRC ran in an earlier build, the others not)

**Open.**

- A settings *file* that is itself a link is still refused; a linked folder on the way to it is followed.
- **First, Wayland:** real graphics cards. Their buffers have layouts of their own, which the card itself has to turn into a picture
  (`libs/screen/src/gpu.rs`), in a process of its own. That has only been tried with a driver that computes on the processor. If it fails,
  the viewer and the log say which card, driver and format it was.
- Wayland, not tried yet: Plasma 6.3 of Debian 13, Plasma's own login manager, and other desktops than GNOME and Plasma. Changing the resolution
  is built for these two only.
- A viewer on Wayland, not tried yet: GNOME 46 since the keyboard works there, and the relative mouse towards Windows.
- A viewer on Wayland at 125, 150 or 175 %: "Scale original" shows the picture smaller than it is, at 62, 75 or 87 %. GTK 3 draws for 200 % there,
  and the desktop shrinks that. "Scale adaptive" fills the window.
- Plasma lets a real computer sleep after 15 minutes without a user, also on mains power, and GNOME does so in some distributions. Nobody can
  connect then. The owner has to switch it off once; the guide says how. (read)
- "Show my cursor" draws the pointer on a Linux computer without the name beside it, if neither Courier New nor Arial is installed.
- Wayland: letters that the keyboard layout of the desktop lacks are left out when they are typed. Copy and paste brings them over.
  GNOME 50 has a call that could add such letters (`SetKeymap` of `org.gnome.Mutter.RemoteDesktop`), but in the one attempt GNOME Shell 50.1
  crashed, and with it the whole desktop. It is not used. KWin has one as well, but gives it to a program by the path of its file, so every
  program of the account could take that right through ours. It is not used either.
- A viewer on GNOME with Wayland: at the first connection of all, GNOME asks whether RustDesk may have the shortcuts of the desktop, in front of
  RustDesk's question for the password. What is typed then goes to GNOME. It remembers the answer.
- Wayland: a monitor that is switched on while a viewer is connected, at the socket that pretends to have one, shows 1920x1080 until half a
  minute after the viewer has left.
- At a login screen, on X11 and on Wayland, a terminal has only the rights of the account of the login screen, and files wait until somebody
  has logged in. As root, the server would read data of the programs of that account with large libraries.
- Hiding the wallpaper works by tests only, on GNOME and Xfce. After a crash it stays hidden until the next session.
- A program of the desktop's own account can occupy the places of the settings sockets. That does not affect a login.
- Without the service, the sockets lie in `/tmp/RustDesk-UID`. Another account that creates this folder first keeps the windows of
  a viewer from working together. (read)
- Before Linux 6.16, such a program can also stop changes of the password, and the end of the service, for as long as it runs: it
  sends the service a file of a file system that it serves itself, and does not answer when the service closes it. Newer kernels
  refuse such a message. (read)
- Wayland: when the user of the desktop has a second one, over xrdp for example, the programs of that one can name its display to the
  service. The server process is replaced then and gets the wrong values. (read: `observe_desktop_processes` in `src/platform/linux.rs`)
- While nobody uses the screen of a computer with xrdp or VNC sessions, the desktop of whoever logs in there first is served, whichever
  account that is. The owner then sees that desktop. (read)
- When a desktop ends, another account can take the number of its X display. Until the service notices, within a second or
  two, the server process could connect there and show that account's desktop.
- With OpenRC and SysV nobody starts the service again after a crash, because their templates have no supervisor for it. OpenRC
  brings one (`supervise-daemon`); for SysV the init script would have to start a loop.
- SysV, runit and the manual supervisor have no test that a command can start.
- Without a graphics driver, Mesa before 23.2 can crash a viewer with two windows. That is a fault of Mesa and is not worked
  around.

## Windows

**Works.** What has been used on Windows 11 is listed under "What has been used". Unit tests ran there too, more than 600 of them, and pass. The rest of this list is read and compiled only.

- The service ends only when it is stopped. A server process that ends, cannot be started or whose network has not
  turned for a minute is replaced after 1 to 30 seconds. One whose sessions may still work, because only its local IPC is
  silent, gets ten minutes. If the service itself fails or its loop is stuck for five minutes, Windows starts it again.
- Windows Installer waits for a program without an end, and the service is stopped meanwhile. So the package runs each of
  its steps that starts RustDesk through a small program of its own (`libs/msi_guard`), which ends a step that has not ended
  after 16 minutes, with all that it has started. An installed version that does not know how to prepare the update, or
  hangs at it, is left behind and the update goes on. A new version that does not end its trial is a failed update, and the
  version before comes back. (used on Windows 11 with the limit shortened to three minutes: an installed version that did
  not know the step, for which the package before waited without end, and a new one whose trial opened its window; the
  package with the real limit was used for an ordinary update)
- The service holds the public port open for as long as it runs and gives every server process the same socket. A
  connection that comes while one is being replaced waits for the next, and no other program can take the port in
  between. (used)
- While the service does not run, a persistent reservation of Windows keeps the port for administrators, so no program
  takes it before the service starts after boot. It goes when somebody stops the service and when it is removed.
- If another program had the port before, the service keeps trying, and the main window says so.
- The service puts the protection of its folder in `ProgramData` right at each start and does not trust a password file that
  another account could have put there. A link or a folder of somebody else at that name is moved aside and not used. (read; tested is only
  whom it trusts) Its pipes are below a prefix that only administrators can create.
- A library that lies beside the setup program is not loaded, for example a `msi.dll` in Downloads. (read, also in the finished file)
- `hardened.1` also put the password into the settings of the user who had set it, where each of his programs can read it. As soon as the
  service has the password, the programs of RustDesk that this user runs remove it there, and from what is left of damaged settings. For
  another account that happens at its next logon. (used after an update from `hardened.1`; another account is only tested) Whoever has read it before still knows it; only a new password helps against that.
- `rustdesk-viewer.exe` is the viewer in a single file, for a computer of somebody else (`libs/portable/src/viewer_starter.rs`, `src/viewer_file.rs`). It
  needs no rights and installs nothing. (used on Windows 11 in an ordinary account beside an installed RustDesk: a session with text and files in both
  directions, terminal, chat, screenshot, tunnel, file manager and a call; not used yet: RDP through it, and a computer without RustDesk)
  - Its settings lie in memory in place of all files, and it asks no service, opens no port and takes no password for this computer. No setting or
    argument of the installed program leads there, and a service refuses it. (tested on Linux, with each kind of setting, in a process that the
    kernel ends at the first system call that could change a file)
  - The program lies in a folder that only this account can open. As administrator, it lies below the program files, where other programs of the user
    cannot lead it elsewhere, and settings beside the file are only read. Each file is held against changes and compared then. DLLs come from there
    and from Windows only. The folder goes at the end, also at a log-off, or at the next start after a power cut. (used: closed, logged off while it was
    open, ended like in the task manager and then started again, two copies at once, and as administrator)
  - At the end, what was copied in the viewer or on the remote computer goes from the clipboard. A message says so if that was copied in the last minute.
    Before that, it is marked for no history and no cloud. (used: nothing of a session, the terminal or the chat was in the history of Windows) The
    program of Windows for RDP is told to keep no pictures. (read)
  - A folder beside the file keeps addresses and settings if the user wants that, and never a password or a ticket. The start page says so, and he can
    leave a folder that was there already as it was. If that fails halfway, nothing new comes there, and the start page says it until it is done. It cannot switch recording on. A second copy changes nothing there, a stick that was away gets
    what it has missed, and another stick gets nothing. (used on Windows 11 with a stick that was pulled out during a session and while the folder was being
    left, except for a second copy and another stick, which are tested on Linux)
- Whether a local program is ours is decided by the names that the kernel gives, without opening its file.
- An update that the owner starts in the RustDesk terminal goes on when the terminal ends with the service. (used) This needs a
  version that already has it, so it works from the second update on.
- The file manager and the terminal can have the administrator rights of the logged-on user, if the owner chooses that in the viewer. The
  service takes them from his logon, so nobody has to answer at the computer. A process of its own gets them, never the connection manager,
  because the other programs of the user can reach into that. The manager only shows such a session: it can neither answer for the process nor
  end the session, or a program there could keep the owner out for good. In place of its button it says so. This goes for every terminal
  that was asked for with these rights, also if it did not get them. The
  process takes neither the variables, the PowerShell profile, the history nor the modules of the user, and behind a link of his it changes
  only what he can change himself. It gets no rights if another program may have made the drives of this logon. A user without these rights
  keeps his own, and the viewer says why. (used, also with the server killed in the middle of a copy and with traps in the profile of the
  user; that the manager cannot end such a session is only tested)
- Removing the program ends what runs from its folder, in every session, before the files go: no tray icon stays and nothing waits for the next
  start. An update does not run that step. (used on Windows 11 with two accounts signed in, removed over a RustDesk connection)
- After somebody at the computer has ended a session, the viewer offers to connect again. (used)
- The viewer deletes nothing outside of the chosen folder, whatever the list says that the other computer has sent. (tested)
- The password can be changed by every administrator, also over Remote Desktop, SSH or in a task. (read; used at the screen)
- The service stores the settings of the window, such as the sound input. An administrator switches the recording of incoming
  sessions on with `rustdesk --option allow-auto-record-incoming Y`; the window only names this command. (compiled)
- With Remote Desktop in use, the viewer chooses which Windows session it sees. If the server fails in the chosen one, or cannot leave
  the present one within ten seconds, the usual one is shown. (used beside Remote Desktop: the console chosen, and its server killed
  twice, once with a tunnel open; the ten seconds are only tested)
- Privacy mode covers all screens with a program of its own, without injecting code. It is offered only after a trial on that
  computer has worked. Ctrl+P at the computer ends it, also on the sign-in page; typed by the viewer, it reaches the program there. (used with two monitors: it lies over the desktop, the question for
  administrator rights, the lock screen and the sign-in page, and the viewer sees all of them. It goes when the server is killed or the
  service restarts, and about 30 seconds after the network of the viewer is gone)
- The wallpaper is hidden without changing the settings of the user. If the server is killed meanwhile, the next one shows it again. (used)
- The installer is a normal MSI, loads its libraries only from the system folder, does not start the program, never restarts
  the computer, and leaves the password, recordings and logs in place when it is removed.
- The fork refuses to install over the original RustDesk and the other way round.
- Only the setup program replaces `hardened.1` to `.6`, not the MSI. A service of its own does the work: the new release has to answer a viewer
  within five minutes, or the former one comes back. It goes on after a power cut and never goes to and fro. The service of RustDesk is changed
  and not deleted, because Windows could not make it again while any program holds a handle of it. If something else has deleted it and it
  cannot be made again for five minutes, this service restarts the computer, which nobody can reach then anyway. After such a way back the
  former release has no shortcuts and does not open `rustdesk://` links until setup has run again. An update from `hardened.2`, `.3` or `.4`,
  which were never published, was not tried.
- After each installation, setup looks whether the program is there, the service runs and, if a password is set, somebody answers. (used)
- Setup changes nothing as long as another program holds a file of RustDesk so that Windows cannot rename it. If one comes in between, setup says
  that Windows has to be restarted, and no new file is deleted then.

**Open.** In this order:

1. Not tried yet: sound to the Windows computer, recording on it, unplugging the last monitor, a real graphics card, and Windows 10 as the
   viewer of another Windows computer.
2. An update with the MSI leaves the tray icon that Windows started at the logon running until a restart, which it asks for (3010), and a
   second icon appears beside it. The setup program ends that icon first. (seen on Windows 11)
3. Privacy mode beside the On-Screen Keyboard, the Magnifier and full-screen programs, and with a screen that is plugged in meanwhile.

Known limits:

- After a restart of the service itself, Windows can refuse the port until the last connections of the former one have
  ended, which their other side can delay (`SO_EXCLUSIVEADDRUSE`).
- If the service was killed and not stopped before somebody goes back to an older version, the reservation of the port
  stays and keeps that version out. An administrator removes it with
  `netsh int ipv4 delete excludedportrange protocol=tcp startport=21118 numberofports=1`, with its own number for a chosen port.
- A package that is given to `msiexec` by hand in the RustDesk terminal depends on the terminal, which ends with the service.
- A user who creates the folder in `ProgramData` before the first installation and keeps it open can make that installation
  fail. He gains nothing else.
- In privacy mode a new screen is bare for up to 0.1 seconds, the mouse pointer stays visible, screen readers still speak, and a program of
  the logged-in user can record the session.

## macOS and iOS

Everything here is read only. A legitimate Apple computer is needed.

- The service, its helper and the server process check each other by signature and process before a password or an action
  crosses. The password belongs to the root service. The server process has a copy that it loses after five seconds without
  renewal.
- launchd starts the service and the server process again whatever ended them. A server process that does not finish within 30
  seconds after it was told to end stops by itself.
- Open: each server process opens the public port itself. While the login screen and the desktop change places, viewers are
  refused, and a local program can take the port. The service would have to hold the socket and pass it, as on Linux, but the
  server process is started by launchd and not by the service.
- Open: when the check of one local program takes too long, the service ends itself (`MacosSecurityProofWorker` in
  `src/ipc.rs`), and the server process loses the password five seconds later. A local account that can make its own check
  slow keeps the owner out like that. The check has to be given up instead. (read)
- `scripts/fast check macos ios` checks the types of the whole program for both systems on Linux. Nothing is linked or run.
- The projects ask for macOS 12 and iOS 15. Their Pod lock files are outdated and can only be renewed on a Mac.
- On iOS the stored settings are encrypted with a key from the Keychain and excluded from backups.

## Android

**Used** in an emulator with Android 14, as a viewer of a Linux computer: first start, connecting with address and password,
typing with the keyboard on the screen and with a connected one, tap, double tap, long press and two fingers, text by copy and
paste in both directions, and receiving a folder and a file. Installing it over an older test version keeps the settings.

**The arm64 app itself** ran in Google's images of Android 11 and 14, which translate its code for the processor of the emulator (used,
with the test signature). On 14 all of it: the pages, setting a password, both roles, 1 GB of files as viewer, a call, an update from
`.6` while it was controlled, and a restart with the PIN typed from afar. On 11 everything that needs no page: a viewer, the capture, wheel, typing, text by
copy and paste both ways, 1 GB of files both ways with a cut, the key store, and a restart before the PIN. The pages do not start there: Flutter's engine
uses an instruction of every arm64 processor (`fcvtzu d0, d0`) that this older translator lacks. This says nothing about speed, about a real
processor, or about what a maker does with apps in the background.

**Android 11** with the x86_64 app: the pages, a refused capture, a call, and the phone as viewer over gaps of 5, 18 and 75 seconds. (used)

**Works by reading, with the code compiled, except where it says "used":**

- *Safe against other apps.* Only one small entry is exported. It takes a link of at most 512 characters, runs in its own
  process and holds nothing. Links and dangerous buttons refuse taps through a foreign window.
- *Without anybody beside it.* After a restart, a crash, a kill or an update of the app the service comes back by itself.
  After repeated crashes the pauses grow. Only a person ends it, with Stop or in Android's list of active apps, and that holds over
  a restart and an update. While Android gives no screen capture, Input Control shows the screen,
  about three pictures per second (one on Android 11) and without sound. Connecting turns the screen on; without input it gets dim. So the owner can
  unlock the phone and answer Android's question about the capture from afar. (used on Android 14 in an emulator, controlled
  from Linux: restart, update, a locked phone with a PIN, Stop over an update and a restart, the dimming, and a consent that was
  used after 8 minutes, although Android lets an unused one expire after five; changes were visible after 0.2 to 0.8 seconds.
  The service was back 2 seconds after a kill or a first crash, and up to 3.5 minutes after a second one in a row.)
- *Before the PIN.* After a restart the owner can control a phone that nobody has unlocked yet, and enter the PIN from afar.
  Until then there is only remote control: no files, no clipboard, no sound, no calls and no chat, and nothing is recorded. A
  file transfer waits for the unlocking. With the unlocking the program starts anew, and the viewer connects again by itself,
  after about four seconds. (used on Android 14 and 16 in an emulator, from Linux, also with a loss of power right after Stop,
  right after a start, and in the middle of a change of the password: the former password was never valid again, a stopped phone
  stayed stopped, and a started one stayed reachable)
- *A key store that fails.* The app asks it for about three seconds, then starts anew after growing pauses, and after six times stays
  open for a person and looks every ten minutes. Only settings that say that there is no password delete the value for the time
  before the PIN. (used on Android 14 with the key store stopped for 2 seconds to 3 minutes, also before the PIN, and on 16)
- *Networks.* The port stays the same open socket when the phone changes between Wi-Fi and mobile data. In both roles a folder with
  1 GB went on after up to 75 seconds without any network and at the new address, and remote control had the present picture again about
  a second after the network, or four if the change came at once. What was clicked meanwhile was not carried out. As the viewer the phone
  also came back after 210 seconds. A phone that is controlled needs an address that goes on leading to it, as with a VPN. (used on 14)
- *Files with the phone as viewer.* Sending and receiving a folder with 1 GB gave equal checksums, at about 50 MB per second. This needs
  the permission for all files, and the app asks for it. (used on Android 14 with Linux)
- *Mouse wheel.* One step moves a list by about a fifth of the shorter side. Android gets a swipe, because Input Control can only touch.
  (used on Android 14 and 16 from Linux; to the side only tested)
- *The question about the screen capture* comes for each viewer, also after somebody has closed it with Home. Without Input Control a
  notice says that a viewer sees nothing. Who refuses the capture at the start gets the service if Input Control is on. (used on 14 and 16)
- *Shortcuts.* Ctrl with A, C, X and V work in the text fields of a controlled phone. (used on Android 14 and 16; on 11 and 12 read)
- *A peer is the owner.* Whoever has proved the password may tap whatever he sees. A peer writes only to shared storage, not to
  the private files of the app.
- *Private.* Recordings and logs are in the app's own folder, with "Save all to a folder" for the recordings. Typed text and tap
  positions are not logged. The stored settings are encrypted with a key of the Android key store and excluded from backups.
- *Files to and from a controlled phone.* A folder with a file of 1 GB, a name with umlauts and an empty file went to Download and
  back with equal checksums, at about 70 MB per second. With the network gone for ten seconds in the middle, the copy went on where
  it was. (used from Linux with Android 14, without the permission for all files, where the phone gives back only what RustDesk
  itself has put there, and with 16)
- *Service.* The permanent notification names who is connected. Where Android hides private content on the lock screen, it says only
  that somebody is. A call can be answered from its notification while the screen is shared, which Android 15 and later prevent for
  private ones. (both used on 16) The page shows the real state of the port and the reason when it is closed. Stop, a quick Start afterwards and the
  end of a session each finish on their own. If Android does not let the service start again, a notice says so.
- *Video.* The codecs use the NEON instructions of the processor, which takes a third to a sixth of the work of before. How fast
  a phone is with them has not been measured.
- *As viewer.* The clip of the phone goes to every open session, whenever it was copied.
- *As viewer in the background* the phone gets no pictures, also from a new connection that begins meanwhile. Sound, copies and a
  recording go on, and the picture is there again when the app comes to the front. (used on 16 with Linux: 0.3 MB in half an hour with two
  changes of the network instead of some 25, and a picture 1.3 seconds after the return) A host up to `hardened.6` goes on
  sending them, and they are not decoded. A host that records incoming sessions gets no pictures while its only viewer rests, as if
  nobody was connected, and goes on in another file after that. (read)

**Open: in an emulator and on a phone** swiping the app away, Stop during a transfer, a call beside a second session, saving recordings, and typing on Android 12, 13 and 15. And the attacks: broken data sent to the exported entry, a window of another
app over a dangerous button, and twenty crashes of the entry in a row.

**Open, seen in the emulator:**

- The picture of a phone is higher than the window of a viewer on a small screen, and moves with the pointer. Whoever points at a button
  and does not look again presses beside it. A click beside Android's question about the capture closes it.
- If a phone loses the key of its key store for good, no new password can be set before the data of the app is deleted. (read)
- Android shows private content on the lock screen unless its owner turned that off. Then the permanent notification shows the
  name and the address there, too.

**Open, missing for an unattended phone:**

- From version 36.1 on, the second release of Android 16, only a person at the phone can allow the fast capture: Android
  ignores the tap of an accessibility service on that button. A notice on the phone offers it. (read; an image of the first
  release took the tap) From Android 15 on, locking the screen ends the capture, and Input Control goes on. (used on 16)
  Without a screen lock it does not end. (read)
- The field for the PIN is black in every picture on Android 16, and by reading from 13 on. The owner types the digits on his
  keyboard, and a small window of the phone shows how many there were. (used on 14 and 16 from Linux, also before the first
  unlocking and after a wrong PIN) Input Control presses the keys of the pad with its arrow keys, for which the pad of Android
  has the same layout from 13 to 17. (read) That also works when the phone was locked in the middle of a text, and when the pad was swiped
  open before. (used on 14 and 16) Pads that a maker has built differently need taps without seeing, and so do patterns from 16 on; on 14
  a pattern can be drawn with the mouse (used). A password with letters goes into the field of the lock screen, which a swipe or a first
  digit opens (used on 14 and 16, there also before the first unlocking after a restart).
- An app above the lock screen gets the text that is typed, and digits only as a part of it: Android does not tell Input Control when such an
  app has left, and its field still answers then. So a number alone goes to the keys for the PIN. (used on 14 and 16)
- Android's Advanced Protection on Android 17 switches Input Control off. (read)
- Without the exemption from battery saving, the service comes back only after a restart or an update. Without Input Control,
  Android turns the app off when nobody has opened it for some months, unless a person allows otherwise. The page asks for both.
  Some makers end apps in ways of their own. (read)
- When the screen got dim and bright again twice within five minutes, Android itself keeps it on for up to ten minutes, also
  after the session. (seen on 14, and read)
- Not tried yet: a consent that is used only hours later, and crashes on another version than Android 14.
- The service holds the processor awake all the time, also without a connection, although it has nothing to do then.
- An app with hostile controls can hold the main thread for about 12 seconds for one key on Android 11 and 12.
- The app counts a touch that another program makes, such as Android's service for remote control, as two fingers
  (`AccessibilityListener` in `flutter/lib/common.dart`). Whoever controls a phone and uses RustDesk on it to control a third
  computer gets a right click for each tap. It was made for an old fault of Flutter; if that is gone, delete it.

## Data on the disk

**Works.** The password itself is not stored. The host keeps a value derived from it with Argon2id (64 MiB, two passes), readable
only by the service. (read, tested on Linux)

- If the saved settings of a host cannot be read, the viewer starts with view-only and without the clipboard, says so with the
  name of the file, and leaves the file as it is. Both can be switched on at once. (tested)
- A saved password that this computer cannot decrypt is asked for again. (tested)
- The password of the remote system can be saved at the viewer too, in a field of its own. A click in the menu of a session types it, into this session and
  without Enter; nothing else opens it, and the remote computer gets it as typed text and cannot ask for it. The dialog says that programs of the same
  account can read it. "Forget password" removes it as well. (used with one click, and Enter by hand, at GDM of
  Ubuntu 24.04 and SDDM of Kubuntu 26.04 on Wayland, also with only a German keyboard there after a restart; clipboard keystrokes at that GDM. At the login screen
  of Windows only read)
- Open: with several keyboard layouts, the login screen of GNOME tells no other program which one is active. The host takes the first one. If somebody has
  switched to Hebrew there, the password arrives in Hebrew letters and is refused. (used)
- On Linux, Windows and macOS an update keeps the computers that `hardened.1` to `.6` have saved, with their passwords, settings and
  favourites. (tested with their files; the folders are read) On Android the new signing key makes it necessary to remove the old app, and
  everything in it goes with it.
- A record in the log is one line of at most 16 KiB, and a value from the other computer takes at most 256 bytes of it. The
  logs of one program stay below about 130 MiB. (tested)
- Other accounts cannot enter the directory of the logs on Linux and macOS, nor that of the settings on Linux. (the
  function is tested, its call at the start is read)
- Windows: settings of older releases or from a backup get the right permissions when they are first read, also if their owner
  has moved the directory by a junction. (compiled)

**Accepted.** Whoever reads that value can log in to this computer and to every other one with the same password. A symmetric
password proof needs that. Use a different password for each computer.

A phone keeps a second copy of that value where its PIN does not protect it, wrapped with a key of the Android key store, so that
it can be reached before anybody has unlocked it. It goes with Stop and before a new password is stored, and is in no backup. Whoever can run programs of his
own with the rights of the app or of the system on a stolen phone gets it without the PIN. The page asks for a password of its own.

**Open.**

- The viewer encrypts saved passwords with the ID of the computer, which every program on it can read. That is
  obfuscation: every program that runs under the owner's account can log in to the computers saved there. A key store of the system would not
  change that, because it gives the key to all programs of the account, or asks the owner each time. The guide says what to do about it.
- Passwords that releases up to `hardened.5` stored in the profiles of system accounts on macOS stay there, and on Windows a copy in the profile
  of the user. A new password makes them useless, unless it is the same.

## Libraries that read foreign data

This is where a mistake is most likely. In order of who can reach them:

| Who | Library | In front of it | State |
| --- | --- | --- | --- |
| A stranger | our copy of protobuf, libsodium | 4 KiB per message, only the CPace messages, 10 seconds in all | No hole found. |
| A hostile host | protobuf | 32 MiB per message, 128 MiB for what it becomes in memory, unknown fields skipped | tested with random messages |
| A hostile host | libvpx (VP8, VP9) | 42 million pixels per frame, only displays that were asked for, one limit for the memory of all pictures, no picture predicted from one of another size | Built from source with later upstream fixes and our limits. 180,000 damaged sessions led to no memory error (tested). The C code of VP8 has been read without finding one, except for threads and the assembler code. See below. |
| A hostile host | libyuv | the sizes of the decoded frame | Unused code deleted, overflows corrected. |
| A hostile host | opus | one or two channels, fixed rates, 4 KiB per packet | No hole found. |
| A peer, any side | zstd | size of the result and of the window | The decoders for old formats are not compiled. |
| Windows programs | our `libs/clipboard/src/dropped_files.rs` (copied files) | the size of the clipboard's block | tested on Linux; its caller in C is only read |
| Programs, any side, and a peer | `libs/arboard` (clipboard) | formats, sizes and time; pictures are decoded in Rust | tested on Linux, the pictures also with damaged data; macOS read |
| A hostile host | our copy of xterm | 1 MiB per message, 32 MiB waiting | tested with random output |
| A hostile host | the window system, by the shape of the pointer | 1,024 pixels per side, 4,096 after scaling | read |

No byte of a peer reaches the picture decoders of Flutter.

**Open.**

- `scripts/known-holes` finds no known hole in a Rust or Dart package that is not accepted with a reason in `deny.toml`. Nobody runs
  it regularly. For Git packages and our own copies it only says how far their origin has moved on; somebody has to read
  what changed there. It does not look at the Java libraries of the Android app.
- Rust 1.75 is three years old. The newest version of 81 of the 288 linked packages from crates.io needs a newer one, among
  them `curve25519-dalek`, `rpassword`, `fuser`, `image` and the GTK bindings, so a hole that is found there could not be closed
  quickly. The next step is Rust 1.99.1, which opens all of them; `scripts/online-fetch.sh --next-rust` stores it. Packages are
  renewed only after it, one by one.

**Accepted.** The decoders for video, sound and compression run inside of the viewer's process. A hole in one of them would give a
hostile host the rights of the viewer. A process of its own for them existed and was removed because of its cost and complexity.
Connect only to computers that you trust.

## Cryptography

The construction, its fixed values and its test vectors are correct and tested. The code runs in constant time as far as read and
measured.

**Open.** No independent expert has reviewed it. What such a review needs is in
[`docs/CRYPTO-AUDIT-SCOPE.md`](docs/CRYPTO-AUDIT-SCOPE.md).

## Building, testing and releasing

**Works.**

- `scripts/fast` compiles and tests a worktree in seconds, without a VM and without a network: Rust for Linux, Windows, macOS
  and Android, the bridge to Dart, and all Flutter tests. `scripts/fast test` runs every test that needs no VM. What needs a display,
  a second account or a sound server runs in a VM with `--native-tests`, and so does what installs or starts the program
  ([`scripts/README.md`](scripts/README.md)).
- `scripts/build deb` and `scripts/build apk` build the Debian package and the Android app from a commit and compare two builds.
- libsodium, libvpx, libyuv and opus are compiled from pinned source in about a minute, for Linux and Android.
- The Debian package names every library that its files load. The names exist in Ubuntu 22.04, 24.04 and 26.04 and in Debian 12
  and 13 (compared with their package lists), and the build refuses a package that lacks one. The program needs glibc 2.27.
- The Windows program needs nothing that Windows 10 and 11 do not have: the Visual C++ runtime is linked in (read from the files of
  a build). The build refuses files that need it. The editions "N" have no camera until Media Foundation is installed.
- Every download is pinned by its SHA-256. Gradle refuses files that are not in its list.
- Each package has the licences of everything in it, in Rust, Dart, C, C++, Java and Kotlin, in one compressed file, and the About page
  shows them. The build collects them from the sources that it compiles, and stops when a library has none.
- Package versions grow with each release, so updates install and older ones are refused.
- `scripts/release` makes a draft on GitHub from the finished packages, with their checksums and an honest text. It refuses a package that
  was not built from a commit on master, or not twice where that is promised. (tested with a stand-in for GitHub, never used)

**Open.**

- The Windows packages are built by `scripts/build-windows.ps1` in a virtual machine that is started by hand. `scripts/build` cannot do it yet.
- No mode uses two finished programs with each other, on Linux or in the Android emulator (`scripts/build apk-x86_64`, a VM of 6 GiB).
  That is done by hand.
- The patched Flutter engine for Linux is not built with the present Flutter version, so the package uses the stock one. Its faults
  are listed under "Windows of the program".
- As far as we know, nobody but us has built the programs yet. The images with the compilers are not published; others can make images of their own, but
  nobody has compared what comes out ([how](scripts/README.md#the-images-with-the-compilers)).
- The older downloads have no record of where their pin comes from.
- The Android app has an old target SDK (33).
- The key of `hardened.1` and `.5` for the Android app is lost, so phones have to remove that app once. The new key has to be copied to two
  other places ([how](docs/ANDROID-SIGNING-RECOVERY.md)). `scripts/release` leaves out an app that is signed with the test key.
- The VM launcher is still larger than what it does.

## Functions that are missing

The original has them and this program does not yet. All of these are wanted and being built.

| Function | Decision |
| --- | --- |
| A Windows computer without a monitor shows nothing | The viewer says so and names the way out: a dummy plug. No driver of others is shipped. Every account can change the settings of the Virtual Display Driver through its pipe and crash it, and that of Amyuni requires that the user accepts advertisements. One of our own would be a small one from the source of the first (MIT, IddCx), without its pipe and its settings file, and needs a signature that Windows accepts without a question. |
| "Stop service" and "Start service" in the window | With the question for administrator rights, as for the password. |

**Left out on purpose:**

- finding computers in the local network, servers, relays and accounts of others, address books, automatic updates, host-key fingerprints and
  one-time passwords
- *H.264, H.265 and AV1, and coding by the graphics card:* decoding in hardware would feed the data of a hostile computer to a driver in the
  kernel. Encoding alone would only help with VP9, which some Intel chips can do and no AMD or NVIDIA card.
- *Printing at the viewer:* it worked only between two Windows computers and needs a signed printer driver, which the source of the original does not
  contain. Print into a PDF there, copy the file, and print it here.
- *Switching sides:* the controlled computer came back without a password, which would be a second way in, and somebody has to sit in front of it.
- *Permissions for each connection* in the window on the controlled computer: nobody sits there, and whoever knows the password has a terminal and
  can undo them. The viewer itself can only look on, or leave out the clipboard, the sound and the files.
- *Files and pictures for an iOS viewer:* the original only gave it text as well, and there is no app for iOS, because we have no Mac to build it.
- *Packages for other Linux systems:* a Debian package with systemd is the one way that is tried. For others there are the
  [files for their service managers](docs/DEPLOYMENT.md#other-ways-to-run-it-on-linux).

## Accepted risks

- Whoever has the password has the computer, as with SSH. On Linux he is root while there is neither a desktop nor a login screen.
- Whoever controls a computer can read its stored value for the password and what is typed on it, and a compromised remote computer
  sees what is on the clipboard of a viewer that is connected with the clipboard on.
- A flood from the owner's own address, or more new addresses than the listener can answer, can delay a login.
- An observer of the network sees that RustDesk is used, when, and how much.
- Until an expert has reviewed the cryptography, and until the current programs have been used on each system, the claims above rest
  on the work of this project alone.
