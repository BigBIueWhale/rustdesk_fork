# Wake a computer from afar

A computer that sleeps can be woken through its network, and some also after they were switched off. RustDesk sends the packet for it.
Whether the computer wakes is up to its network card, its BIOS and its system, so set them up and try it while you are still there.

The packet has to start in the same network. From far away, another of your computers that is awake there sends it for you: a small
server, a computer that is always on, or a phone with this app that you control. It needs RustDesk `hardened.7` or newer, and you need its
password.

## Set up the computer that is to be woken

Use a cable. Few cards wake a computer through Wi-Fi. A laptop usually has to be plugged in, and one with a dock has to be connected once with
the dock, because the dock has a network card of its own.

### BIOS or UEFI

The names differ. Look below "Power" or "Advanced":

- switch on *Wake on LAN*, *Power On By PCI-E* or *Resume by PCI-E Device*;
- switch off *ErP*, *EuP* or *Deep Sleep*. They cut the power of the network card.

### Windows

1. Open the device manager and the properties of the network card.
2. "Power Management": tick "Allow this device to wake the computer" and "Only allow a magic packet to wake the computer".
3. "Advanced", if it is there: set "Wake on Magic Packet" to "Enabled".

Let the computer **sleep or hibernate** instead of shutting it down. When Windows shuts down with "Fast Startup", it
[switches this off by itself](https://learn.microsoft.com/en-us/troubleshoot/windows-client/setup-upgrade-and-drivers/wake-on-lan-feature).
If it has to be off, switch "Fast Startup" off (Control Panel, Power Options, "Choose what the power buttons do"). Then it depends on the BIOS.

### Linux

`ip -br link` shows the name of the network card, here `eth0`.

```sh
sudo ethtool eth0 | grep Wake-on
```

`Supports Wake-on` needs a `g`, or the card cannot do it. `Wake-on: g` means that it is on, `d` that it is off. To switch it on for good:

- *NetworkManager* (most desktops). The first command shows the name of the connection:

  ```sh
  nmcli -f NAME,DEVICE connection show --active
  sudo nmcli connection modify "Wired connection 1" 802-3-ethernet.wake-on-lan magic
  sudo nmcli connection up "Wired connection 1"
  ```

- *Netplan* (Ubuntu Server): add `wakeonlan: true` to the network card in `/etc/netplan/`, then `sudo netplan apply`.
- Only until the next start, to try it: `sudo ethtool -s eth0 wol g`.

`sudo systemctl suspend` lets the computer sleep.

## Wake it

1. Connect to it once while it is awake. The viewer remembers its network cards.
2. Later, open the menu of the computer in the list and choose "Wake up".
3. Choose who sends the packet: a computer in its network that is awake, or "This computer" if you are in the same network yourself. This is
   remembered, and the next time one click is enough.

The viewer then waits for up to two minutes and connects as soon as the computer answers.

## If it does not wake

- **Look at its settings while it is awake:** page "Security", "Wake on LAN". Windows and Linux tell whether the network card is allowed
  to wake the computer. Nobody can read the BIOS from there.
- **Try it from the sleep first**, not after a shutdown. If only that works, the BIOS or "Fast Startup" is the reason.
- **"… needs a newer RustDesk":** update the computer that sends the packet.
- **It wakes and the viewer does not find it:** it may have got another address. Give it a fixed one in the router, or connect to it by a name.
- **It falls asleep again:** Windows and some desktops go back to sleep after a few minutes if nobody comes. Tick "Connect as soon as it
  answers".
- **The packet comes from another part of the network:** guest networks and VLANs do not pass it on. The computer that sends it has to be in the
  same one. A desktop in a container reaches only the network of the container, unless the container uses the one of its host.

## Is that safe?

The packet opens nothing and proves nothing; everybody in the network can send one. A computer sends it for you only after you have proved
its password, only into its own networks, and always the same packet. Nothing listens for it.
