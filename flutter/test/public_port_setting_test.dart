import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_hbb/common/widgets/public_port_setting.dart';
import 'package:flutter_hbb/generated_bridge.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  Future<List<int>> show(WidgetTester tester, PublicPort? port,
      Future<PublicPortChange> Function(int) save) async {
    final saved = <int>[];
    await tester.pumpWidget(MaterialApp(
        home: Scaffold(
            body: PublicPortSetting(
                load: () async => port,
                save: (port) {
                  saved.add(port);
                  return save(port);
                },
                translate: (text) => text,
                howToBecomeAdministrator: 'Ask somebody.'))));
    await tester.pump();
    return saved;
  }

  bool canApply(WidgetTester tester) =>
      tester.widget<ElevatedButton>(find.byType(ElevatedButton)).onPressed !=
      null;

  test('the port comes from the service', () {
    expect(PublicPort.decode(''), isNull);
    final port = PublicPort.decode('{"wanted":443,"open":21118}')!;
    expect((port.wanted, port.open), (443, 21118));
    expect(PublicPort.decode('{"wanted":443,"open":null}')!.open, isNull);
    expect(['0', '65536', '', '-1'].map(parsePort), everyElement(isNull));
    expect(parsePort('65535'), 65535);
  });

  testWidgets('a port is sent once, and what became of it is said',
      (tester) async {
    final answer = Completer<PublicPortChange>();
    final saved = await show(
        tester, const PublicPort(21118, 21118), (_) => answer.future);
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
    answer.complete(PublicPortChange.Taken);
    await tester.pump();
    expect(saved, [443]);
    expect(find.textContaining('another program uses port 443'), findsOneWidget);
    expect(canApply(tester), isFalse, reason: 'it is saved');
  });

  testWidgets('whoever may not change it learns what to do', (tester) async {
    await show(tester, const PublicPort(21118, 21118),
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

  testWidgets('without a service nothing can be changed', (tester) async {
    await show(tester, null, (_) async => PublicPortChange.Open);
    expect(find.text('The service does not answer.'), findsOneWidget);
    expect(tester.widget<TextField>(find.byType(TextField)).enabled, isFalse);
  });
}
