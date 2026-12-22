"""The description (EDID) of the monitor that a computer without one pretends to have.

The usual sizes up to 3840x2160, with 1920x1080 as the one to begin with. `build.py` puts it into the package.
"""


def _timing(clock, width, blank_x, front_x, sync_x, height, blank_y, front_y, sync_y):
    """A detailed timing: the pixel clock in units of 10 kHz, then for each direction the size, the blanking,
    and in it the pause before the sync and its length. Both syncs are positive."""
    low, high = lambda value: value & 0xFF, lambda value: value >> 8
    return bytes([
        low(clock), high(clock), low(width), low(blank_x), high(width) << 4 | high(blank_x),
        low(height), low(blank_y), high(height) << 4 | high(blank_y), low(front_x), low(sync_x),
        (front_y & 15) << 4 | sync_y & 15, (front_x >> 8) << 6 | (sync_x >> 8) << 4 | (front_y >> 4) << 2 | sync_y >> 4,
        # 527 x 296 mm, about 93 dots per inch, so that no desktop enlarges its letters.
        527 & 0xFF, 296 & 0xFF, (527 >> 8) << 4 | 296 >> 8, 0, 0, 0x1E,
    ])


def _with_sum(block):
    return block + bytes([-sum(block) & 0xFF])


def edid():
    def text(kind, value):
        return bytes([0, 0, 0, kind, 0]) + (value.encode() + b"\n").ljust(13)

    def standard(width, ratio):  # At 60 Hz. The ratio: 0 is 16:10, 1 is 4:3, 2 is 5:4, 3 is 16:9.
        return bytes([width // 8 - 31, ratio << 6])

    name = 0
    for letter in "RDK":  # The maker, five bits for each letter.
        name = name << 5 | ord(letter) - 64
    base = b"\0\xff\xff\xff\xff\xff\xff\0" + name.to_bytes(2, "big") + (1).to_bytes(2, "little") + bytes(4)
    base += bytes([1, 36, 1, 3])  # Week, year since 1990, version 1.3.
    base += bytes([0x80, 53, 30, 120, 0x0A])  # Digital, 53 x 30 cm, gamma 2.2, colours, preferred timing first.
    base += bytes([0xEE, 0x91, 0xA3, 0x54, 0x4C, 0x99, 0x26, 0x0F, 0x50, 0x54])  # The colours of sRGB.
    base += bytes([0x21, 0x08, 0x00])  # 640x480, 800x600, 1024x768.
    for size in ((1280, 3), (1280, 0), (1280, 2), (1440, 0), (1600, 3), (1680, 0), (1920, 0)):
        base += standard(*size)
    base += bytes([1, 1])
    base += _timing(14850, 1920, 280, 88, 44, 1080, 45, 4, 5)
    base += _timing(24150, 2560, 160, 48, 32, 1440, 41, 3, 5)
    base += text(0xFC, "RustDesk")
    # 24 to 75 Hz, 15 to 90 kHz, at most 300 MHz.
    base += bytes([0, 0, 0, 0xFD, 0, 24, 75, 15, 90, 30, 0]) + b"\n" + b" " * 6
    base += bytes([1])

    # 1920x1080, 1280x720, and 3840x2160 with 30 Hz. For 60 Hz, the graphics card would have to talk to the monitor.
    video = bytes([0x40 | 3, 0x80 | 16, 4, 95])
    hdmi = bytes([0x60 | 7, 0x03, 0x0C, 0x00, 0x10, 0x00, 0x00, 60])  # Up to 300 MHz.
    blocks = video + hdmi
    more = bytes([2, 3, 4 + len(blocks), 0x00]) + blocks
    return _with_sum(base) + _with_sum(more.ljust(127, b"\0"))
