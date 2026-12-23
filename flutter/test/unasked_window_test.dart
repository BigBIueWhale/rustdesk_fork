import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_hbb/desktop/widgets/unasked_window.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  late List<MethodCall> calls;
  late bool isFocused;
  const channel = MethodChannel('window_manager');

  Future<UnaskedWindow> open(WidgetTester tester, TextEditingController text,
      FocusNode field, void Function() onPressed) async {
    calls = [];
    isFocused = false;
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(channel,
        (call) async {
      calls.add(call);
      return call.method == 'isFocused' ? isFocused : null;
    });
    addTearDown(() => tester.binding.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, null));
    final window = UnaskedWindow();
    await tester.pumpWidget(MaterialApp(
        home: window.around(Scaffold(
            body: Column(children: [
      TextField(controller: text, focusNode: field),
      TextButton(onPressed: onPressed, child: const Text('Accept')),
    ])))));
    return window;
  }

  /// What a person types who has not noticed that another window has the keyboard: name, Tab, password, Enter.
  Future<void> typeOn(WidgetTester tester) async {
    for (final key in [
      LogicalKeyboardKey.keyA,
      LogicalKeyboardKey.tab,
      LogicalKeyboardKey.keyB,
      LogicalKeyboardKey.space,
      LogicalKeyboardKey.tab,
      LogicalKeyboardKey.enter
    ]) {
      await tester.sendKeyEvent(key);
      await tester.pump();
    }
  }

  testWidgets('a window that comes unasked takes no key until a click',
      (tester) async {
    final text = TextEditingController(), field = FocusNode();
    var pressed = 0;
    final window = await open(tester, text, field, () => pressed++);
    // The owner has used the chat before and works in another program now.
    field.requestFocus();
    await tester.pump();
    expect(tester.testTextInput.hasAnyClients, isTrue);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    await tester.pump();

    await window.show(mayTakeKeyboard: true);
    expect(calls.last.method, 'showUnasked');
    expect(calls.last.arguments, {'mayTakeKeyboard': true});
    // The desktop gives it the keyboard.
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    window.onWindowFocus();
    await tester.pump();
    expect(field.hasFocus, isFalse);
    expect(tester.testTextInput.hasAnyClients, isFalse);
    await typeOn(tester);
    expect(field.hasFocus, isFalse);
    expect(pressed, 0);

    // One click is enough, also a very short one.
    await tester.tap(find.byType(TextField));
    await tester.pump();
    expect(field.hasFocus, isTrue);
    expect(tester.testTextInput.hasAnyClients, isTrue);
    await tester.tap(find.text('Accept'));
    expect(pressed, 1);
  }, variant: TargetPlatformVariant.only(TargetPlatform.linux));

  testWidgets('it takes keys again when the owner comes back to it himself',
      (tester) async {
    final field = FocusNode();
    final window =
        await open(tester, TextEditingController(), field, () {});
    await window.show(mayTakeKeyboard: true);
    window.onWindowFocus();
    expect(window.takesKeys, isFalse);
    window.onWindowBlur();
    window.onWindowFocus();
    expect(window.takesKeys, isTrue);
    field.requestFocus();
    await tester.pump();
    expect(field.hasFocus, isTrue);
  });

  testWidgets('nothing changes for an owner who is in the window already',
      (tester) async {
    final field = FocusNode();
    final window =
        await open(tester, TextEditingController(), field, () {});
    field.requestFocus();
    await tester.pump();
    isFocused = true;
    await window.show(mayTakeKeyboard: false);
    expect(calls.map((call) => call.method), ['isFocused']);
    expect(field.hasFocus, isTrue);
  });
}
