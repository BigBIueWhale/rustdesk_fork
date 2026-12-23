import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/common/widgets/proxy_dialog.dart';
import 'package:flutter_hbb/generated_bridge.dart' show ProxyChoice;
import 'package:flutter_rust_bridge/flutter_rust_bridge.dart' show FfiException;
import 'package:flutter_test/flutter_test.dart';

Future<(List<(String, String, String?)>, bool Function())> _open(WidgetTester tester, ProxyChoice current,
    {Object? Function()? failure}) async {
  final saved = <(String, String, String?)>[];
  var isOpen = true;
  await tester.pumpWidget(const SizedBox());
  await tester.pumpWidget(MaterialApp(
      home: Material(
          child: ProxyDialog(
    current: current,
    save: (address, user, password) async {
      final error = failure?.call();
      if (error != null) throw error;
      saved.add((address, user, password));
    },
    close: DialogClose(isCurrent: () => isOpen, complete: (_) => isOpen = false),
    translateText: (text) => text,
  ))));
  await tester.pumpAndSettle();
  return (saved, () => isOpen);
}

void main() {
  const direct = ProxyChoice(address: '', user: '', hasPassword: false);

  testWidgets('without a choice there is no proxy', (tester) async {
    final (saved, isOpen) = await _open(tester, direct);
    expect(find.byType(TextField), findsNothing);
    await tester.tap(find.text('OK'));
    await tester.pumpAndSettle();
    expect(saved, [('', '', '')]);
    expect(isOpen(), isFalse);
  });

  testWidgets('the kind and the address make one setting, and a mistake can be corrected', (tester) async {
    Object? error = const FfiException('RESULT_ERROR', 'the settings of the proxy are not valid\ntrace');
    final (saved, isOpen) = await _open(tester, direct, failure: () => error);
    await tester.tap(find.text('HTTP CONNECT'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField).at(0), ' proxy.example:3128 ');
    await tester.enterText(find.byType(TextField).at(1), 'me');
    await tester.enterText(find.byType(TextField).at(2), ' secret ');
    await tester.tap(find.text('OK'));
    await tester.pumpAndSettle();
    expect(find.text('the settings of the proxy are not valid'), findsOneWidget);
    expect(isOpen(), isTrue);
    error = null;
    await tester.tap(find.text('OK'));
    await tester.pumpAndSettle();
    expect(saved, [('http://proxy.example:3128', 'me', ' secret ')]);
  });

  testWidgets('a saved password stays, and is never shown', (tester) async {
    const current = ProxyChoice(address: 'socks5://gate.example:1080', user: 'me', hasPassword: true);
    final (saved, _) = await _open(tester, current);
    expect(find.text('gate.example:1080'), findsOneWidget);
    expect(find.text('Leave it empty to keep the saved one'), findsOneWidget);
    await tester.tap(find.text('OK'));
    await tester.pumpAndSettle();
    expect(saved, [('socks5://gate.example:1080', 'me', null)]);
  });

  testWidgets('for another proxy the password is asked for once', (tester) async {
    const current = ProxyChoice(address: 'socks5://gate.example:1080', user: 'me', hasPassword: true);
    const question = 'Enter the password again. Without one, press OK once more.';
    Object? error = const FfiException('RESULT_ERROR', '$question\ntrace');
    final (saved, isOpen) = await _open(tester, current, failure: () => error);
    await tester.enterText(find.byType(TextField).at(0), 'other.example:1080');
    await tester.tap(find.text('OK'));
    await tester.pumpAndSettle();
    expect(find.text(question), findsOneWidget);
    expect(saved, isEmpty);
    expect(isOpen(), isTrue);
    // Back to the former one: its password is still there.
    await tester.enterText(find.byType(TextField).at(0), 'gate.example:1080');
    error = null;
    await tester.tap(find.text('OK'));
    await tester.pumpAndSettle();
    expect(saved, [('socks5://gate.example:1080', 'me', null)]);
  });

  testWidgets('a proxy without a password can be chosen', (tester) async {
    const current = ProxyChoice(address: 'socks5://gate.example:1080', user: 'me', hasPassword: true);
    Object? error = const FfiException(
        'RESULT_ERROR', 'Enter the password again. Without one, press OK once more.\ntrace');
    final (saved, _) = await _open(tester, current, failure: () => error);
    await tester.enterText(find.byType(TextField).at(0), 'other.example:1080');
    await tester.tap(find.text('OK'));
    await tester.pumpAndSettle();
    error = null;
    await tester.tap(find.text('OK'));
    await tester.pumpAndSettle();
    expect(saved, [('socks5://other.example:1080', 'me', '')]);
  });
}
