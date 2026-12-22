import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/common/widgets/overlay.dart';
import 'package:flutter_hbb/models/input_model.dart';
import 'package:flutter_hbb/common/mobile_connection_navigation.dart';
import 'package:flutter_hbb/models/model.dart';
import 'package:flutter_hbb/models/session_event_queue.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:uuid/uuid.dart';

class _Input implements InputModel {
  Future<void> keyboard = Future.value();
  @override
  Future<void> resumeKeyboardInput() => keyboard;

  @override
  bool setRelativeMouseMode(bool enabled) {
    expect(enabled, isFalse);
    return false;
  }

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw StateError('Unexpected input action: ${invocation.memberName}');
}

class _Images implements ImageModel {
  @override
  void beginPresentationRound() {}

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw StateError('Unexpected image action: ${invocation.memberName}');
}

class _Session implements FFI {
  @override
  final sessionId = const Uuid().v4obj();
  @override
  final clientOwnerId = const Uuid().v4obj();
  @override
  var connType = ConnType.portForward;
  @override
  final _Input inputModel = _Input();
  @override
  final imageModel = _Images();
  @override
  late final dialogManager = OverlayDialogManager(translateText: (text) => text);
  bool current = true;
  @override
  VoidCallback viewCloseCallback(SessionID expectedSessionId,
          {MobileConnectionRoute? mobileRoute}) =>
      () {};
  late final model = FfiModel(WeakReference<FFI>(this));

  @override
  bool isCurrentSession(SessionID id) => current && id == sessionId;

  @override
  Future<SessionEventDisposition> submitSessionEvent(
      SessionID id, SessionID owner, Future<void> Function() operation) async {
    try {
      await operation();
    } catch (_) {
      // Most of a peer info handler needs the native library, which is absent here.
    }
    return SessionEventDisposition.completed;
  }

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw StateError('Unexpected session action: ${invocation.memberName}');
}

class _ScheduledRetry {
  _ScheduledRetry(this.duration, this.callback, this.timer);
  final Duration duration;
  final void Function() callback;
  final Timer timer;
}

class _Fixture {
  final session = _Session();
  OverlayDialogManager get manager => session.dialogManager;

  Future<void> mount(WidgetTester tester) async {
    final state = BlockableOverlayState();
    manager.setOverlayState(state);
    await tester.pumpWidget(MaterialApp(
      home: BlockableOverlay(
        state: state,
        underlying: const SizedBox.expand(),
      ),
    ));
  }

  List<_ScheduledRetry> show({bool retry = true}) {
    return captureTimers(() {
      session.model.showMsgBox(session.sessionId, 'error', 'Connection Error',
          'Timeout', '', retry, manager);
    });
  }

  List<_ScheduledRetry> message(
      {required bool retry, bool peerInfo = true, String type = 'error'}) {
    session.model.pi.isSet.value = peerInfo;
    return captureTimers(() {
      session.model.handleMsgBox({
        'type': type,
        'title': 'Connection Error',
        'text': 'Remote desktop is offline',
        'link': '',
        'hasRetry': retry ? 'true' : '',
      }, session.sessionId, 'reconnect-test');
    });
  }

  List<_ScheduledRetry> captureTimers(void Function() action) {
    final timers = <_ScheduledRetry>[];
    runZoned(action, zoneSpecification: ZoneSpecification(
      createTimer: (self, parent, zone, duration, callback) {
        final timer = parent.createTimer(zone, duration, callback);
        timers.add(_ScheduledRetry(duration, callback, timer));
        return timer;
      },
    ));
    return timers;
  }

  Future<void> close(WidgetTester tester) async {
    session.model.clear();
    session.model.dispose();
    manager.dismissAll();
    await tester.pumpWidget(const SizedBox.shrink());
  }
}

