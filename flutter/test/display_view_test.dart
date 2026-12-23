import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_hbb/common.dart' show SessionID;
import 'package:flutter_hbb/consts.dart';
import 'package:flutter_hbb/models/input_model.dart';
import 'package:flutter_hbb/models/model.dart';
import 'package:flutter_hbb/models/session_event_queue.dart';
import 'package:flutter_hbb/models/taken_rgba.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:get/get.dart';
import 'package:uuid/uuid.dart';

// The session model, state lane, image model and presenter are the production
// ones. The native display commands and the canvas geometry are controlled.

const _peer = 'display-view-peer';

/// Follows the native side in src/flutter.rs: `session_switch_display`,
/// `set_owned_display_size` and `SessionHandler::presents_textures`.
class _Native implements DisplayCommands {
  _Native(this.session, {required this.textureRender});

  final _Session session;
  final bool textureRender;
  int inventory = 2;
  bool roundOpen = true;
  List<int> selection = [0, 1];
  final admitted = <List<int>>[];
  // How many displays the widgets could already see at each admission.
  final publishedAtAdmission = <int>[];
  final sizes = <int, String>{};
  final options = <String>{};
  void Function()? onAdmitted;

  bool get presentsTextures => textureRender || selection.length > 1;

  @override
  Future<bool> select(
      SessionID sessionId, SessionID clientOwnerId, List<int> displays) async {
    await Future<void>.delayed(Duration.zero);
    if (!roundOpen || displays.any((display) => display >= inventory)) {
      return false;
    }
    selection = List.of(displays);
    admitted.add(selection);
    publishedAtAdmission.add(session.ffiModel.pi.displays.length);
    onAdmitted?.call();
    return true;
  }

  @override
  String registerSize(SessionID sessionId, SessionID clientOwnerId, int display,
      int width, int height) {
    if (!selection.contains(display)) return 'display $display is not selected';
    sizes[display] = '${width}x$height';
    return '';
  }

  @override
  bool isOptionOn(SessionID sessionId, String option) =>
      options.contains(option);
}

class _Session implements FFI {
  _Session({required bool textureRender}) {
    native = _Native(this, textureRender: textureRender);
    ffiModel = FfiModel(WeakReference<FFI>(this), displayCommands: native);
    imageModel.setUseTextureRender(textureRender);
    ffiModel.pi
      ..isSupportMultiUiSession = true
      ..currentDisplay = kAllDisplayValue
      ..selectedDisplays = const [0, 1]
      ..displays.value = [for (var i = 0; i < 2; i++) _display()];
    listener = ffiModel.startEventListener(sessionId, _peer);
  }

  final events = SessionEventQueue<String>(_peer);
  final frames = <int, Uint8List>{};
  late final _Native native;
  late final Future<void>? Function(Map<String, dynamic>) listener;
  late final presenter = RgbaPresenter<String>(
    ffi: this,
    sessionId: sessionId,
    clientOwnerId: clientOwnerId,
    sessionEvents: events,
    takeLatest: (display, publication) {
      final bytes = frames.remove(publication);
      return bytes == null ? null : TakenRgba(bytes);
    },
    requestFrame: () async {},
  );

  @override
  String id = _peer;
  @override
  final SessionID sessionId = Uuid().v4obj();
  @override
  final SessionID clientOwnerId = Uuid().v4obj();
  @override
  late final FfiModel ffiModel;
  @override
  late final ImageModel imageModel = ImageModel(WeakReference<FFI>(this));
  @override
  late final _Geometry canvasModel = _Geometry(this);
  @override
  final _Cursor cursorModel = _Cursor();
  @override
  final _Input inputModel = _Input();

  bool get dartPresentsTextures =>
      imageModel.useTextureRender || ffiModel.pi.forceTextureRender;

  @override
  bool isCurrentSession(SessionID expected) => expected == sessionId;

