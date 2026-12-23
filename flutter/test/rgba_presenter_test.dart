import 'dart:async';
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter_hbb/common.dart' show SessionID;
import 'package:flutter_hbb/models/latest_frame_queue.dart';
import 'package:flutter_hbb/models/model.dart';
import 'package:flutter_hbb/models/session_event_queue.dart';
import 'package:flutter_hbb/models/taken_rgba.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:uuid/uuid.dart';

// The presenter, its lane, the session-state lane, the image model and the
// pixel conversion are the production ones. Only the native mailbox, the canvas
// geometry and the surrounding session are controlled here.

const _owner = 'viewer';

/// [requests] is how many frames had been requested when this one was decoded.
Uint8List _nativeFrame(int shade,
    {int width = 2, int height = 2, int requests = 0}) {
  final bytes = Uint8List(24 + width * height * 4);
  bytes.fillRange(24, bytes.length, shade);
  ByteData.sublistView(bytes)
    ..setUint64(0, width, Endian.little)
    ..setUint64(8, height, Endian.little)
    ..setUint64(16, requests, Endian.little);
  return bytes;
}

/// Follows `RgbaData` in src/flutter.rs: one announcement per taken frame, and
/// only the newest bytes are kept while an announcement is outstanding.
class _NativeMailbox {
  _NativeMailbox(this._session, this.display);

  final _Session _session;
  final int display;
  int? _token;
  Uint8List? _newest;

  bool get untaken => _token != null;

  void offer(Uint8List frame) {
    _newest = frame;
    if (_token == null) _announce();
  }

  void rearm() {
    if (_token != null) _announce();
  }

  Uint8List? take(int publication) {
    if (_token != publication) return null;
    _token = null;
    return _newest;
  }

  void _announce() {
    final publication = _token = ++_session.publications;
    _session.frames.submitObserved(
        _owner,
        display,
        publication,
        (publication) => _session.presenter.presentPublication(
            display, publication,
            ownsLane: _session.frames.captureLane()),
        onError: (error, stackTrace) => _session.failures.add(error));
  }
}

class _Session implements FFI {
  final pool = LatestFrameDrainPool(maxConcurrentDrains: 3);
  final events = SessionEventQueue<String>(_owner);
  late final frames = LatestFrameQueue<String, int, int>(_owner,
      maxConcurrentDrainsPerKey: 3, maxCurrentDrainsPerKey: 2, drainPool: pool);
  late final mailbox = _NativeMailbox(this, 0);
  late final secondMailbox = _NativeMailbox(this, 1);
  late final presenter = RgbaPresenter<String>(
    ffi: this,
    sessionId: sessionId,
    clientOwnerId: clientOwnerId,
    sessionEvents: events,
    takeLatest: (display, publication) {
      final bytes = (display == 0 ? mailbox : secondMailbox).take(publication);
      if (bytes == null) return null;
      taken += 1;
      return TakenRgba(bytes, () {
        released += 1;
        // The memory belongs to somebody else from now on.
        bytes.fillRange(0, bytes.length, 0xee);
      });
    },
    requestFrame: () async {
      requests += 1;
      onRequest?.call();
    },
  );
  final failures = <Object>[];
  int taken = 0;
  int released = 0;
  int publications = 0;
  int requests = 0;
  int announced = 0;
  void Function()? onRequest;

  @override
  final SessionID sessionId = Uuid().v4obj();
  @override
  final SessionID clientOwnerId = Uuid().v4obj();
  @override
  late final _Topology ffiModel = _Topology(sessionId);
  @override
  late final _Geometry canvasModel = _Geometry(this);
  @override
  final _Cursor cursorModel = _Cursor();
  @override
  late final ImageModel imageModel = ImageModel(WeakReference<FFI>(this));

  @override
  bool isCurrentSession(SessionID expected) => expected == sessionId;

  @override
  bool isCurrentSessionOwner(SessionID session, SessionID owner) =>
      isCurrentSession(session) && owner == clientOwnerId;

