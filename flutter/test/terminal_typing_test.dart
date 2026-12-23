import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:xterm/xterm.dart';

/// The text field of the system. It empties itself only when [carryOut] is called, and the terminal hears of that only
/// with [answer], as if the system had been busy.
class _SystemField {
  _SystemField(this.tester) {
    tester.binding.defaultBinaryMessenger
        .setMockMethodCallHandler(SystemChannels.textInput, _call);
  }

  final WidgetTester tester;
  final _orders = <(TextEditingValue, Completer<void>)>[];
  final _answers = <Completer<void>>[];
  int _client = 0;
  String text = '';

  Future<void> _call(MethodCall call) {
    if (call.method == 'TextInput.setClient') {
      final [client, configuration as Map] = call.arguments as List;
      // As Windows does.
      if (configuration['viewId'] == null) {
        throw PlatformException(code: 'Bad Arguments', message: 'Could not set client, view ID is null.');
      }
      _client = client as int;
    } else if (call.method == 'TextInput.setEditingState') {
      final order = Completer<void>();
      _orders.add((
        TextEditingValue.fromJSON(call.arguments as Map<String, dynamic>),
        order
      ));
      return order.future;
    }
    return Future.value();
  }

  bool get hasOrder => _orders.isNotEmpty;
  bool get hasAnswer => _answers.isNotEmpty;

  void carryOut() {
    final (value, order) = _orders.removeAt(0);
    text = value.text;
    _answers.add(order);
  }

  Future<void> answer() async {
    _answers.removeAt(0).complete();
    await tester.pump();
  }

  Future<void> settle() async {
    while (hasOrder || hasAnswer) {
      if (hasOrder) carryOut();
      await answer();
    }
  }

  /// Longer than any pause between two letters of a fast typist.
  Future<void> pause() async {
    await tester.pump(const Duration(seconds: 1));
    await settle();
  }

  void change(String value, {int? composingFrom}) {
    text = value;
    final state = TextEditingValue(
      text: value,
      selection: TextSelection.collapsed(offset: value.length),
      composing: composingFrom == null
          ? TextRange.empty
          : TextRange(start: composingFrom, end: value.length),
    );
    tester.binding.defaultBinaryMessenger.handlePlatformMessage(
      SystemChannels.textInput.name,
      SystemChannels.textInput.codec.encodeMethodCall(MethodCall(
          'TextInputClient.updateEditingState', [_client, state.toJSON()])),
      (_) {},
    );
  }

  void type(String letters) => change(text + letters);

  /// Backspace of a keyboard on the screen, which sends no key.
  void erase() => change(text.substring(0, text.length - 1));
}

void main() {
  late List<String> sent;

  Future<_SystemField> open(WidgetTester tester, {bool phone = false}) async {
    sent = [];
    final field = _SystemField(tester);
    await tester.pumpWidget(MaterialApp(
      home: TerminalView(
        Terminal()..onOutput = sent.add,
        autofocus: true,
        deleteDetection: phone,
      ),
    ));
    await tester.pump();
    await field.settle();
    return field;
  }

  /// What stands in the line of a shell after everything that was sent.
  String line() => '${sent.join().characters.fold(Characters.empty, (line, c) => c == '\x7f' ? line.skipLast(1) : line + c.characters)}';

  testWidgets('a letter counts once, however late the system empties its field',
      (tester) async {
    final field = await open(tester);
    field.type('a');
    field.type('b');
    await tester.pump(const Duration(seconds: 1));
    field.type('b');
    await field.pause();
    field.type('b');
    expect(sent, ['a', 'b', 'b', 'b']);
  });

  testWidgets('nothing is lost or doubled in any order of events',
      (tester) async {
    // Each step types the next letter, lets time pass, or lets the system take one step.
    final field = await open(tester);
    for (final word in ['lll', 'aba']) {
      for (var order = 0; order < 4 * 4 * 4 * 4 * 4 * 4; order++) {
        sent.clear();
        var typed = 0;
        for (var rest = order, i = 0; i < 6; i++, rest ~/= 4) {
          switch (rest % 4) {
            case 0:
              if (typed < word.length) field.type(word[typed++]);
            case 1:
              await tester.pump(const Duration(milliseconds: 150));
            case 2:
              if (field.hasOrder) field.carryOut();
            case 3:
              if (field.hasAnswer) await field.answer();
          }
        }
        while (typed < word.length) {
          field.type(word[typed++]);
        }
        expect(sent.join(), word, reason: 'order $order');
        await field.pause();
      }
    }
  });

  testWidgets('an input method sends a word once', (tester) async {
    final field = await open(tester);
    field.change('n', composingFrom: 0);
    field.change('ni', composingFrom: 0);
    field.change('你');
    // Linux reports the end of the composition in up to three messages.
    field.change('你');
    field.change('你');
    expect(sent, ['你']);
    // The next word begins right away, as in Korean.
    field.change('你h', composingFrom: 1);
    await tester.pump(const Duration(seconds: 1));
    expect(field.hasOrder, isFalse, reason: 'it would end the composition');
    field.change('你好');
    expect(sent, ['你', '好']);
    await field.pause();
    // It may begin like the last one.
    field.type('a');
    await field.pause();
    field.change('about');
    expect(sent, ['你', '好', 'a', 'about']);
  });

  testWidgets('finished syllables do not wait for the end of the word',
      (tester) async {
    final field = await open(tester);
    field.change('안', composingFrom: 0);
    field.change('안ㄴ', composingFrom: 1);
    expect(sent, ['안']);
    field.change('안녕', composingFrom: 1);
    field.change('안녕');
    expect(sent, ['안', '녕']);
  });

  testWidgets('an accent changes the letter before it', (tester) async {
    final field = await open(tester);
    field.change('´', composingFrom: 0);
    field.change('é');
    field.type('e');
    // Vietnamese input methods delete the letter and commit another one.
    field.change('é');
    field.change('éê');
    expect(line(), 'éê');
  });

  testWidgets('Backspace of a phone', (tester) async {
    final field = await open(tester, phone: true);
    for (var i = 0; i < 2; i++) {
      field.type('l');
      field.type('l');
      field.type('x');
      field.erase();
      expect(line(), 'll');
      await field.pause();
      // Held down, with an empty field. It keeps something to delete.
      field.erase();
      field.erase();
      expect(line(), '');
      expect(field.text, '');
      await field.settle();
      expect(field.text, isNotEmpty);
    }
    field.type('ab');
    await field.pause();
    for (var i = 0; i < 2; i++) {
      field.erase();
      await field.settle();
    }
    expect(line(), '');
  });

  testWidgets('a keyboard that corrects a word replaces it', (tester) async {
    final field = await open(tester, phone: true);
    final before = field.text;
    for (final letter in ['t', 'e', 'h']) {
      field.type(letter);
    }
    field.change('${before}the ');
    expect(line(), 'the ');
    field.type('😀');
    field.change('${before}the 😁');
    expect(line(), 'the 😁');
  });

  testWidgets('a new keyboard begins with an empty field', (tester) async {
    final field = await open(tester);
    field.type('ab');
    FocusManager.instance.primaryFocus!.unfocus();
    await tester.pump();
    await tester.tap(find.byType(TerminalView));
    await tester.pump(const Duration(milliseconds: 500));
    field.carryOut();
    expect(field.text, '');
    field.type('ab');
    expect(line(), 'abab');
    await field.pause();
  });
}
