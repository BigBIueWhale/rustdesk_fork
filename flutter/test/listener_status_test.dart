import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_hbb/desktop/pages/connection_page.dart';
import 'package:flutter_hbb/generated_bridge.dart';
import 'package:flutter_hbb/models/native_model.dart';
import 'package:flutter_test/flutter_test.dart';

const _reachable = 'Reachable on port 21118';
const _stopped = 'Not reachable — the service is not running';
const _unconfigured =
    'Not reachable — set a permanent password to open the port';
const _green = Color.fromARGB(255, 50, 190, 166);

Color? _indicatorColor(WidgetTester tester) {
  final indicator = tester.widget<Container>(find.descendant(
      of: find.byType(DirectListenerStatusWidget),
      matching: find.byWidgetPredicate((widget) =>
          widget is Container && widget.decoration is BoxDecoration)));
  return (indicator.decoration as BoxDecoration).color;
}

class _Binding implements RustdeskImpl {
  final keys = <String>[];
  String port = '{"ports":[21118],"open":[21118]}';
  String failedUpdate = '';
  final replies = <Completer<String>>[];

  @override
  String translate({required String name, required String locale, dynamic hint}) =>
      // Like the real one: what stands between the braces is put in.
      name.replaceFirstMapped(RegExp(r'\{(.*?)\}'), (match) => match[1]!);

  @override
  bool isIncomingOnly({dynamic hint}) => false;

  @override
  Future<String> mainGetCommon({required String key, dynamic hint}) {
    if (key == 'public-port') return Future.value(port);
    if (key == 'failed-update') return Future.value(failedUpdate);
    keys.add(key);
    final reply = Completer<String>();
    replies.add(reply);
    return reply.future;
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);

  Future<void> show(WidgetTester tester, {Key? key}) async {
    PlatformFFI.instance.ffiBind = this;
    await tester.binding.setSurfaceSize(const Size(1400, 800));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(body: DirectListenerStatusWidget(key: key)),
    ));
    await tester.pump(Duration.zero);
  }

  Future<void> reply(WidgetTester tester, int index, String value) async {
    replies[index].complete(value);
    await tester.pump();
    await tester.pump();
  }

  Future<void> fail(WidgetTester tester, int index) async {
    replies[index].completeError(StateError('status read failed'));
    await tester.pump();
    await tester.pump();
  }

  Future<void> drain(WidgetTester tester) async {
    await tester.pumpWidget(const SizedBox.shrink());
    for (var index = 0; index < replies.length; index++) {
      if (!replies[index].isCompleted) await reply(tester, index, 'false');
    }
    await tester.pump(const Duration(seconds: 3));
  }
}