  @override
  Future<bool> onEvent2UIRgba(
      SessionID expectedSessionId, int expectedDisplayTopologyRevision,
      {required bool imageGeometryInitialized}) async {
    if (!ffiModel.isCurrentDisplayTopology(
        expectedSessionId, expectedDisplayTopologyRevision)) {
      return false;
    }
    announced += 1;
    return true;
  }

  /// Runs one ordered topology event the way `FfiModel` does.
  Future<void> topologyEvent({void Function()? change, Future<void>? until}) =>
      events.submit(_owner, () async {
        ffiModel.revision += 1;
        imageModel.retirePresentation();
        change?.call();
        await until;
      });

  void suspend() {
    expect(frames.suspend(_owner), isTrue);
    imageModel.retirePresentation();
  }

  void recover() {
    expect(frames.recover(_owner), isTrue);
    imageModel.retirePresentation();
  }

  Future<int> shade() async =>
      (await imageModel.image!.toByteData(format: ui.ImageByteFormat.rawRgba))!
          .getUint8(0);

  Future<void> idle() =>
      _until(() => pool.activeDrains == 0, 'every frame operation to end');

  Future<void> committed(int publication) => _until(
      () => imageModel.presentationPublication == publication,
      'publication $publication');

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _Topology implements FfiModel {
  _Topology(this.sessionId);

  final SessionID sessionId;
  int revision = 0;

  @override
  final PeerInfo pi = PeerInfo()
    ..displays.add(_display(2, 2))
    ..displays.add(_display(2, 2));
  @override
  ui.Rect get rect => const ui.Rect.fromLTWH(0, 0, 2, 2);

  @override
  bool isCurrentDisplayTopology(SessionID expected, int expectedRevision) =>
      expected == sessionId && expectedRevision == revision;

  @override
  int? currentDisplayTopologyRevision(SessionID expected) =>
      expected == sessionId ? revision : null;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

Display _display(int width, int height) => Display()
  ..width = width
  ..height = height;

/// Holds or refuses the first-image geometry, which every operation reaches
/// after its conversion while no image has been committed yet.
class _Geometry extends CanvasModel {
  _Geometry(FFI ffi) : super(WeakReference(ffi));

  Completer<void>? gate;
  int held = 0;
  bool refuses = false;

  @override
  Future<bool> updateViewStyle(
      {required CanvasUpdateOwner? owner,
      bool refreshMousePos = true,
      bool notify = true}) async {
    final current = gate;
    if (current != null) {
      held += 1;
      await current.future;
    }
    return !refuses && (owner?.isCurrent ?? false);
  }

  @override
  Future<bool> updateScrollStyle({required CanvasUpdateOwner? owner}) async =>
      owner?.isCurrent ?? false;

  @override
  Future<bool> initializeEdgeScrollEdgeThickness(
          {required CanvasUpdateOwner? owner}) async =>
      owner?.isCurrent ?? false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _Cursor implements CursorModel {
  @override
  void updateDisplayOrigin(double x, double y, {updateCursorPos = true}) {}

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

Future<void> _until(bool Function() condition, String what) async {
  for (var attempt = 0; attempt < 1000; attempt++) {
    if (condition()) return;
    await Future<void>.delayed(const Duration(milliseconds: 5));
  }
  fail('timed out waiting for $what');
}

void _presenterTest(String name, Future<void> Function(_Session) body) {
  testWidgets(name, (tester) async {
    await tester.runAsync(() async {
      final session = _Session();
      try {
        await body(session);
      } finally {
        final gate = session.canvasModel.gate;
        if (gate != null && !gate.isCompleted) gate.complete();
        session.frames.retire(_owner);
        session.events.retire(_owner);
        await session.idle();
        expect(session.released, session.taken);
        session.imageModel.clearImage();
        session.canvasModel.dispose();
        session.imageModel.dispose();
      }
    });
  }, timeout: const Timeout(Duration(seconds: 30)));
}

void main() {
  _presenterTest(
      'a frame waiting behind two conversions survives a topology event',
      (session) async {
    final gate = session.canvasModel.gate = Completer<void>();
    session.mailbox.offer(_nativeFrame(10));
    session.mailbox.offer(_nativeFrame(20));
    await _until(() => session.canvasModel.held == 2, 'two held conversions');
    session.mailbox.offer(_nativeFrame(30));
    expect(session.mailbox.untaken, isTrue);

    await session.topologyEvent();
    session.canvasModel.gate = null;
    gate.complete();
    await session.committed(3);
    expect(session.mailbox.untaken, isFalse);
    expect(await session.shade(), 30);

    // An untaken third frame would keep this one from ever being announced.
    session.mailbox.offer(_nativeFrame(40));
    await session.committed(4);
    expect(await session.shade(), 40);
    expect(session.requests, 0);
    expect(session.failures, isEmpty);
  });

  _presenterTest('the only frame of a static screen survives topology events',
      (session) async {
    // One event is running when the frame arrives and another follows it, so
    // the first checkpoint is superseded.
    final firstEvent = Completer<void>();
    final running = session.topologyEvent(until: firstEvent.future);
    session.mailbox.offer(_nativeFrame(50));
    expect(session.mailbox.untaken, isFalse);
    final following = session.topologyEvent();

    // A third event arrives once the frame has been converted.
    final gate = session.canvasModel.gate = Completer<void>();
    firstEvent.complete();
    await running;
    await following;
    await _until(() => session.canvasModel.held == 1, 'a held conversion');
    expect(session.imageModel.image, isNull);
    await session.topologyEvent();
    session.canvasModel.gate = null;
    gate.complete();

    await session.committed(1);
    expect(await session.shade(), 50);
    await session.idle();
    expect(session.announced, 1);
    expect(session.requests, 0);
  });

  _presenterTest('an older frame tried again cannot replace a newer image',
      (session) async {
    final gate = session.canvasModel.gate = Completer<void>();
    session.mailbox.offer(_nativeFrame(10));
    await _until(() => session.canvasModel.held == 1, 'a held conversion');
    session.canvasModel.gate = null;
    session.mailbox.offer(_nativeFrame(20));
    await session.committed(2);

    // The topology change restarts the publication order.
    await session.topologyEvent();
    gate.complete();
    await session.idle();
    expect(await session.shade(), 20);
  });

  _presenterTest('a detached operation never commits after recovery',
      (session) async {
    final gate = session.canvasModel.gate = Completer<void>();
    session.mailbox.offer(_nativeFrame(10));
    await _until(() => session.canvasModel.held == 1, 'a held conversion');

    session.suspend();
    // Refused by the suspended lane, so the native side keeps it.
    session.mailbox.offer(_nativeFrame(20));
    expect(session.mailbox.untaken, isTrue);
    session.recover();
    session.canvasModel.gate = null;
    gate.complete();
    await session.idle();
    expect(session.imageModel.image, isNull);

    session.mailbox.rearm();
    await session.idle();
    expect(session.mailbox.untaken, isFalse);
    expect(await session.shade(), 20);
  });

  _presenterTest('a frame from an earlier connection round never commits',
      (session) async {
    final reconnected = Completer<void>();
    session.mailbox.offer(_nativeFrame(10));
    session.imageModel.beginPresentationRound();
    final peerInfo = session.topologyEvent(until: reconnected.future);
    // The new round's first frame arrives while its peer info is still handled.
    session.mailbox.offer(_nativeFrame(20));
    reconnected.complete();
    await peerInfo;

    await session.committed(2);
    await session.idle();
    expect(await session.shade(), 20);
    expect(session.announced, 1);
  });

  _presenterTest('a display selection keeps only frames of its own display',
      (session) async {
    final selected = Completer<void>();
    final selection = session.events.submit(_owner, () async {
      await selected.future;
      session.ffiModel.revision += 1;
      session.imageModel.retirePresentation();
      session.ffiModel.pi.currentDisplay = 1;
    });
    session.mailbox.offer(_nativeFrame(10));
    session.secondMailbox.offer(_nativeFrame(20));
    selected.complete();
    await selection;

    await session.committed(2);
    await session.idle();
    expect(session.imageModel.presentationDisplay, 1);
    expect(await session.shade(), 20);
  });

  _presenterTest('a frame is never converted at another size', (session) async {
    session.mailbox.offer(_nativeFrame(10, width: 4, height: 3));
    await session.idle();
    expect(session.imageModel.image, isNull);
    expect(session.requests, 0);
    expect(session.failures, isEmpty);

    // Registering the announced size makes the native side send this again.
    await session.topologyEvent(
        change: () => session.ffiModel.pi.displays[0] = _display(4, 3));
    session.mailbox.offer(_nativeFrame(10, width: 4, height: 3));
    await session.committed(2);
    expect(session.imageModel.image!.width, 4);
    expect(session.imageModel.image!.height, 3);
  });

  _presenterTest('frames decoded before a request do not count as its answer',
      (session) async {
    session.canvasModel.refuses = true;
    final gate = session.canvasModel.gate = Completer<void>();
    session.mailbox.offer(_nativeFrame(10));
    session.mailbox.offer(_nativeFrame(20));
    await _until(() => session.canvasModel.held == 2, 'two held conversions');
    session.mailbox.offer(_nativeFrame(30));
    session.canvasModel.gate = null;
    gate.complete();
    await _until(() => !session.mailbox.untaken, 'the waiting frame');
    await session.idle();
    session.mailbox.offer(_nativeFrame(40));
    await session.idle();
    expect(session.requests, 1);
    expect(session.failures, isEmpty);

    session.canvasModel.refuses = false;
    session.mailbox.offer(_nativeFrame(50, requests: 1));
    await session.committed(5);
    expect(await session.shade(), 50);
  });

  _presenterTest('the session fails visibly after 3 failed replacements',
      (session) async {
    session.canvasModel.refuses = true;
    session.onRequest = () =>
        session.mailbox.offer(_nativeFrame(20, requests: session.requests));
    session.mailbox.offer(_nativeFrame(10));
    await _until(() => session.failures.isNotEmpty, 'a visible failure');
    expect(session.requests, 3);
    expect(session.failures, [isA<StateError>()]);
    expect(session.imageModel.image, isNull);
  });

  _presenterTest('a replacement that can be shown ends the failure',
      (session) async {
    session.canvasModel.refuses = true;
    session.onRequest = () {
      session.canvasModel.refuses = false;
      session.mailbox.offer(_nativeFrame(20, requests: session.requests));
    };
    session.mailbox.offer(_nativeFrame(10));
    await session.committed(2);
    expect(session.requests, 1);
    expect(session.failures, isEmpty);
  });

  test('lane ownership ends at suspension, recovery and retirement', () {
    final queue = LatestFrameQueue<String, int, int>(_owner);
    final first = queue.captureLane();
    expect(first(), isTrue);
    expect(queue.suspend(_owner), isTrue);
    expect(first(), isFalse);
    expect(queue.recover(_owner), isTrue);
    expect(first(), isFalse);
    final second = queue.captureLane();
    expect(second(), isTrue);
    expect(queue.recover(_owner), isTrue);
    expect(second(), isFalse);
    final third = queue.captureLane();
    expect(queue.retire(_owner), isTrue);
    expect(third(), isFalse);
  });

  test('a native frame must hold exactly the rows it announces', () {
    final padded = RgbaFrame.fromNative(Uint8List.fromList(
        [..._nativeFrame(7, width: 2, height: 2), ...List.filled(8, 0)]));
    expect(padded.rowBytes, 12);
    expect(() => RgbaFrame.fromNative(Uint8List(23)), throwsRangeError);
    expect(() => RgbaFrame.fromNative(_nativeFrame(7, width: 0)),
        throwsArgumentError);
    expect(
        () => RgbaFrame.fromNative(
            Uint8List.sublistView(_nativeFrame(7), 0, 24 + 15)),
        throwsArgumentError);
    expect(
        () => RgbaFrame.fromNative(
            Uint8List.sublistView(_nativeFrame(7), 0, 24 + 8)),
        throwsArgumentError);
  });
}
