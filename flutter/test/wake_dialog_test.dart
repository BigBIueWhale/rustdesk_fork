import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/common/widgets/overlay.dart';
import 'package:flutter_hbb/common/widgets/wake_dialog.dart';
import 'package:flutter_hbb/generated_bridge.dart';
import 'package:flutter_hbb/models/native_model.dart';
import 'package:flutter_hbb/models/peer_model.dart';
import 'package:flutter_rust_bridge/flutter_rust_bridge.dart' show FfiException;
import 'package:flutter_test/flutter_test.dart';

String _translate(String text) =>
    text.replaceFirstMapped(RegExp(r'\{(.*?)\}'), (match) => match[1]!);

/// The program behind the window. Whatever is not named here is not asked for, the list of recent
/// computers for example.
class _Program implements RustdeskImpl {
  _Program(this.helpers, {this.through = ''});

  final String helpers;
  final String through;
  final asked = <String>[];

  @override
  dynamic noSuchMethod(Invocation invocation) {
    final named = invocation.namedArguments;
    switch (invocation.memberName) {
      case #translate:
        return _translate(named[#name] as String);
      case #mainGetPeerOption:
        return Future.value(named[#key] == 'wake-through' ? through : '');
      case #mainWakeHelpers:
        return Future.value(helpers);
      case #mainComputerAnswers:
        return Future.value(false);
      case #mainWakeComputer:
        asked.add(named[#helper] as String);
        return Future.value(
            const WakeAnswer(outcome: WakeOutcome.HelperNotReached, reason: ''));
      default:
        throw StateError('Unexpected: ${invocation.memberName}');
    }
  }
}

class _Scene {
  _Scene(this.outcomes, {this.answersAfter, this.refusedAt, this.reason = ''});

  final List<WakeOutcome> outcomes;
  final String reason;

  /// So many calls get no answer. Null if nobody ever answers.
  final int? answersAfter;

  /// The proxy refuses the login at this call.
  final int? refusedAt;
  final log = <String>[];
  var calls = 0;
  var clicks = 0;

  Future<void> show(WidgetTester tester,
          {String? chosen,
          String? suggested,
          bool connects = true,
          bool? isReady}) =>
      tester.pumpWidget(MaterialApp(
          home: Scaffold(
              body: WakeDialog(
                  computer: '192.0.2.7',
                  name: 'office',
                  readiness: WakeReadiness(2, isReady),
                  helpers: const [
                    (id: '192.0.2.8', name: 'server'),
                    (id: '198.51.100.1', name: 'far')
                  ],
                  suggested: suggested,
                  chosen: chosen,
                  connects: connects,
                  wake: (helper, password, remember) async {
                    log.add('wake $helper "$password" $remember');
                    return WakeAnswer(
                        outcome: outcomes.removeAt(0), reason: reason);
                  },
                  answers: (byClick) async {
                    calls++;
                    if (byClick) clicks++;
                    if (calls == refusedAt) {
                      throw FfiException('RESULT_ERROR',
                          'The proxy {proxy:1} does not accept the user name and password.');
                    }
                    return answersAfter != null && calls > answersAfter!;
                  },
                  save: (helper, connects) async =>
                      log.add('save $helper $connects'),
                  connect: () => log.add('connect'),
                  close: () => log.add('close'),
                  // Like the real one: what stands between the braces is put in.
                  translate: _translate))));

  Future<void> press(WidgetTester tester, String text) async {
    await tester.tap(find.text(text));
    await tester.pump();
    await tester.pump();
  }
}

void main() {
  test('what is known comes as JSON', () {
    final known = WakeReadiness.decode('{"cards":2,"isReady":false}');
    expect((known.cards, known.isReady), (2, false));
    expect(WakeReadiness.decode('{"cards":0,"isReady":null}').isReady, isNull);
  });

  test('a computer is called by its name', () {
    Peer peer(Map<String, String> data) =>
        Peer.fromJson({'id': '192.0.2.7', ...data});
    expect(wakeName(peer({'alias': 'my office', 'hostname': 'pc-7'})),
        'my office');
    expect(wakeName(peer({'hostname': 'pc-7'})), 'pc-7 (192.0.2.7)');
    expect(wakeName(peer({})), '192.0.2.7');
  });

  group('without the list of recent computers', () {
    const helpers = '{"near":[{"id":"192.0.2.8","hostname":"server"}],'
        '"others":[{"id":"198.51.100.1","alias":"far"}]}';

    Future<_Program> open(WidgetTester tester, String through) async {
      final program = _Program(helpers, through: through);
      PlatformFFI.instance.ffiBind = program;
      final manager = OverlayDialogManager(translateText: (text) => text);
      final overlay = BlockableOverlayState();
      manager.setOverlayState(overlay);
      await tester.pumpWidget(MaterialApp(
          home: BlockableOverlay(
              state: overlay, underlying: const SizedBox.expand())));
      showWakeDialog(Peer.fromJson({'id': '192.0.2.7'}),
          const WakeReadiness(1, null), () {},
          dialogManager: manager);
      await tester.pumpAndSettle();
      return program;
    }

    testWidgets('the neighbour is suggested', (tester) async {
      final program = await open(tester, '');
      expect(find.text('server (192.0.2.8)'), findsOneWidget);
      await tester.tap(find.byType(DropdownButton<String>));
      await tester.pumpAndSettle();
      expect(find.text('far'), findsWidgets);
      expect(find.text('This computer'), findsWidgets);
      expect(program.asked, isEmpty);
    });

    testWidgets('the one from the last time is known', (tester) async {
      final program = await open(tester, '198.51.100.1');
      expect(program.asked, ['198.51.100.1']);
      expect(find.text('far cannot be reached. Is it awake?'), findsOneWidget);
    });
  });

  testWidgets('it says why no packet was sent', (tester) async {
    for (final (outcome, reason) in [
      (WakeOutcome.Failed, 'All places are taken.'),
      (WakeOutcome.PasswordNeeded, 'The password may have been changed.'),
    ]) {
      final scene = _Scene([outcome], reason: reason);
      await scene.show(tester, chosen: '192.0.2.8');
      await tester.pump();
      expect(find.text('The packet was not sent. $reason'), findsOneWidget);
      expect(find.byType(TextField),
          outcome == WakeOutcome.PasswordNeeded ? findsOneWidget : findsNothing);
      await tester.pumpWidget(const SizedBox());
    }
  });

  testWidgets('the first time it asks, and then connects', (tester) async {
    final scene = _Scene([WakeOutcome.Sent], answersAfter: 2);
    await scene.show(tester, suggested: '192.0.2.8');
    expect(scene.log, isEmpty, reason: 'nothing is sent before the click');
    expect(find.text('server'), findsOneWidget, reason: 'the neighbour');
    await scene.press(tester, 'Wake up');
    expect(scene.log, ['wake 192.0.2.8 "" true', 'save 192.0.2.8 true']);
    expect(find.text('Waiting for office…'), findsOneWidget);
    await tester.pump(const Duration(seconds: 2));
    expect(scene.log, hasLength(2));
    await tester.pump(const Duration(seconds: 2));
    expect(scene.log.sublist(2), ['close', 'connect']);
  });

  testWidgets('the next time one click is enough', (tester) async {
    final scene = _Scene([WakeOutcome.Sent], answersAfter: 1);
    await scene.show(tester, chosen: '', connects: false);
    await tester.pump();
    expect(scene.log, ['wake  "" true', 'save  false']);
    await tester.pump(const Duration(seconds: 2));
    await tester.pump();
    expect(find.text('office is awake.'), findsOneWidget);
    expect(scene.log, hasLength(2), reason: 'no session was wanted');
  });

  testWidgets('a computer that is awake needs no packet', (tester) async {
    final scene = _Scene([], answersAfter: 0);
    await scene.show(tester, chosen: '192.0.2.8');
    await tester.pump();
    expect(scene.log, ['close', 'connect']);
  });

  testWidgets('a helper that wants its password gets it', (tester) async {
    final scene =
        _Scene([WakeOutcome.PasswordNeeded, WakeOutcome.HelperTooOld]);
    await scene.show(tester, chosen: '192.0.2.8');
    await tester.pump();
    expect(find.text('Enter the password of server.'), findsOneWidget);
    await tester.enterText(find.byType(TextField), 'secret');
    await scene.press(tester, 'Wake up');
    expect(scene.log.last, 'wake 192.0.2.8 "secret" true');
    expect(find.text('server needs a newer RustDesk for this.'), findsOneWidget);
    expect(scene.log.any((line) => line.startsWith('save')), isFalse);
  });

  testWidgets('after two minutes it says what was tried', (tester) async {
    final scene = _Scene([WakeOutcome.Sent, WakeOutcome.Sent]);
    await scene.show(tester, chosen: '192.0.2.8', isReady: false);
    await tester.pump();
    for (var second = 0; second < 118; second += 2) {
      await tester.pump(const Duration(seconds: 2));
      expect(find.text('Waiting for office…'), findsOneWidget);
    }
    await tester.pump(const Duration(seconds: 2));
    expect(
        find.text('office did not answer for two minutes.'), findsOneWidget);
    expect(find.text('The packet was sent by: server'), findsOneWidget);
    expect(find.text('Network cards named in it: 2'), findsOneWidget);
    expect(find.text('Address that was called: 192.0.2.7'), findsOneWidget);
    expect(find.textContaining('has another address now'), findsOneWidget);
    expect(find.textContaining('was not allowed to wake it'), findsOneWidget);
    await scene.press(tester, 'Change');
    expect(find.byType(DropdownButton<String>), findsOneWidget);
    await scene.press(tester, 'Wake up');
    expect(find.text('Waiting for office…'), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 10));
  });

  testWidgets('it stops asking when the proxy refuses the login',
      (tester) async {
    final scene = _Scene([WakeOutcome.Sent, WakeOutcome.Sent], refusedAt: 3);
    await scene.show(tester, chosen: '192.0.2.8');
    await tester.pump();
    expect(find.text('Waiting for office…'), findsOneWidget);
    await tester.pump(const Duration(seconds: 2));
    await tester.pump(const Duration(seconds: 2));
    expect(
        find.text(
            'The proxy proxy:1 does not accept the user name and password.'),
        findsOneWidget);
    await tester.pump(const Duration(minutes: 3));
    expect((scene.calls, scene.clicks), (3, 1));
    // The user tries it once more.
    await scene.press(tester, 'Wake up');
    expect((scene.calls, scene.clicks), (4, 2));
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 10));
  });

  testWidgets('closing ends the waiting', (tester) async {
    final scene = _Scene([WakeOutcome.Sent], answersAfter: 2);
    await scene.show(tester, chosen: '192.0.2.8');
    await tester.pump();
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 10));
    expect(scene.log.contains('connect'), isFalse);
  });
}
