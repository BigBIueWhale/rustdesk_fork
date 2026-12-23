import 'package:flutter/services.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  const channel = MethodChannel('window_manager');

  /// What the main window is told when it has a question while it is hidden or not.
  Future<List<String>> ask(WidgetTester tester, {required bool isVisible}) async {
    final calls = <String>[];
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(channel, (call) async {
      calls.add(call.method);
      if (call.method == 'isVisible') return isVisible;
      return call.method.startsWith('is') ? false : null;
    });
    addTearDown(() => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(channel, null));
    await tester.runAsync(mainWindowAsks);
    return calls;
  }

  testWidgets('on Linux, a question in the hidden main window is seen', (tester) async {
    final calls = await ask(tester, isVisible: false);
    expect(calls, containsAllInOrder(['isVisible', 'show', 'focus']));
  });

  testWidgets('a visible main window comes forward without the keyboard', (tester) async {
    final calls = await ask(tester, isVisible: true);
    expect(calls, contains('showUnasked'));
    expect(calls, isNot(contains('focus')));
  });
}