void main() {
  testWidgets('listener waits for its first status before reporting configuration',
      (tester) async {
    final binding = _Binding();
    try {
      await binding.show(tester);
      expect(find.text(''), findsOneWidget);
      expect(find.text(_unconfigured), findsNothing);
      expect(find.text(_stopped), findsNothing);
      expect(find.text(_reachable), findsNothing);
      expect(_indicatorColor(tester), isNot(_green));
      await binding.reply(tester, 0, 'false');
      expect(find.text(''), findsOneWidget);
      await binding.reply(tester, 1, 'true');
      expect(find.text(_stopped), findsOneWidget);
    } finally {
      await binding.drain(tester);
    }
  });

  for (final (listener, port, text, isGreen) in [
    (
      'true',
      '{"ports":[443],"open":[443]}',
      'Reachable on port 443',
      true
    ),
    (
      'true',
      '{"ports":[443,21118],"open":[443,21118],"missing":["IPv4","IPv6"]}',
      'Reachable on port 443. Port 21118 stays open too until somebody has logged in on the new one from the internet, because a firewall may block that. Still missing is a login over IPv4, IPv6.',
      true
    ),
    (
      'true',
      '{"ports":[443,21118],"open":[443,21118],"missing":["IPv6"]}',
      'Reachable on port 443. Port 21118 stays open too until somebody has logged in on the new one from the internet, because a firewall may block that. Still missing is a login over IPv6.',
      true
    ),
    (
      'true',
      '{"ports":[443,21118],"open":[21118]}',
      'Reachable on port 21118. Port 443 does not open.',
      true
    ),
    ('true', '', 'Reachable', true),
    (
      'port-in-use',
      '{"ports":[443],"open":[]}',
      'Not reachable — another program uses port 443',
      false
    ),
  ]) {
    testWidgets('the status names the port: $text', (tester) async {
      final binding = _Binding()..port = port;
      try {
        await binding.show(tester);
        await binding.reply(tester, 0, listener);
        expect(find.text(text), findsOneWidget);
        expect(_indicatorColor(tester) == _green, isGreen);
      } finally {
        await binding.drain(tester);
      }
    });
  }

  testWidgets('the status names an update that did not work', (tester) async {
    final binding = _Binding()..failedUpdate = '1.4.7-hardened.8';
    try {
      await binding.show(tester);
      await binding.reply(tester, 0, 'true');
      expect(
          find.text(
              '$_reachable. The update to 1.4.7-hardened.8 did not work, so the version before it is back.'),
          findsOneWidget);
      expect(_indicatorColor(tester), _green);
    } finally {
      await binding.drain(tester);
    }
  });

  testWidgets('listener clears reachable status before its explanation arrives',
      (tester) async {
    final binding = _Binding();
    try {
      await binding.show(tester);
      await binding.reply(tester, 0, 'true');
      expect(_indicatorColor(tester), _green);
      await tester.pump(const Duration(seconds: 1));
      await binding.reply(tester, 1, 'false');
      expect(find.text(_reachable), findsNothing);
      expect(_indicatorColor(tester), isNot(_green));
      expect(find.text(''), findsOneWidget);
      await binding.reply(tester, 2, 'true');
      expect(find.text(_stopped), findsOneWidget);
    } finally {
      await binding.drain(tester);
    }
  });

  for (final explanation in [false, true]) {
    testWidgets('listener handles read failure at explanation $explanation',
        (tester) async {
      final binding = _Binding();
      try {
        await binding.show(tester);
        await binding.reply(tester, 0, explanation ? 'false' : 'true');
        if (!explanation) await tester.pump(const Duration(seconds: 1));
        await binding.fail(tester, 1);
        expect(find.text(_stopped), findsOneWidget);
        expect(find.text(_reachable), findsNothing);
        expect(find.text(_unconfigured), findsNothing);
        expect(_indicatorColor(tester), isNot(_green));
        expect(tester.takeException(), isNull);
        await tester.pump(const Duration(seconds: 1));
        expect(binding.keys, hasLength(3));
        await binding.reply(tester, 2, 'true');
        expect(find.text(_reachable), findsOneWidget);
        expect(find.text(_stopped), findsNothing);
        expect(_indicatorColor(tester), _green);
      } finally {
        await binding.drain(tester);
      }
    });

    testWidgets('retired listener handles late read failure at explanation $explanation',
        (tester) async {
      final binding = _Binding();
      try {
        await binding.show(tester);
        if (explanation) await binding.reply(tester, 0, 'false');
        final reads = binding.keys.length;
        await tester.pumpWidget(const SizedBox.shrink());
        await binding.fail(tester, reads - 1);
        await tester.pump(const Duration(seconds: 3));
        expect(binding.keys, hasLength(reads));
        expect(tester.takeException(), isNull);
      } finally {
        await binding.drain(tester);
      }
    });
  }

  testWidgets('reachable listener publishes without a password read',
      (tester) async {
    final binding = _Binding();
    try {
      await binding.show(tester);
      await binding.reply(tester, 0, 'true');
      expect(find.text(_reachable), findsOneWidget);
      expect(binding.keys, ['direct-listener-bound']);
      await tester.pump(const Duration(seconds: 1));
      expect(binding.keys, ['direct-listener-bound', 'direct-listener-bound']);
      await binding.reply(tester, 1, 'true');
      expect(find.text(_reachable), findsOneWidget);
    } finally {
      await binding.drain(tester);
    }
  });

  for (final configured in [false, true]) {
    testWidgets('unreachable listener reports configured password $configured',
        (tester) async {
      final binding = _Binding();
      try {
        await binding.show(tester);
        await binding.reply(tester, 0, 'false');
        expect(binding.keys, ['direct-listener-bound', 'permanent-password-set']);
        await binding.reply(tester, 1, '$configured');
        expect(find.text(configured ? _stopped : _unconfigured), findsOneWidget);
        expect(find.text(_reachable), findsNothing);
      } finally {
        await binding.drain(tester);
      }
    });
  }

  testWidgets('listener polling never overlaps either pending read',
      (tester) async {
    final binding = _Binding();
    try {
      await binding.show(tester);
      await tester.pump(const Duration(seconds: 3));
      expect(binding.keys, ['direct-listener-bound']);
      await binding.reply(tester, 0, 'false');
      await tester.pump(const Duration(seconds: 3));
      expect(binding.keys, ['direct-listener-bound', 'permanent-password-set']);
      await binding.reply(tester, 1, 'true');
      expect(find.text(_stopped), findsOneWidget);
      await tester.pump(const Duration(seconds: 1));
      expect(binding.keys.last, 'direct-listener-bound');
      expect(binding.keys, hasLength(3));
    } finally {
      await binding.drain(tester);
    }
  });

  testWidgets('retired listener refuses a follow-up password read',
      (tester) async {
    final binding = _Binding();
    try {
      await binding.show(tester);
      await tester.pumpWidget(const SizedBox.shrink());
      await binding.reply(tester, 0, 'false');
      await tester.pump(const Duration(seconds: 3));
      expect(binding.keys, ['direct-listener-bound']);
      expect(tester.takeException(), isNull);
    } finally {
      await binding.drain(tester);
    }
  });

  testWidgets('retired password read cannot update a replacement listener',
      (tester) async {
    final old = _Binding();
    final replacement = _Binding();
    try {
      await old.show(tester, key: const ValueKey('old'));
      await old.reply(tester, 0, 'false');
      await replacement.show(tester, key: const ValueKey('new'));
      await old.reply(tester, 1, 'true');
      expect(find.text(_stopped), findsNothing);
      expect(replacement.keys, ['direct-listener-bound']);
      expect(old.keys, ['direct-listener-bound', 'permanent-password-set']);
      expect(tester.takeException(), isNull);
    } finally {
      await old.drain(tester);
      await replacement.drain(tester);
    }
  });

  testWidgets('a stopped listener reads a fresh password explanation',
      (tester) async {
    final binding = _Binding();
    try {
      await binding.show(tester);
      await binding.reply(tester, 0, 'true');
      expect(find.text(_reachable), findsOneWidget);
      await tester.pump(const Duration(seconds: 1));
      await binding.reply(tester, 1, 'false');
      expect(binding.keys, [
        'direct-listener-bound', 'direct-listener-bound', 'permanent-password-set',
      ]);
      await binding.reply(tester, 2, 'true');
      expect(find.text(_stopped), findsOneWidget);
      await tester.pump(const Duration(seconds: 1));
      await binding.reply(tester, 3, 'false');
      await binding.reply(tester, 4, 'false');
      expect(find.text(_unconfigured), findsOneWidget);
    } finally {
      await binding.drain(tester);
    }
  });
}