  @override
  bool isCurrentSessionOwner(SessionID session, SessionID owner) =>
      isCurrentSession(session) && owner == clientOwnerId;

  @override
  Future<SessionEventDisposition> submitSessionEvent(SessionID session,
          SessionID owner, Future<void> Function() operation) =>
      events.submit(_peer, operation);

  @override
  Future<bool> onEvent2UIRgba(
          SessionID expectedSessionId, int expectedDisplayTopologyRevision,
          {required bool imageGeometryInitialized}) async =>
      ffiModel.isCurrentDisplayTopology(
          expectedSessionId, expectedDisplayTopologyRevision);

  /// Announces a display list, by default after the native inventory changed.
  Future<void> announce(int count, {int? inventory}) {
    native.inventory = inventory ?? count;
    return listener({
      'name': 'sync_peer_info',
      'displays': jsonEncode([
        for (var i = 0; i < count; i++)
          {'x': i * 2, 'y': 0, 'width': 2, 'height': 2}
      ]),
    })!;
  }

  // Every unexpected action, including any dialog, fails the test.
  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw StateError('Unexpected session action: ${invocation.memberName}');
}

Display _display() => Display()
  ..width = 2
  ..height = 2;

class _Geometry extends CanvasModel {
  _Geometry(FFI ffi) : super(WeakReference(ffi));

  @override
  Future<bool> updateViewStyle(
          {required CanvasUpdateOwner? owner,
          bool refreshMousePos = true,
          bool notify = true}) async =>
      owner?.isCurrent ?? false;

  @override
  Future<bool> updateScrollStyle({required CanvasUpdateOwner? owner}) async =>
      owner?.isCurrent ?? false;

  @override
  Future<bool> tryUpdateScrollStyle(Duration duration, String? style,
          {required CanvasUpdateOwner? owner}) async =>
      owner?.isCurrent ?? false;

  @override
  Future<bool> initializeEdgeScrollEdgeThickness(
          {required CanvasUpdateOwner? owner}) async =>
      owner?.isCurrent ?? false;
}