void main() {
  testWidgets('terminal connection event stays terminal after peer info',
      (tester) async {
    final fixture = _Fixture();
    await fixture.mount(tester);
    try {
      expect(fixture.message(retry: false), isEmpty);
      await tester.pump();
      expect(find.textContaining('Reconnect ('), findsNothing);
      expect(find.text('Remote desktop is offline'), findsOneWidget);
      await tester.pump(const Duration(seconds: 31));
      expect(tester.takeException(), isNull);
    } finally {
      await fixture.close(tester);
    }
  });

  testWidgets('a connection that fails while the keyboard is still prepared is tried again',
      (tester) async {
    final fixture = _Fixture();
    await fixture.mount(tester);
    try {
      final session = fixture.session..connType = ConnType.defaultConn;
      final keyboard = Completer<void>();
      session.inputModel.keyboard = keyboard.future;
      final ready = session.model.startEventListener(session.sessionId, 'reconnect-test')(
          {'name': 'connection_ready', 'stream_type': 'TCP'});
      final retry = fixture.message(retry: true).single;
      keyboard.complete();
      await ready;
      expect(retry.timer.isActive, isTrue);
      await tester.pump();
      expect(find.text('Reconnect (1s)'), findsOneWidget);
    } finally {
      await fixture.close(tester);
    }
  });

  testWidgets('terminal connection event retires a pending retry', (tester) async {
    final fixture = _Fixture();
    await fixture.mount(tester);
    try {
      final previous = fixture.show().single;
      expect(fixture.message(retry: false), isEmpty);
      expect(previous.timer.isActive, isFalse);
      previous.callback();
      expect(fixture.show().single.duration, const Duration(seconds: 1));
    } finally {
      await fixture.close(tester);
    }
  });

  testWidgets('explicit retry event retains recovery for offline text',
      (tester) async {
    final fixture = _Fixture();
    await fixture.mount(tester);
    try {
      final retry = fixture.message(retry: true).single;
      expect(retry.duration, const Duration(seconds: 1));
      await tester.pump();
      expect(find.text('Reconnect (1s)'), findsOneWidget);
    } finally {
      await fixture.close(tester);
    }
  });

  testWidgets('the window connects again by itself after a restart that was asked for',
      (tester) async {
    final fixture = _Fixture();
    await fixture.mount(tester);
    try {
      expect(fixture.message(retry: false, type: 'restarting').single.duration,
          const Duration(seconds: 1));
    } finally {
      await fixture.close(tester);
    }
  });

  testWidgets('terminal connection event stays terminal before peer info',
      (tester) async {
    final fixture = _Fixture();
    await fixture.mount(tester);
    try {
      expect(fixture.message(retry: false, peerInfo: false), isEmpty);
      await tester.pump();
      expect(find.textContaining('Reconnect ('), findsNothing);
    } finally {
      await fixture.close(tester);
    }
  });

  testWidgets('reconnect timer backoff stays bounded through repeated failures',
      (tester) async {
    final fixture = _Fixture();
    await fixture.mount(tester);
    try {
      final retries = <_ScheduledRetry>[];
      for (var attempt = 0; attempt < 128; attempt++) {
        final retry = fixture.show().single;
        retries.add(retry);
        expect(retry.duration.inSeconds,
            attempt < 5 ? [1, 2, 4, 8, 16][attempt] : 30,
            reason: 'retry ${attempt + 1}');
        expect(retries.where((entry) => entry.timer.isActive), [retry]);
      }
    } finally {
      await fixture.close(tester);
    }
  });

  testWidgets('reconnect countdown agrees with the capped timer', (tester) async {
    final fixture = _Fixture();
    await fixture.mount(tester);
    try {
      for (final seconds in [1, 2, 4, 8, 16, 30, 30]) {
        final retry = fixture.show().single;
        await tester.pump();
        expect(find.text('Reconnect (${seconds}s)'), findsOneWidget);
        expect(retry.duration, Duration(seconds: seconds));
      }
    } finally {
      await fixture.close(tester);
    }
  });

  testWidgets('reconnect nonretry message cancels and resets the delay',
      (tester) async {
    final fixture = _Fixture();
    await fixture.mount(tester);
    try {
      fixture.show();
      final previous = fixture.show().single;
      expect(fixture.show(retry: false), isEmpty);
      expect(previous.timer.isActive, isFalse);
      previous.callback();
      expect(fixture.show().single.duration, const Duration(seconds: 1));
    } finally {
      await fixture.close(tester);
    }
  });

  testWidgets('reconnect model reset retires callbacks and resets the delay',
      (tester) async {
    final fixture = _Fixture();
    await fixture.mount(tester);
    try {
      fixture.show();
      final previous = fixture.show().single;
      fixture.session.model.clear();
      expect(previous.timer.isActive, isFalse);
      previous.callback();
      expect(fixture.show().single.duration, const Duration(seconds: 1));
    } finally {
      await fixture.close(tester);
    }
  });

  testWidgets('reconnect replacement rejects an already queued callback',
      (tester) async {
    final fixture = _Fixture();
    await fixture.mount(tester);
    try {
      final previous = fixture.show().single;
      final current = fixture.show().single;
      expect(previous.timer.isActive, isFalse);
      previous.callback();
      expect(current.timer.isActive, isTrue);
      await tester.pump();
      expect(find.text('Reconnect (2s)'), findsOneWidget);
    } finally {
      await fixture.close(tester);
    }
  });

  testWidgets('reconnect retired session refuses scheduling and timer actions',
      (tester) async {
    final fixture = _Fixture();
    await fixture.mount(tester);
    try {
      final pending = fixture.show().single;
      fixture.session.current = false;
      expect(fixture.show(), isEmpty);
      await tester.pump(const Duration(seconds: 2));
      expect(pending.timer.isActive, isFalse);
      expect(tester.takeException(), isNull);
    } finally {
      await fixture.close(tester);
    }
  });

  testWidgets('reconnect delay grows until a login succeeds', (tester) async {
    final fixture = _Fixture();
    await fixture.mount(tester);
    try {
      fixture.show();
      final previous = fixture.show().single;
      final event = fixture.session.model
          .startEventListener(fixture.session.sessionId, 'reconnect-test');
      // The peer is keyed and then refuses the login, for example because it is full.
      await event({'name': 'connection_ready', 'stream_type': 'tcp'});
      expect(previous.timer.isActive, isFalse);
      previous.callback();
      expect(fixture.show().single.duration, const Duration(seconds: 4));
      await event({'name': 'connection_ready', 'stream_type': 'tcp'});
      expect(fixture.show().single.duration, const Duration(seconds: 8));
      await event({'name': 'peer_info'});
      expect(fixture.show().single.duration, const Duration(seconds: 1));
    } finally {
      await fixture.close(tester);
    }
  });
}
