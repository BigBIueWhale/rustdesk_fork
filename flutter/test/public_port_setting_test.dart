import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_hbb/common/widgets/public_port_setting.dart';
import 'package:flutter_hbb/generated_bridge.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  Future<List<int>> show(WidgetTester tester, PublicPort? port,
      Future<PublicPortChange?> Function(int) save,
      {PublicPort? then}) async {
    final saved = <int>[];
    await tester.pumpWidget(MaterialApp(
        home: Scaffold(
            body: PublicPortSetting(
                load: () async => saved.isEmpty ? port : then ?? port,
                save: (port) {
                  saved.add(port);
                  return save(port);
                },
                // Like the real one: what stands between the braces is put in.
                translate: (text) => text.replaceFirstMapped(
                    RegExp(r'\{(.*?)\}'), (match) => match[1]!),
                howToBecomeAdministrator: 'Ask somebody.'))));
    await tester.pump();
    return saved;
  }

  bool canApply(WidgetTester tester) =>
      tester.widget<ElevatedButton>(find.byType(ElevatedButton)).onPressed !=
      null;

  test('the port comes from the service', () {
    expect(PublicPort.decode(''), isNull);
    final port = PublicPort.decode('{"ports":[443,21118],"open":[21118]}')!;
    expect((port.chosen, port.former, port.isOpen), (443, 21118, false));
    final other = PublicPort.decode('{"ports":[443],"open":null}')!;
    expect((other.chosen, other.former, other.isOpen), (443, null, true));
    expect(['0', '65536', '', '-1'].map(parsePort), everyElement(isNull));
    expect(parsePort('65535'), 65535);
  });

  testWidgets('a port is sent once, and what became of it is said',
      (tester) async {
    final answer = Completer<PublicPortChange>();
    final saved = await show(
        tester, const PublicPort(21118), (_) => answer.future,
        then: const PublicPort(443, former: 21118));
    expect(find.text('21118'), findsOneWidget);
    expect(canApply(tester), isFalse, reason: 'nothing to change');
    for (final wrong in ['0', '70000', '']) {
      await tester.enterText(find.byType(TextField), wrong);
      await tester.pump();
      expect(canApply(tester), isFalse, reason: wrong);
    }
    await tester.enterText(find.byType(TextField), '443');
    await tester.pump();
    await tester.tap(find.byType(ElevatedButton));
    await tester.pump();
    expect(canApply(tester), isFalse, reason: 'somebody types a password');
    expect(find.byType(LinearProgressIndicator), findsOneWidget);
    answer.complete(PublicPortChange.Open);
    await tester.pumpAndSettle();
    expect(saved, [443]);
    expect(find.textContaining('Port 443 is open.'), findsOneWidget);
    expect(find.textContaining('Port 21118 stays open too'), findsOneWidget);
    // Once more, to close the former one.
    expect(canApply(tester), isTrue);
  });

  testWidgets('a port that does not open changes nothing', (tester) async {
    await show(tester, const PublicPort(21118),
        (_) async => PublicPortChange.Taken);
    await tester.enterText(find.byType(TextField), '443');
    await tester.pump();
    await tester.tap(find.byType(ElevatedButton));
    await tester.pumpAndSettle();
    expect(find.text('Not changed: another program uses port 443.'),
        findsOneWidget);
    expect(find.textContaining('stays open too'), findsNothing);
    expect(canApply(tester), isTrue, reason: 'it can be tried again');
  });

  testWidgets('whoever may not change it learns what to do', (tester) async {
    await show(tester, const PublicPort(21118),
        (_) async => PublicPortChange.Denied);
    await tester.enterText(find.byType(TextField), '443');
    await tester.pump();
    await tester.tap(find.byType(ElevatedButton));
    await tester.pump();
    expect(
        find.text('Only an administrator can change the port. Ask somebody.'),
        findsOneWidget);
    expect(canApply(tester), isTrue, reason: 'it can be tried again');
  });

  testWidgets('another window for administrators says what became of it',
      (tester) async {
    await show(tester, const PublicPort(21118), (_) async => null);
    await tester.enterText(find.byType(TextField), '443');
    await tester.pump();
    await tester.tap(find.byType(ElevatedButton));
    await tester.pumpAndSettle();
    expect(find.textContaining('443'), findsOneWidget, reason: 'the field');
    expect(canApply(tester), isTrue);
  });

  testWidgets('a window that outlived an update says so', (tester) async {
    var isGone = false;
    await tester.pumpWidget(MaterialApp(
        home: Scaffold(
            body: PublicPortSetting(
                load: () async => isGone ? null : const PublicPort(21118),
                save: (_) async {
                  isGone = true;
                  throw Exception('Connection reset by peer');
                },
                translate: (text) => text))));
    await tester.pump();
    await tester.enterText(find.byType(TextField), '443');
    await tester.pump();
    await tester.tap(find.byType(ElevatedButton));
    await tester.pumpAndSettle();
    expect(find.text('The port could not be changed.'), findsOneWidget);
    expect(find.textContaining('close this window and open it again'),
        findsOneWidget);
    expect(canApply(tester), isFalse);
  });

  testWidgets('without a service nothing can be changed', (tester) async {
    await show(tester, null, (_) async => PublicPortChange.Open);
    expect(find.textContaining('The service does not answer.'), findsOneWidget);
    expect(tester.widget<TextField>(find.byType(TextField)).enabled, isFalse);
  });
}
