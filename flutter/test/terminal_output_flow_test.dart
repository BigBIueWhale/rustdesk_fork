import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_hbb/models/model.dart';
import 'package:flutter_hbb/models/terminal_model.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:xterm/xterm.dart';

class _Parent implements FFI {
  @override
  String get id => '192.0.2.7';

  @override
  final terminalModels = <int, TerminalModel>{};

  int shown = 0;

  @override
  void terminalOutputShown(int cost) => shown += cost;

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnsupportedError('Unexpected access: ${invocation.memberName}');
}

void main() {
  testWidgets('a long output is written in slices and then reported',
      (tester) async {
    final parent = _Parent();
    final model = TerminalModel(parent, 7, sendInput: (_) async {});
    parent.terminalModels[7] = model;
    await tester.pumpWidget(MaterialApp(home: TerminalView(model.terminal)));
    await tester.pump();

    void event(Map<String, dynamic> evt) =>
        model.handleTerminalResponse({'terminal_id': 7, 'cost': 1024, ...evt});
    event({'type': 'opened', 'success': true});
    expect(parent.shown, 1024);

    // Every line has the characters that must not be torn apart.
    final text = [for (var i = 0; i < 60000; i++) '😀 $i\r\n'].join();
    final bytes = utf8.encode(text);
    event({'type': 'data', 'data': base64Encode(bytes), 'cost': bytes.length + 1024});
    event({'type': 'closed', 'exit_code': 3});
    expect(parent.shown, 2048, reason: 'the output is not written at once');

    while (parent.shown < bytes.length + 3 * 1024) {
      await tester.pump(const Duration(milliseconds: 1));
    }
    final lines = model.terminal.buffer.getText().trimRight().split('\n');
    expect(lines.sublist(lines.length - 3),
        ['😀 59999', '', 'Terminal closed with exit code: 3']);
    expect(lines[0].startsWith('😀 '), isTrue);
    expect(lines, isNot(contains(contains('\uFFFD'))));

    // Output that nobody will see any more must not hold up the host.
    event({'type': 'opened', 'success': true});
    event({'type': 'data', 'data': base64Encode(bytes), 'cost': bytes.length + 1024});
    expect(parent.shown, bytes.length + 4 * 1024);
    model.dispose();
    expect(parent.shown, 2 * bytes.length + 5 * 1024);
    event({'type': 'data', 'data': base64Encode(bytes), 'cost': bytes.length + 1024});
    expect(parent.shown, 3 * bytes.length + 6 * 1024);
  });
}
