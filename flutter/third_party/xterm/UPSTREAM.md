# Vendored xterm

The runtime library, `pubspec.yaml` and MIT `LICENSE` were copied from the
repository's authenticated offline Pub cache for xterm 4.0.0. Its declared
publisher archive SHA-256, also recorded in the former Flutter lockfile, is
`168dfedca77cba33fdb6f52e2cd001e9fde216e398e89335c19b524bb22da3a2`.
The upstream project is <https://github.com/TerminalStudio/xterm.dart>.

The 79 imported files total 344,565 bytes. Their complete path/size/SHA-256
inventory before local changes is retained in
`.harness-state/verifier-vm/xterm-source-import-baeef78c.json` at the repository
root. Our changes since then:

- `zmodem.dart`, which receives files that a program sends through the terminal, is gone with its package. Nothing used it.
- `Terminal` has one parser and `resetOutputParser()`, which discards an
  unfinished sequence without touching the screen.
- `core/escape/parser.dart` reads the output once, one character after the other,
  in the states of a DEC terminal. Upstream kept an unfinished sequence and read
  it again with every chunk. Numbers end at 65535, a title at 4096 characters.
  Strings, prefixes and intermediates of sequences that this terminal does not
  know are skipped. A program cannot resize the view.
- Impossible colors are ignored, a restored cursor stays in the view, an erasure
  or insertion of nothing does nothing, a repeat ends at one screen, and a reflow
  keeps no more lines than the buffer can hold.
- The line list keeps the owner and the place of a line when lines are copied,
  trimmed or replaced. Upstream lost them, and then threw or mixed up the order.
- Tab stops can be set, the cursor position is reported from 1, and a wide
  character does not begin in the last column.
- `ui/custom_text_edit.dart` remembers what it has sent of the system's text field
  and empties that field in a pause. Upstream emptied it after each letter and
  sent its whole text with the next one, so fast typing doubled letters, and
  words of an input method came several times. It also names the window of the
  field. Upstream does not, and Flutter for Windows then gives no letters.
- `paste()` leaves out control characters other than tab and line breaks, because
  a text with the end of a bracketed paste in it ran commands. Without that mode
  `confirmLines` is asked before a text with line breaks is sent. What an input
  method inserts with a control character or a line break is a paste, too, unless
  it is the word that was being composed and the Enter key that ends it.
- Ctrl+A reaches the program, and Ctrl+Shift+A marks everything. Ctrl+Shift+V pastes like Ctrl+V.
- `utils/debugger*.dart` and `utils/byte_consumer.dart`, which nothing uses, are
  gone. Four key-table lines lost their trailing whitespace.

`flutter/test/terminal_foreign_output_test.dart` covers this, with random and
mutated output; `FUZZ_SECONDS=60` makes a long run of it.
`flutter/test/terminal_typing_test.dart` covers the typing, and
`flutter/test/terminal_paste_test.dart` the pasting.

The application's unconditional path dependency selects this reviewed source.
Keep the license, provenance and parser-lifetime behavior when updating it, and
run the focused terminal tests against any replacement.