class _Cursor implements CursorModel {
  @override
  void updateDisplayOrigin(double x, double y, {updateCursorPos = true}) {}

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _Input implements InputModel {
  @override
  final relativeMouseMode = false.obs;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void _displayTest(String name, Future<void> Function(_Session) body,
    {bool textureRender = false}) {
  testWidgets(name, (tester) async {
    await tester.runAsync(() async {
      final session = _Session(textureRender: textureRender);
      try {
        await body(session);
      } finally {
        session.events.retire(_peer);
        session.imageModel.clearImage();
        session.canvasModel.dispose();
        session.ffiModel.dispose();
        session.imageModel.dispose();
      }
    });
  }, timeout: const Timeout(Duration(seconds: 30)));
}

void main() {
  for (final textureRender in [false, true]) {
    final renderer = textureRender ? 'textures' : 'images';

    _displayTest('all displays follow display changes with $renderer',
        (session) async {
      final native = session.native;
      final pi = session.ffiModel.pi;
      expect(session.dartPresentsTextures, isTrue);

      await session.announce(3);
      expect(native.selection, [0, 1, 2]);
      // A widget that saw the new display earlier would have been refused.
      expect(native.publishedAtAdmission, [2]);
      expect(pi.selectedDisplays, native.selection);
      expect(pi.displays.length, 3);
      expect(pi.currentDisplay, kAllDisplayValue);
      expect(native.sizes.keys, [0, 1, 2]);
      expect(session.dartPresentsTextures, native.presentsTextures);

      await session.announce(2);
      expect(native.selection, [0, 1]);
      expect(pi.currentDisplay, kAllDisplayValue);
      expect(session.dartPresentsTextures, native.presentsTextures);

      await session.announce(1);
      expect(native.selection, [0]);
      expect(pi.selectedDisplays, native.selection);
      expect(pi.currentDisplay, 0);
      expect(native.presentsTextures, textureRender);
      expect(session.dartPresentsTextures, native.presentsTextures);
      expect(native.admitted, hasLength(3));

      // The remaining display keeps its own view when another one returns.
      await session.announce(2);
      expect(pi.currentDisplay, 0);
      expect(native.selection, [0]);
      expect(session.dartPresentsTextures, native.presentsTextures);
    }, textureRender: textureRender);
  }

  _displayTest('the last display is shown by the image that replaces textures',
      (session) async {
    // The native side switches renderer when it admits the selection, so the
    // first image arrives while the view is still changing.
    Future<void>? presented;
    session.native.onAdmitted = () {
      final bytes = Uint8List(24 + 16)..fillRange(24, 40, 90);
      ByteData.sublistView(bytes)
        ..setUint64(0, 2, Endian.little)
        ..setUint64(8, 2, Endian.little);
      session.frames[7] = bytes;
      presented =
          session.presenter.presentPublication(0, 7, ownsLane: () => true);
    };
    await session.announce(1);
    await presented;
    expect(session.dartPresentsTextures, isFalse);
    expect(session.imageModel.presentationDisplay, 0);
    expect(session.imageModel.presentationPublication, 7);

    // It does not stay in memory when textures replace it.
    expect(session.imageModel.image, isNotNull);
    session.native.onAdmitted = null;
    await session.announce(2);
    expect(
        await session.ffiModel.selectDisplayInTheSameTab(kAllDisplayValue,
            [0, 1], session.sessionId, session.clientOwnerId),
        isTrue);
    expect(session.dartPresentsTextures, isTrue);
    expect(session.imageModel.image, isNull);
  });

  _displayTest('a burst of display lists settles without an error',
      (session) async {
    // Both lists are announced before the first one is handled.
    final longer = session.announce(3, inventory: 2);
    final shorter = session.announce(2);
    await longer;
    await shorter;
    expect(session.native.admitted, isEmpty);
    expect(session.native.selection, [0, 1]);
    expect(session.ffiModel.pi.displays.length, 2);
    expect(session.ffiModel.pi.currentDisplay, kAllDisplayValue);
    expect(session.dartPresentsTextures, isTrue);
  });

  _displayTest('a display list that outlives its round changes nothing',
      (session) async {
    session.native.roundOpen = false;
    await session.announce(3);
    expect(session.ffiModel.pi.displays.length, 2);
    expect(session.ffiModel.pi.selectedDisplays, [0, 1]);

    session.native.roundOpen = true;
    await session.announce(3);
    expect(session.ffiModel.pi.displays.length, 3);
    expect(session.native.selection, [0, 1, 2]);
  });

  _displayTest('a display that resizes inside the same rectangle is registered',
      (session) async {
    await session.announce(2);
    expect(session.native.sizes, {0: '2x2', 1: '2x2'});
    await session.listener({
      'name': 'sync_peer_info',
      'displays': jsonEncode([
        {'x': 0, 'y': 0, 'width': 1, 'height': 1},
        {'x': 2, 'y': 0, 'width': 2, 'height': 2},
      ]),
    });
    expect(session.native.sizes, {0: '1x1', 1: '2x2'});
  });

  for (final option in [
    null,
    'follow-remote-cursor',
    'follow-remote-window',
  ]) {
    _displayTest('the peer moves the view only with ${option ?? 'no option'}',
        (session) async {
      session.ffiModel.pi
        ..currentDisplay = 0
        ..selectedDisplays = const [0];
      session.native.selection = [0];
      if (option != null) session.native.options.add(option);

      for (final display in ['7', '-1', '0', '1']) {
        await session.listener(
            {'name': 'follow_current_display', 'display_idx': display});
      }
      expect(session.ffiModel.pi.currentDisplay, option == null ? 0 : 1);
      expect(session.native.admitted, [
        if (option != null) [1]
      ]);
    });
  }
}
