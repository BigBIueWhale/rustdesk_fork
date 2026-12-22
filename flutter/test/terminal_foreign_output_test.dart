import 'dart:convert';
import 'dart:io';
import 'dart:math';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:xterm/xterm.dart';

Terminal _terminal({int lines = 100}) =>
    Terminal(maxLines: lines)..resize(20, 5);

String _line(Terminal terminal, int index) =>
    terminal.buffer.lines[index].toString();

/// What programs of every day send, whole and for the mutations below.
const _samples = [
  // vim
  '\x1b[?1049h\x1b[22;0;0t\x1b[>4;2m\x1b[?1h\x1b=\x1b[?2004h\x1b[1;24r\x1b[?12h\x1b[?12l\x1b[22;2t',
  '\x1b[27m\x1b[23m\x1b[29m\x1b[m\x1b[H\x1b[2J\x1b[?25l\x1b[24;1H"file" 12L, 345B\x1b[2;1H\x1b[94m~\x1b[3;1H~',
  '\x1b[1;1H\x1b[L\x1b[1;24r\x1b[3;18r\x1b[18;1H\n\n\x1b[1;24r\x1b[6n\x1b[>c\x1bP+q436f\x1b\\\x1b[?1049l\x1b[23;0;0t',
  // less, man, git
  '\x1b[?1h\x1b=\r\x1b[1mNAME\x1b[0m\x1b[K\r\n\x1b[7mfile.txt lines 1-23\x1b[27m\x1b[K\r\x1bM\x1b[1;1H\x1b[K\x1b[24;1H',
  '\x1b[33mcommit\x1b[m\x1b[1;36mHEAD -> \x1b[m\x1b[31m-old\x1b[m\r\n\x1b[32m+new\x1b[m\r\n',
  // htop, tmux, mc, dialog
  '\x1b(B\x1b[m\x1b[4l\x1b[?7h\x1b[?1000h\x1b[30m\x1b[46m  PID USER\x1b[4;1H\x1b[39;49m\x1b[32m\x1b[15b\x1b[J\x1b[12d\x1b[5G',
  '\x1b[1;23r\x1b[2;40r\x1b[S\x1b[3T\x1b[4M\x1b[2P\x1b[3@\x1b[7X\x1b(0lqqqk\x1b(B\x0ex\x0f\x1b)0\x1b[1K\x1b[1J\x1b7\x1b8',
  '\x1b[30;43m 0:sh* \x1b[24;60H"host" 12:00\x1b(B\x1b[m\x1b[?1006;1000l\x1b[?25h\x1b[!p\x1b[?3;4l\x1b[3g\x1bH',
  // colors, wide characters, long lines, progress bars
  '\x1b[38;5;196m\x1b[48;2;1;2;3mx\x1b[38;2;255;0;128;48;5;17my\x1b[0m\x1b[4:3m\x1b[58;5;1m',
  '中文字符 한글 日本語 e\u0301 👩\u200d👩 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
  '\r[#####     ] 50%\x1b[K\r\x1b[0;100r\x1b[24;0f\x1b]0;title\x07\x1b]8;;http://a\x1b\\link\x1b]8;;\x1b\\\t\ttab\b\b\x07',
];

