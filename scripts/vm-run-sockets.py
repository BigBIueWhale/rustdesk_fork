#!/usr/bin/env python3
"""Refuse a VM run when one of its own processes has a network listener.

Other programs open and close ports on this host at any time, so a change in the host's listener
list says nothing about a run. This check asks who owns each socket instead: a socket belongs to
the run when a process of the run has a descriptor for it.

A process belongs to the run when it descends from the launcher, or when it still has the open
file that owns the launcher's exclusive run lock. Children inherit that file, so the second rule
also finds a process whose parent has exited.

A listening TCP socket and every bound UDP socket is a violation, on any address: QEMU connects out
over TCP only, and everything else in a run uses Unix sockets. A process of the run whose sockets
cannot be read is a violation too.

This is a sample, and the launcher repeats it for as long as the VM runs. It cannot see a socket
that opens and closes between two samples, or one that exists only in a message in transit.
"""

import argparse
import os
from pathlib import Path
import sys
import time

TCP_LISTEN = '0A'
ATTEMPTS = 50
GONE = (FileNotFoundError, ProcessLookupError)


def process_fields(pid):
    # The parenthesized name may contain anything; the fixed fields follow its last ')'.
    return Path(f'/proc/{pid}/stat').read_text(errors='replace').rpartition(')')[2].split()


def processes():
    """Map every live process to its parent and start time. The start time tells a reused PID apart."""
    found = {}
    for name in os.listdir('/proc'):
        if name.isdigit():
            try:
                fields = process_fields(name)
            except GONE:
                continue
            if fields[0] not in ('Z', 'X'):
                found[int(name)] = (int(fields[1]), int(fields[19]))
    return found


def is_live(pid, start):
    try:
        fields = process_fields(pid)
    except GONE:
        return False
    # An exiting process (PF_EXITING) loses its descriptors and namespaces before it becomes a zombie.
    return fields[0] not in ('Z', 'X') and not int(fields[6]) & 4 and int(fields[19]) == start


def owns_lock(pid, path, name):
    """Whether a process has the open file that owns the exclusive lock on the directory `path`."""
    try:
        entries = os.listdir(f'/proc/{pid}/fd')
    except (*GONE, PermissionError):
        # Not ours, as far as anybody can tell: descendants are found without this rule.
        return False
    for entry in entries:
        try:
            if os.readlink(f'/proc/{pid}/fd/{entry}') != path:
                continue
            lines = Path(f'/proc/{pid}/fdinfo/{entry}').read_text().splitlines()
        except (*GONE, PermissionError):
            continue  # closed during the scan; the others still count
        if any(line.startswith('lock:') and {'FLOCK', 'WRITE', name} <= set(line.split()) for line in lines):
            return True
    return False


def members(launcher, lock):
    """Return the live processes of the run as (PID, start time)."""
    known = processes()
    if launcher not in known:
        raise ValueError('the launcher of this run is gone')
    metadata = os.stat(lock, follow_symlinks=False)
    name = f'{os.major(metadata.st_dev):02x}:{os.minor(metadata.st_dev):02x}:{metadata.st_ino}'
    path = os.path.realpath(lock)
    if not owns_lock(launcher, path, name):
        raise ValueError('the launcher does not hold its run lock')
    own = {pid for pid in known if owns_lock(pid, path, name)}
    while grown := {pid for pid, (parent, _) in known.items() if parent in own} - own:
        own |= grown
    return {(pid, known[pid][1]) for pid in own}


def sockets(pid, start):
    """Return the socket inodes and the network namespace of one process, or None if it is gone."""
    for _ in range(ATTEMPTS):
        try:
            namespace = os.readlink(f'/proc/{pid}/ns/net')
            inodes = set()
            for entry in os.listdir(f'/proc/{pid}/fd'):
                try:
                    link = os.readlink(f'/proc/{pid}/fd/{entry}')
                except FileNotFoundError:
                    continue  # closed since the listing, or the process is gone, which is checked below
                if link.startswith('socket:['):
                    inodes.add(int(link[8:-1]))
            return (inodes, namespace) if is_live(pid, start) else None
        except (*GONE, PermissionError):
            if not is_live(pid, start):
                return None
            time.sleep(0.01)
    raise ValueError(f'the sockets of process {pid} of this run cannot be read')


def address(text):
    host, port = text.split(':')
    words = [bytes.fromhex(host[index:index + 8])[::-1] for index in range(0, len(host), 8)]
    if len(words) == 1:
        return '.'.join(map(str, words[0])) + f':{int(port, 16)}'
    digits = b''.join(words).hex()
    return '[' + ':'.join(digits[index:index + 4] for index in range(0, 32, 4)) + f']:{int(port, 16)}'


def endpoints(protocol, table):
    """Map the inode of every listening TCP or bound UDP socket in a /proc/net table to its address."""
    found = {}
    for line in table.splitlines()[1:]:
        fields = line.split()
        if protocol.startswith('udp') or fields[3] == TCP_LISTEN:
            found[int(fields[9])] = f'{protocol} {address(fields[1])}'
    return found


def listeners(pid):
    """Return the listeners in the network namespace of `pid`."""
    found = {}
    for protocol in ('tcp', 'tcp6', 'udp', 'udp6'):
        try:
            table = Path(f'/proc/{pid}/net/{protocol}').read_text()
        except FileNotFoundError:
            if protocol.endswith('6') and Path(f'/proc/{pid}/net/tcp').exists():
                continue  # the kernel runs without IPv6
            raise
        found.update(endpoints(protocol, table))
    found.pop(0, None)  # sockets that no descriptor owns any more
    return found


def violations(launcher, lock):
    read = {}
    # A process can start while the others are read, so repeat until a pass finds nobody new.
    for _ in range(ATTEMPTS):
        fresh = members(launcher, lock) - read.keys()
        if not fresh:
            break
        for pid, start in fresh:
            read[pid, start] = sockets(pid, start)
    else:
        raise ValueError('processes of this run keep appearing')
    # The tables come after the descriptors: a socket that began to listen meanwhile is in them.
    found = listeners('self')
    seen = {os.readlink('/proc/self/ns/net')}
    owners = {}
    for (pid, start), state in read.items():
        if state is None:
            continue
        inodes, namespace = state
        for inode in inodes:
            owners.setdefault(inode, set()).add(pid)
        if namespace not in seen:
            try:
                found.update(listeners(pid))
                seen.add(namespace)
            except GONE:
                if is_live(pid, start):
                    raise
    return sorted(f'process {pid} of this run owns {found[inode]}'
                  for inode in owners.keys() & found.keys() for pid in owners[inode])


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--launcher', type=int, required=True)
    parser.add_argument('--lock', required=True, help='directory whose exclusive lock the launcher holds')
    args = parser.parse_args()
    try:
        found = violations(args.launcher, args.lock)
    except (OSError, ValueError, IndexError) as error:
        sys.exit(f'VM run sockets: cannot be checked: {error}')
    if found:
        sys.exit('VM run sockets: ' + '; '.join(found))


if __name__ == '__main__':
    main()