void main() {
  test('unfinished and impossible colors are ignored', () {
    final terminal = _terminal();
    for (final sequence in ['38', '48', '38;5', '38;2;1;2', '38;5;300', '48;2;1;256;3']) {
      terminal.write('\x1b[${sequence}m');
      expect(terminal.cursor.foreground, 0, reason: sequence);
      expect(terminal.cursor.background, 0, reason: sequence);
    }
    terminal.write('\x1b[1;38;5;196;4m');
    expect(terminal.cursor.foreground, 196 | CellColor.palette);
    expect(terminal.cursor.isBold && terminal.cursor.isUnderline, isTrue);
    terminal.write('\x1b[48;2;1;2;3m');
    expect(terminal.cursor.background, 0x010203 | CellColor.rgb);
  });

  test('a cursor saved in a larger view stays inside a smaller one', () {
    final terminal = _terminal()..write('\x1b[5;20H\x1b7');
    terminal.resize(10, 2);
    terminal.write('\x1b8x');
    expect(terminal.buffer.cursorY, 1);
  });

  test('output of a full terminal keeps its order when the view changes', () {
    final terminal = _terminal(lines: 30);
    for (var i = 0; i < 73; i++) {
      terminal.write('line $i\r\n');
    }
    for (final width in [30, 1, 40]) {
      terminal.resize(width, 5);
      expect(terminal.buffer.height, lessThanOrEqualTo(30));
    }
    expect(terminal.buffer.getText().replaceAll('\n', ''), endsWith('line 71line 72'));
  });

  test('lines can move after they were scrolled in a region', () {
    final terminal = _terminal()
      ..write('1\r\n2\r\n3\r\n4\r\n5\x1b[2;5r\x1b[S\x1b[1;2r\x1b[2;1H\n');
    expect([for (var i = 0; i < 6; i++) _line(terminal, i)], ['1', '3', '', '4', '5', '']);
  });

  test('reset gives the tab stops back', () {
    final terminal = _terminal()..write('\x1b[3g\r\x1b[8C\x1bH\x1b[8C\x1bH\r\ta\tb');
    expect(terminal.buffer.cursorX, 17);
  });

  test('a wide character does not begin in the last column', () {
    final terminal = _terminal()..write('${'a' * 19}中b');
    expect([_line(terminal, 0), _line(terminal, 1)], ['a' * 19, '中b']);
  });

  test('sequences for other terminals neither show nor act', () {
    final terminal = _terminal()
      ..write('\x1b[>4;2m\x1b[?1;1;0S\x1b[2 q\x1bP+q5463\x1b\\\x1b_Gi=1;AAAA\x1b\\ok')
      ..write('\x1b]52;c;${'A' * 100000}\x07 still')
      ..write('\x1b[8;60000;60000t');
    expect(_line(terminal, 0), 'ok still');
    expect(terminal.cursor.attrs, 0);
    expect([terminal.viewWidth, terminal.viewHeight], [20, 5]);
  });

  test('a program that asks for the cursor position gets it', () {
    final terminal = _terminal();
    final answers = <String>[];
    terminal.onOutput = answers.add;
    terminal.write('\x1b[3;4H\x1b[6n\x1b[2H\x1b[6n');
    expect(answers, ['\x1b[3;4R', '\x1b[2;1R']);
  });

  testWidgets('random and mutated output cannot break the terminal',
      (tester) async {
    // FUZZ_SECONDS=60 for a long run.
    final time =
        Duration(seconds: int.parse(Platform.environment['FUZZ_SECONDS'] ?? '10'));
    final random = Random(20261222);
    final terminal = Terminal(maxLines: 200);
    addTearDown(tester.view.reset);
    tester.view.devicePixelRatio = 1;
    await tester.pumpWidget(MaterialApp(home: TerminalView(terminal)));

    int character() => switch (random.nextInt(8)) {
          0 => 0x1b,
          1 => 0x5b,
          2 => 0x30 + random.nextInt(12),
          3 => random.nextInt(0x20),
          4 => 0x40 + random.nextInt(0x3f),
          5 => 0x4e00 + random.nextInt(0x100),
          6 => 0x1f600 + random.nextInt(0x40),
          _ => random.nextInt(0xd800),
        };
    String sample() {
      final runes = _samples[random.nextInt(_samples.length)].runes.toList();
      for (var i = random.nextInt(8); i > 0 && runes.isNotEmpty; i--) {
        final at = random.nextInt(runes.length);
        switch (random.nextInt(5)) {
          case 0:
            runes[at] = character();
          case 1:
            runes.removeAt(at);
          case 2:
            runes.insert(at, character());
          case 3:
            runes.insertAll(at, ('9' * (1 + random.nextInt(30))).runes);
          case 4:
            runes.removeRange(at, runes.length);
        }
      }
      return String.fromCharCodes(runes);
    }

    final clock = Stopwatch()..start();
    var rounds = 0;
    var characters = 0;
    while (clock.elapsed < time) {
      rounds++;
      final output = random.nextInt(3) == 0
          ? String.fromCharCodes(List.generate(random.nextInt(400), (_) => character()))
          : [for (var i = random.nextInt(12); i >= 0; i--) sample()].join();
      characters += output.length;
      final write = Stopwatch()..start();
      terminal.write(output);
      expect(write.elapsed, lessThan(const Duration(seconds: 2)),
          reason: 'round $rounds: ${jsonEncode(output)}');

      final buffer = terminal.buffer;
      expect(buffer.height, inInclusiveRange(terminal.viewHeight, 200));
      expect(buffer.cursorY, inInclusiveRange(0, terminal.viewHeight - 1));
      for (var i = 0; i < buffer.height; i++) {
        expect(buffer.lines[i].attached && buffer.lines[i].index == i, isTrue,
            reason: 'line $i, round $rounds: ${jsonEncode(output)}');
      }
      if (random.nextInt(6) == 0) {
        tester.view.physicalSize = Size(
            20.0 + random.nextInt(900), 20.0 + random.nextInt(500));
      }
      await tester.pump();
      expect(tester.takeException(), isNull,
          reason: 'round $rounds: ${jsonEncode(output)}');
    }
    debugPrint('$rounds rounds, $characters characters');
  });
}
