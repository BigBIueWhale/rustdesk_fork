import 'dart:async';
import 'dart:convert';

import 'package:desktop_multi_window/src/channels.dart' show miltiWindowChannel;
import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_hbb/common.dart' show desktopType, DesktopType;
import 'package:flutter_hbb/desktop/widgets/unasked_window.dart';
import 'package:flutter_hbb/common/shared_state.dart';
import 'package:flutter_hbb/common/widgets/chat_page.dart'
    show ChatInput, ChatMessages;
import 'package:flutter_hbb/common/widgets/overlay.dart';
import 'package:flutter_hbb/desktop/widgets/tabbar_widget.dart';
// Compile the tunnel page against the freshly generated bridge in this shard.
import 'package:flutter_hbb/desktop/pages/port_forward_page.dart';
import 'package:flutter_hbb/models/chat_model.dart';
import 'package:flutter_hbb/models/model.dart';
import 'package:flutter_hbb/models/peer_model.dart';
import 'package:flutter_hbb/models/server_model.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:get/get.dart';
import 'package:uuid/uuid.dart';

void _voiceOwnerTests() {
  test('CM voice callback retains its exact owner across client mutation', () {
    final client = _incomingClient(19)
      ..voiceCallId = 42
      ..incomingVoiceCall = true;
    final owner = CmVoiceCallOwner(client);
    final callback =
        () => <int>[owner.id, owner.registryGeneration, owner.callId];
    client
      ..voiceCallId = 43
      ..incomingVoiceCall = false
      ..inVoiceCall = true;
    expect(callback(), <int>[7, 19, 42]);
    final current = CmVoiceCallOwner(client);
    expect(current.callId, 43);
    client
      ..id = 8
      ..registryGeneration = 20
      ..voiceCallId = 44;
    expect(callback(), <int>[7, 19, 42]);
    expect(<int>[current.id, current.registryGeneration, current.callId],
        <int>[7, 19, 43]);
  });

  test('CM voice identity changes update retained native client state', () {
    final first = _incomingClient(19)
      ..voiceCallId = 42
      ..incomingVoiceCall = true;
    final next = Client.fromJson(first.toJson()..['voice_call_id'] = 43);
    expect(first.hasSameNativeState(next), isFalse);
    expect(first.hasSameOwner(next), isTrue);
    expect(first.hasSameTabIdentity(next), isTrue);
    final owner = CmVoiceCallOwner(first);
    first.copyNativeStateFrom(next);
    expect(first.voiceCallId, 43);
    expect(first.hasSameNativeState(next), isTrue);
    expect(first.toJson()['voice_call_id'], 43);
    expect(owner.callId, 42);
  });
}

class _ChatPeer implements FfiModel {
  @override
  final pi = PeerInfo()..username = 'Outgoing peer';

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnsupportedError('Unexpected peer access');
}

Client _incomingClient(int generation) => Client(
    7, true, false, false, 'Incoming peer', 'incoming-peer', true, true, true)
  ..registryGeneration = generation;

class _ChatServer implements ServerModel {
  @override
  final clients = [_incomingClient(19)];
  @override
  final tabController = DesktopTabController(tabType: DesktopTabType.cm);
  var jumps = 0;

  _ChatServer() {
    final tab = TabInfo(key: '7', label: 'Incoming', page: const SizedBox());
    tabController.state.value.tabs.add(tab);
  }

  @override
  void jumpTo(int id) => jumps += 1;

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnsupportedError('Unexpected server access');
}

class _ChatOwner implements FFI {
  @override
  var id = 'outgoing-peer';
  @override
  var sessionId = Uuid().v4obj();
  @override
  var clientOwnerId = Uuid().v4obj();
  @override
  var closed = false;
  @override
  final ffiModel = _ChatPeer();
  @override
  final _ChatServer serverModel = _ChatServer();

  @override
  bool isCurrentSessionOwner(UuidValue session, UuidValue owner) =>
      !closed && sessionId == session && clientOwnerId == owner;

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnsupportedError('Unexpected session access');
}

class _HeldChat extends ChatModel {
  _HeldChat(_ChatOwner owner) : super(WeakReference<FFI>(owner));

  Completer<void>? page;
  final shown = <MessageKey>[];

  @override
  Future<void> showChatPage(MessageKey key, {bool takeFocus = true}) {
    shown.add(key);
    return page?.future ?? Future<void>.value();
  }
}

class _DraftChat extends ChatModel {
  _DraftChat(_ChatOwner owner, {this.interceptSubmission = false})
      : super(WeakReference<FFI>(owner));

  @override
  final me = ChatUser(id: 'local');
  final bool interceptSubmission;
  final submitted = <String>[];

  @override
  bool send(ChatMessage message) {
    // Valid controls replace native I/O; refused sends execute the real model.
    if (!interceptSubmission) return super.send(message);
    submitted.add(message.text);
    return true;
  }
}

Future<void> _mountDraftToolbar(WidgetTester tester, _DraftChat model,
    {Widget Function(Widget)? around}) async {
  final input = Scaffold(body: ChatInput(model));
  await tester.pumpWidget(MaterialApp(
    home: around == null ? input : around(input),
  ));
}

class _ChatDelivery {
  final owner = _ChatOwner();
  late final model = _HeldChat(owner);
  final windowCalls = <String>[];
  var notifications = 0;

  _ChatDelivery() {
    model.addListener(() => notifications += 1);
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    const windowChannel = MethodChannel('window_manager');
    messenger.setMockMethodCallHandler(windowChannel, (call) async {
      windowCalls.add(call.method);
      return call.method == 'isMinimized' || call.method == 'isFocused' ? false : null;
    });
    messenger.setMockMethodCallHandler(miltiWindowChannel, (call) async {
      windowCalls.add('multi.${call.method}');
      return call.method == 'isMinimized' ? false : null;
    });
    addTearDown(() async {
      await Future<void>.delayed(Duration.zero);
      messenger.setMockMethodCallHandler(windowChannel, null);
      messenger.setMockMethodCallHandler(miltiWindowChannel, null);
      model.inputNode.dispose();
      model.dispose();
      owner.serverModel.tabController.state.value.pageController.dispose();
    });
  }

  void expectRetired() {
    expect(model.messages, isEmpty);
    expect(model.currentKey.peerId, isEmpty);
    expect(model.latestReceivedKey, isNull);
    expect(notifications, 0);
    expect(owner.serverModel.jumps, 0);
  }
}

class _PanelChat extends ChatModel {
  _PanelChat(_ChatOwner owner, {this.liveFocus = false})
      : super(WeakReference<FFI>(owner));

  final bool liveFocus;
  var focusRequests = 0;

  @override
  void requestChatInputFocus() {
    focusRequests += 1;
    if (liveFocus) super.requestChatInputFocus();
  }
}

class _ChatPanel {
  final owner = _ChatOwner();
  final bool liveFocus;
  late final model = _PanelChat(owner, liveFocus: liveFocus);
  final calls = <MethodCall>[];
  var notifications = 0;
  String? failAt;
  String? holdAt;
  final started = Completer<void>();
  final released = Completer<void>();

  String stage(MethodCall call) => call.method == 'setBounds'
      ? (call.arguments.containsKey('width') ? 'resize' : 'position')
      : call.method;

  _ChatPanel({this.liveFocus = false}) {
    model.addListener(() => notifications += 1);
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    const window = MethodChannel('window_manager');
    const screen = MethodChannel('screen_retriever');
    messenger.setMockMethodCallHandler(window, (call) async {
      calls.add(call);
      final currentStage = stage(call);
      if (currentStage == failAt) {
        failAt = null;
        throw PlatformException(code: 'panel-window-fault');
      }
      if (currentStage == holdAt) {
        holdAt = null;
        started.complete();
        await released.future;
      }
      if (call.method == 'isMinimized') return false;
      if (call.method == 'show' || call.method == 'setBounds') return null;
      throw StateError('Unexpected panel window call: ${call.method}');
    });
    messenger.setMockMethodCallHandler(screen, (call) async {
      const display = {
        'id': 1,
        'size': {'width': 1920.0, 'height': 1080.0},
        'visiblePosition': {'x': 0.0, 'y': 0.0},
      };
      switch (call.method) {
        case 'getPrimaryDisplay':
          return display;
        case 'getAllDisplays':
          return {
            'displays': [display]
          };
        case 'getCursorScreenPoint':
          return {'x': 100.0, 'y': 100.0};
        default:
          throw StateError('Unexpected panel screen call: ${call.method}');
      }
    });
    addTearDown(() {
      if (!released.isCompleted) released.complete();
      messenger.setMockMethodCallHandler(window, null);
      messenger.setMockMethodCallHandler(screen, null);
      model.inputNode.dispose();
      model.dispose();
      owner.serverModel.tabController.state.value.pageController.dispose();
    });
  }

  void clearObservations() {
    calls.clear();
    notifications = 0;
    model.focusRequests = 0;
  }

  void expectLayout(bool open, {int start = 0}) {
    final completed = calls.skip(start).toList();
    expect(completed.map(stage), ['isMinimized', 'show', 'resize', 'position']);
    expect(completed[2].arguments['width'], open ? 700.0 : 300.0);
    expect(completed[2].arguments['height'], 490.0);
    expect(completed[3].arguments['x'], open ? 1220.0 : 1620.0);
    expect(completed[3].arguments['y'], 0.0);
  }
}

class _UnusedChatOwner implements FFI {
  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnsupportedError('Chat history must not access its session');
}

ChatModel _chatModel() {
  final model = ChatModel(WeakReference<FFI>(_UnusedChatOwner()));
  addTearDown(() {
    model.inputNode.dispose();
    model.dispose();
  });
  return model;
}

Future<FocusNode> _mountChatFocusNodes(
    WidgetTester tester, ChatModel model) async {
  debugPrint = tester.binding.debugPrintOverride;
  final other = FocusNode();
  addTearDown(other.dispose);
  await tester.pumpWidget(MaterialApp(
    home: Scaffold(
      body: Column(children: [
        Focus(focusNode: model.inputNode, child: const Text('chat')),
        Focus(focusNode: other, child: const Text('other')),
      ]),
    ),
  ));
  other.requestFocus();
  await tester.pump();
  expect(other.hasPrimaryFocus, isTrue);
  return other;
}

Future<void> _unmountChatFocusNodes(WidgetTester tester) async {
  await tester.pumpWidget(const SizedBox.shrink());
  await tester.pump(const Duration(seconds: 1));
}

void main() {
  _voiceOwnerTests();
  TestWidgetsFlutterBinding.ensureInitialized();
  testWidgets('chat delayed focus preserves current and disabled node behavior',
      (tester) async {
    final model = _chatModel();
    final other = await _mountChatFocusNodes(tester, model);
    try {
      model.requestChatInputFocus();
      await tester.pump(const Duration(milliseconds: 99));
      expect(other.hasPrimaryFocus, isTrue);
      await tester.pump(const Duration(milliseconds: 1));
      expect(model.inputNode.hasPrimaryFocus, isTrue);
      other.requestFocus();
      model.inputNode.canRequestFocus = false;
      await tester.pump();
      model.requestChatInputFocus();
      await tester.pump(const Duration(milliseconds: 100));
      expect(other.hasPrimaryFocus, isTrue);
      model.inputNode.canRequestFocus = true;
      model.requestChatInputFocus();
      await tester.pump(const Duration(milliseconds: 100));
      expect(model.inputNode.hasPrimaryFocus, isTrue);
    } finally {
      await _unmountChatFocusNodes(tester);
    }
  });

  for (final retirement in [
    'overlay unblock',
    'overlay replacement',
    'window hide',
    'overlay hide',
    'session close'
  ]) {
    testWidgets(
        'chat delayed focus retires on $retirement and allows reopening',
        (tester) async {
      final model = _chatModel();
      final overlay = BlockableOverlayState();
      model.setOverlayState(overlay);
      overlay.setMiddleBlocked(true);
      final other = await _mountChatFocusNodes(tester, model);
      try {
        model.requestChatInputFocus();
        await tester.pump(const Duration(milliseconds: 50));
        switch (retirement) {
          case 'overlay unblock':
            overlay.setMiddleBlocked(false);
            break;
          case 'overlay replacement':
            model.setOverlayState(BlockableOverlayState());
            break;
          case 'window hide':
            model.hideChatWindowOverlay();
            break;
          case 'overlay hide':
            model.hideChatOverlay();
            break;
          case 'session close':
            model.close();
            break;
        }
        await tester.pump(const Duration(milliseconds: 100));
        expect(other.hasPrimaryFocus, isTrue);
        model.requestChatInputFocus();
        await tester.pump(const Duration(milliseconds: 100));
        expect(model.inputNode.hasPrimaryFocus, isTrue);
      } finally {
        await _unmountChatFocusNodes(tester);
      }
    });
  }

  testWidgets('chat delayed focus keeps only the latest request',
      (tester) async {
    final model = _chatModel();
    final other = await _mountChatFocusNodes(tester, model);
    try {
      model.requestChatInputFocus();
      await tester.pump(const Duration(milliseconds: 50));
      model.requestChatInputFocus();
      await tester.pump(const Duration(milliseconds: 50));
      expect(other.hasPrimaryFocus, isTrue);
      await tester.pump(const Duration(milliseconds: 49));
      expect(other.hasPrimaryFocus, isTrue);
      await tester.pump(const Duration(milliseconds: 1));
      expect(model.inputNode.hasPrimaryFocus, isTrue);
    } finally {
      await _unmountChatFocusNodes(tester);
    }
  });

  testWidgets('chat delayed focus disposal retires and refuses later requests',
      (tester) async {
    final owner = _UnusedChatOwner();
    final model = ChatModel(WeakReference<FFI>(owner));
    final other = await _mountChatFocusNodes(tester, model);
    var disposed = false;
    try {
      model.requestChatInputFocus();
      await tester.pump(const Duration(milliseconds: 50));
      model.dispose();
      disposed = true;
      await tester.pump(const Duration(milliseconds: 100));
      expect(other.hasPrimaryFocus, isTrue);
      model.requestChatInputFocus();
      await tester.pump(const Duration(milliseconds: 100));
      expect(other.hasPrimaryFocus, isTrue);
    } finally {
      await _unmountChatFocusNodes(tester);
      model.inputNode.dispose();
      if (!disposed) model.dispose();
    }
  });

  testWidgets('chat panel closing retires focus before a held window reply',
      (tester) async {
    final panel = _ChatPanel(liveFocus: true);
    final other = await _mountChatFocusNodes(tester, panel.model);
    Future<dynamic>? closing;
    try {
      await panel.model.toggleCMSidePage();
      expect(panel.model.isShowCMSidePage, isTrue);
      panel.holdAt = 'resize';
      closing = panel.model.toggleCMSidePage();
      await panel.started.future;
      await tester.pump(const Duration(milliseconds: 150));
      expect(other.hasPrimaryFocus, isTrue);
      panel.released.complete();
      await closing;
      expect(panel.model.isShowCMSidePage, isFalse);
      await panel.model.toggleCMSidePage();
      await tester.pump(const Duration(milliseconds: 100));
      expect(panel.model.inputNode.hasPrimaryFocus, isTrue);
    } finally {
      if (!panel.released.isCompleted) panel.released.complete();
      await closing;
      await _unmountChatFocusNodes(tester);
    }
  });

  test('chat overlay keeps one listener and current focus behavior', () {
    final model = _chatModel();
    final overlay = BlockableOverlayState();
    for (var binding = 0; binding < 20; binding++) {
      model.setOverlayState(overlay);
    }
    expect(overlay.middleBlocked.subject.length, 1);
    overlay.setMiddleBlocked(true);
    expect(model.isWindowFocus.value, isTrue);
    overlay.setMiddleBlocked(false);
    expect(model.isWindowFocus.value, isFalse);
    model.isWindowFocus.value = true;
    overlay.setMiddleBlocked(true);
    expect(model.isWindowFocus.value, isTrue);
  });

  test('chat overlay replacement retires the previous focus listener', () {
    final model = _chatModel();
    final previous = BlockableOverlayState();
    final current = BlockableOverlayState();
    model.setOverlayState(previous);
    previous.setMiddleBlocked(true);
    model.setOverlayState(current);
    current.setMiddleBlocked(true);
    previous.setMiddleBlocked(false);
    expect(model.isWindowFocus.value, isTrue);
    expect(previous.middleBlocked.subject.hasListeners, isFalse);
    expect(current.middleBlocked.subject.length, 1);
    current.setMiddleBlocked(false);
    expect(model.isWindowFocus.value, isFalse);
  });

  test('chat overlay replacement during delivery revokes the old callback',
      () async {
    final model = _chatModel();
    final previous = BlockableOverlayState();
    final current = BlockableOverlayState();
    final replacing = previous.middleBlocked.listen((blocked) {
      if (!blocked) model.setOverlayState(current);
    });
    addTearDown(replacing.cancel);
    model.setOverlayState(previous);
    previous.setMiddleBlocked(true);
    previous.setMiddleBlocked(false);
    expect(model.isWindowFocus.value, isTrue);
    await Future<void>.delayed(Duration.zero);
    expect(previous.middleBlocked.subject.length, 1);
    expect(current.middleBlocked.subject.length, 1);
    current.setMiddleBlocked(true);
    current.setMiddleBlocked(false);
    expect(model.isWindowFocus.value, isFalse);
  });

  test('chat disposal during overlay delivery retires and refuses bindings',
      () async {
    final owner = _UnusedChatOwner();
    final model = ChatModel(WeakReference<FFI>(owner));
    final overlay = BlockableOverlayState();
    var disposed = false;
    void dispose() {
      if (disposed) return;
      disposed = true;
      model.inputNode.dispose();
      model.dispose();
    }

    addTearDown(dispose);
    final closing = overlay.middleBlocked.listen((blocked) {
      if (!blocked) dispose();
    });
    addTearDown(closing.cancel);
    model.setOverlayState(overlay);
    overlay.setMiddleBlocked(true);
    overlay.setMiddleBlocked(false);
    expect(model.isWindowFocus.value, isTrue);
    await Future<void>.delayed(Duration.zero);
    expect(overlay.middleBlocked.subject.length, 1);
    final replacement = BlockableOverlayState();
    model.setOverlayState(replacement);
    replacement.setMiddleBlocked(true);
    replacement.setMiddleBlocked(false);
    expect(replacement.middleBlocked.subject.hasListeners, isFalse);
    expect(model.isWindowFocus.value, isTrue);
  });

  late Peers peers;
  late DebugPrintCallback previousDebugPrint;
  final diagnostics = <String?>[];
  var notifications = 0;

  setUp(() {
    peers = Peers(
      name: 'peer-decode-test',
      loadEvent: 'test-peer-decode',
    );
    diagnostics.clear();
    notifications = 0;
    peers.addListener(() => notifications += 1);
    previousDebugPrint = debugPrint;
    debugPrint = (message, {wrapWidth}) => diagnostics.add(message);
  });

  tearDown(() {
    debugPrint = previousDebugPrint;
    peers.dispose();
  });

  test('CM close batch retains rows after accepted submissions', () async {
    final first = _incomingClient(19);
    final second = _incomingClient(20)..id = 8;
    final clients = [first, second];
    final calls = <List<int>>[];
    await requestCmClientClosures(clients, (id, generation) async {
      calls.add([id, generation]);
      return true;
    });
    expect(calls, [
      [7, 19],
      [8, 20]
    ]);
    expect(clients, [same(first), same(second)]);
    expect(clients.every((client) => !client.disconnected), isTrue);
  });

  test('CM close batch refuses a false native result', () async {
    final client = _incomingClient(19);
    final clients = [client];
    await expectLater(requestCmClientClosures(clients, (_, __) async => false),
        throwsStateError);
    expect(clients.single, same(client));
    expect(client.disconnected, isFalse);
  });

  test('CM close batch waits for all mixed results', () async {
    final clients = [_incomingClient(19), _incomingClient(20)..id = 8];
    final first = Completer<bool>();
    final second = Completer<bool>();
    var settled = false;
    final close = requestCmClientClosures(
        clients, (id, _) => id == 7 ? first.future : second.future);
    close.then<void>((_) {
      settled = true;
    }, onError: (Object _) {
      settled = true;
    });
    final checked = expectLater(close, throwsStateError);
    first.complete(false);
    await Future<void>.delayed(Duration.zero);
    expect(settled, isFalse);
    expect(clients, hasLength(2));
    second.complete(true);
    await checked;
    expect(settled, isTrue);
    expect(clients, hasLength(2));
  });

  test('CM close batch joins requests after a bridge error', () async {
    final clients = [_incomingClient(19), _incomingClient(20)..id = 8];
    final first = Completer<bool>();
    final calls = <int>[];
    var settled = false;
    final close = requestCmClientClosures(clients, (id, _) {
      calls.add(id);
      if (id == 8) throw StateError('synthetic bridge failure');
      return first.future;
    });
    close.then<void>((_) {
      settled = true;
    }, onError: (Object _) {
      settled = true;
    });
    final checked = expectLater(close, throwsStateError);
    await Future<void>.delayed(Duration.zero);
    expect(calls, [7, 8]);
    expect(settled, isFalse);
    first.complete(true);
    await checked;
    expect(settled, isTrue);
    expect(clients, hasLength(2));
  });

  test('CM close batch captures owners before replacement', () async {
    final clients = [_incomingClient(19)];
    final reply = Completer<bool>();
    final calls = <List<int>>[];
    final close = requestCmClientClosures(clients, (id, generation) {
      calls.add([id, generation]);
      return reply.future;
    });
    final replacement = _incomingClient(20);
    clients[0] = replacement;
    reply.complete(true);
    await close;
    expect(calls, [
      [7, 19]
    ]);
    expect(clients.single, same(replacement));
    expect(replacement.disconnected, isFalse);
  });

  test('CM close batch accepts empty and disconnected snapshots', () async {
    var calls = 0;
    await requestCmClientClosures([], (_, __) async {
      calls += 1;
      return true;
    });
    expect(calls, 0);
    final history = _incomingClient(19)..disconnected = true;
    final clients = [history];
    await requestCmClientClosures(clients, (_, __) async {
      calls += 1;
      return false;
    });
    expect(calls, 0);
    expect(clients.single, same(history));
  });

  for (final caseName in [
    'missing client',
    'reused id',
    'invalid generation',
    'disconnected client'
  ]) {
    testWidgets('chat draft survives $caseName at both send inputs',
        (tester) async {
      debugPrint = tester.binding.debugPrintOverride;
      final owner = _ChatOwner();
      final model = _DraftChat(owner);
      final key = MessageKey('incoming-peer', 7);
      final prior = ChatMessage(
        user: ChatUser(id: 'incoming-peer'),
        text: 'Retained history',
        createdAt: DateTime.utc(2026),
      );
      model.insertMessage(key, prior);
      final body = model.messages[key]!;
      if (caseName == 'missing client') {
        owner.serverModel.clients.clear();
      } else if (caseName == 'reused id') {
        owner.serverModel.clients[0] = _incomingClient(20)
          ..peerId = 'replacement-peer';
      } else if (caseName == 'invalid generation') {
        owner.serverModel.clients[0].registryGeneration = 0;
      } else {
        owner.serverModel.clients[0].disconnected = true;
      }
      try {
        await _mountDraftToolbar(tester, model);
        const draft = '  Unsent draft  ';
        await tester.enterText(find.byType(TextField), draft);
        await tester.pump();
        await tester.sendKeyEvent(LogicalKeyboardKey.enter);
        final afterKeyboard = model.textController.text;
        await tester.enterText(find.byType(TextField), draft);
        await tester.pump();
        await tester.tap(find.byIcon(Icons.send));
        await tester.pump();
        final afterButton = model.textController.text;

        expect([afterKeyboard, afterButton], [draft, draft],
            reason: 'Both send inputs must retain a refused draft');
        expect(model.messages[key], same(body));
        expect(body.chatMessages, [prior]);
        expect(model.currentKey, same(key));
        expect(model.submitted, isEmpty);
        expect(tester.takeException(), isNull);
      } finally {
        await tester.pumpWidget(const SizedBox());
        model.inputNode.dispose();
        model.dispose();
        owner.serverModel.tabController.state.value.pageController.dispose();
      }
    });

    test('chat send refuses $caseName before bridge dispatch', () {
      final delivery = _ChatDelivery();
      final key = MessageKey('incoming-peer', 7);
      final prior = ChatMessage(
        user: ChatUser(id: 'incoming-peer'),
        text: 'Retained history',
        createdAt: DateTime.utc(2026),
      );
      delivery.model.insertMessage(key, prior);
      final body = delivery.model.messages[key]!;
      if (caseName == 'missing client') {
        delivery.owner.serverModel.clients.clear();
      } else if (caseName == 'reused id') {
        delivery.owner.serverModel.clients[0] = _incomingClient(20)
          ..peerId = 'replacement-peer';
      } else if (caseName == 'invalid generation') {
        delivery.owner.serverModel.clients[0].registryGeneration = 0;
      } else {
        delivery.owner.serverModel.clients[0].disconnected = true;
      }
      final message = ChatMessage(
        user: ChatUser(id: 'local'),
        text: '  Unsent draft  ',
        createdAt: DateTime.utc(2026),
      );

      expect(() => delivery.model.send(message), returnsNormally);

      expect(message.text, '  Unsent draft  ');
      expect(delivery.model.messages[key], same(body));
      expect(body.chatMessages, [prior]);
      expect(delivery.model.currentKey, same(key));
      expect(delivery.notifications, 0);
      expect(delivery.model.inputNode.hasFocus, isFalse);
      expect(delivery.windowCalls, isEmpty);
    });
  }

  testWidgets('chat shows both sides, each day once, and the way back down',
      (tester) async {
    debugPrint = tester.binding.debugPrintOverride;
    final me = ChatUser(id: 'me');
    final peer = ChatUser(id: 'peer');
    final messages = [
      for (var i = 0; i < 60; i++)
        ChatMessage(
          user: i.isEven ? me : peer,
          text: 'message $i\nhttps://example.org',
          createdAt: DateTime.utc(2026, 1, i < 58 ? 1 : 2, 12),
        )
    ].reversed.toList();
    await tester.pumpWidget(MaterialApp(
        home: Scaffold(body: ChatMessages(messages: messages, me: me))));
    final own = tester.getRect(find.textContaining('message 58'));
    final other = tester.getRect(find.textContaining('message 59'));
    expect(own.left, greaterThan(other.left));
    expect(other.top, greaterThan(own.top));
    expect(find.textContaining('Jan 2'), findsOneWidget);
    expect(find.byIcon(Icons.arrow_downward), findsNothing);

    await tester.drag(find.byType(ListView), const Offset(0, 900));
    await tester.pumpAndSettle();
    expect(find.textContaining('message 59'), findsNothing);
    await tester.tap(find.byIcon(Icons.arrow_downward));
    await tester.pumpAndSettle();
    expect(find.textContaining('message 59'), findsOneWidget);
    expect(find.byIcon(Icons.arrow_downward), findsNothing);
    expect(tester.takeException(), isNull);
  });

  for (final direction in ['incoming', 'outgoing']) {
    testWidgets('chat draft clears accepted $direction sends at both inputs',
        (tester) async {
      debugPrint = tester.binding.debugPrintOverride;
      final owner = _ChatOwner();
      final model = _DraftChat(owner, interceptSubmission: true);
      final key = MessageKey(
          direction == 'incoming' ? 'incoming-peer' : 'outgoing-peer',
          direction == 'incoming' ? 7 : ChatModel.clientModeID);
      model.insertMessage(
          key,
          ChatMessage(
            user: ChatUser(id: key.peerId),
            text: 'Retained history',
            createdAt: DateTime.utc(2026),
          ));
      try {
        await _mountDraftToolbar(tester, model);
        await tester.enterText(find.byType(TextField), 'Keyboard draft');
        await tester.pump();
        await tester.sendKeyEvent(LogicalKeyboardKey.enter);
        expect(model.textController.text, isEmpty);
        expect(model.submitted, ['Keyboard draft']);

        await tester.enterText(find.byType(TextField), 'Button draft');
        await tester.pump();
        await tester.tap(find.byIcon(Icons.send));
        await tester.pump();
        expect(model.textController.text, isEmpty);
        expect(model.submitted, ['Keyboard draft', 'Button draft']);
        expect(tester.takeException(), isNull);
      } finally {
        await tester.pumpWidget(const SizedBox());
        model.inputNode.dispose();
        model.dispose();
        owner.serverModel.tabController.state.value.pageController.dispose();
      }
    });
  }

  for (final side in ['left', 'right']) {
    testWidgets('chat Shift Enter preserves the draft with $side Shift',
        (tester) async {
      debugPrint = tester.binding.debugPrintOverride;
      final owner = _ChatOwner();
      final model = _DraftChat(owner, interceptSubmission: true);
      final shift = side == 'left'
          ? LogicalKeyboardKey.shiftLeft
          : LogicalKeyboardKey.shiftRight;
      final enterResults = <KeyEventResult>[];
      final handler = model.inputNode.onKey!;
      model.inputNode.onKey = (node, event) {
        final result = handler(node, event);
        if (event.logicalKey == LogicalKeyboardKey.enter) {
          enterResults.add(result);
        }
        return result;
      };
      try {
        await _mountDraftToolbar(tester, model);
        await tester.enterText(find.byType(TextField), 'Multiline draft');
        await tester.pump();
        await tester.sendKeyDownEvent(shift);
        await tester.sendKeyEvent(LogicalKeyboardKey.enter);
        await tester.sendKeyUpEvent(shift);

        expect(enterResults, [KeyEventResult.ignored, KeyEventResult.ignored]);
        expect(model.submitted, isEmpty);
        expect(model.textController.text, 'Multiline draft');
        expect(model.inputNode.hasFocus, isTrue);
        expect(tester.takeException(), isNull);
      } finally {
        await tester.pumpWidget(const SizedBox());
        model.inputNode.dispose();
        model.dispose();
        owner.serverModel.tabController.state.value.pageController.dispose();
      }
    });
  }

  testWidgets('chat releasing Shift while Enter is held cannot send',
      (tester) async {
    debugPrint = tester.binding.debugPrintOverride;
    final owner = _ChatOwner();
    final model = _DraftChat(owner, interceptSubmission: true);
    try {
      await _mountDraftToolbar(tester, model);
      await tester.enterText(find.byType(TextField), 'Still composing');
      await tester.pump();
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      final afterShift = model.textController.text;
      await tester.sendKeyUpEvent(LogicalKeyboardKey.enter);

      expect(model.submitted, isEmpty);
      expect(afterShift, 'Still composing');
      expect(model.textController.text, 'Still composing');
      expect(tester.takeException(), isNull);
    } finally {
      await tester.pumpWidget(const SizedBox());
      model.inputNode.dispose();
      model.dispose();
      owner.serverModel.tabController.state.value.pageController.dispose();
    }
  });

  testWidgets('what the owner types elsewhere never goes to a viewer that writes to him',
      (tester) async {
    debugPrint = tester.binding.debugPrintOverride;
    final previousType = desktopType;
    desktopType = DesktopType.cm;
    addTearDown(() => desktopType = previousType);
    final panel = _ChatPanel();
    final window = <String>[];
    var isFocused = false;
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        const MethodChannel('window_manager'), (call) async {
      window.add(call.method);
      return call.method == 'isFocused' ? isFocused : null;
    });
    final owner = panel.owner;
    final model = _DraftChat(owner, interceptSubmission: true)
      ..isConnManager = true;
    try {
      await _mountDraftToolbar(tester, model, around: unaskedWindow.around);
      // He has written to this viewer before, and there is still a draft in the field.
      await tester.enterText(find.byType(TextField), 'draft');
      await tester.pump();
      expect(model.inputNode.hasFocus, isTrue);
      unaskedWindow.onWindowBlur();
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      await tester.pump();

      for (var i = 0; i < 8; i++) {
        await model.receive(7, 'message $i');
        // The desktop gives the window the keyboard, and he types on.
        tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
        unaskedWindow.onWindowFocus();
        await tester.pump(const Duration(milliseconds: 200));
        for (final key in [LogicalKeyboardKey.keyP, LogicalKeyboardKey.tab, LogicalKeyboardKey.enter]) {
          await tester.sendKeyEvent(key);
        }
        expect(model.inputNode.hasFocus, isFalse);
        expect(tester.testTextInput.hasAnyClients, isFalse);
      }
      expect(model.submitted, isEmpty);
      expect(model.textController.text, 'draft');
      expect(window, isNot(contains('focus')));
      expect(window, isNot(contains('show')));

      // Now he comes to the window and answers.
      await tester.tap(find.byType(TextField));
      await tester.pump();
      isFocused = true;
      await model.receive(7, 'last message');
      expect(model.inputNode.hasFocus, isTrue);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      expect(model.submitted, ['draft']);
    } finally {
      await tester.pumpWidget(const SizedBox());
      model.inputNode.dispose();
      model.dispose();
    }
  });

  testWidgets('chat held Enter cannot submit a later draft', (tester) async {
    debugPrint = tester.binding.debugPrintOverride;
    final owner = _ChatOwner();
    final model = _DraftChat(owner, interceptSubmission: true);
    try {
      await _mountDraftToolbar(tester, model);
      await tester.enterText(find.byType(TextField), 'First draft');
      await tester.pump();
      await tester.sendKeyDownEvent(LogicalKeyboardKey.enter);
      expect(model.submitted, ['First draft']);
      expect(model.textController.text, isEmpty);

      await tester.enterText(find.byType(TextField), 'Repeat draft');
      await tester.sendKeyRepeatEvent(LogicalKeyboardKey.enter);
      final afterRepeat = model.textController.text;
      await tester.enterText(find.byType(TextField), 'Other key draft');
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
      final afterOtherKey = model.textController.text;
      await tester.enterText(find.byType(TextField), 'Release draft');
      await tester.sendKeyUpEvent(LogicalKeyboardKey.enter);
      final afterRelease = model.textController.text;
      final beforeFreshPress = List<String>.of(model.submitted);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);

      expect(beforeFreshPress, ['First draft']);
      expect(afterRepeat, 'Repeat draft');
      expect(afterOtherKey, 'Other key draft');
      expect(afterRelease, 'Release draft');
      expect(model.submitted, ['First draft', 'Release draft']);
      expect(model.textController.text, isEmpty);
      expect(tester.takeException(), isNull);
    } finally {
      await tester.pumpWidget(const SizedBox());
      model.inputNode.dispose();
      model.dispose();
      owner.serverModel.tabController.state.value.pageController.dispose();
    }
  });

  test('chat panel completes repeated open and close transitions', () async {
    final panel = _ChatPanel();
    for (var cycle = 0; cycle < 3; cycle++) {
      for (final open in [true, false]) {
        panel.clearObservations();
        panel.owner.serverModel.clients.single.unreadChatMessageCount.value = 9;
        await panel.model.toggleCMSidePage();
        expect(panel.model.isShowCMSidePage, open);
        expect(panel.notifications, 1);
        expect(panel.model.focusRequests, open ? 1 : 0);
        expect(
            panel.owner.serverModel.clients.single.unreadChatMessageCount.value,
            open ? 0 : 9);
        panel.expectLayout(open);
      }
    }
  });

  test('a message opens the chat panel and takes neither focus nor keyboard', () async {
    final panel = _ChatPanel();
    await panel.model.toggleCMSidePage(takeFocus: false);
    expect(panel.model.isShowCMSidePage, isTrue);
    expect(panel.model.focusRequests, 0);
    expect(panel.calls.map((call) => call.method), isNot(contains('show')));
    expect(panel.calls.map((call) => call.method), isNot(contains('focus')));
  });

  test('a window that cannot move itself keeps its size and its chat', () async {
    ChatModel.cmSidePageStays = true;
    addTearDown(() => ChatModel.cmSidePageStays = false);
    final panel = _ChatPanel();
    final client = panel.owner.serverModel.clients.single;
    for (var click = 0; click < 2; click++) {
      client.unreadChatMessageCount.value = 9;
      expect(panel.model.isShowCMSidePage, isTrue);
      await panel.model.toggleCMSidePage();
      expect(panel.model.isShowCMSidePage, isTrue);
      expect(client.unreadChatMessageCount.value, 0);
    }
    expect(panel.model.focusRequests, 2);
    expect(panel.calls.map((call) => call.method), isNot(contains('setBounds')));
  });

  for (final wasOpen in [false, true]) {
    final priorState = wasOpen ? 'open' : 'closed';
    for (final failure in ['show', 'resize', 'position']) {
      test(
          'chat panel preserves $priorState state and retries $failure failure',
          () async {
        final panel = _ChatPanel();
        if (wasOpen) await panel.model.toggleCMSidePage();
        panel.clearObservations();
        final client = panel.owner.serverModel.clients.single;
        client.unreadChatMessageCount.value = 9;
        panel.failAt = failure;

        final errorMatcher = isA<PlatformException>()
            .having((error) => error.code, 'code', 'panel-window-fault');
        await expectLater(
            panel.model.toggleCMSidePage(), throwsA(errorMatcher));
        final stateAfterFailure = panel.model.isShowCMSidePage;
        final unreadAfterFailure = client.unreadChatMessageCount.value;
        final focusAfterFailure = panel.model.focusRequests;
        final notificationsAfterFailure = panel.notifications;
        final failedCalls = panel.calls.length;
        await panel.model.toggleCMSidePage();

        expect(stateAfterFailure, wasOpen);
        expect(unreadAfterFailure, 9);
        expect(focusAfterFailure, 0);
        expect(notificationsAfterFailure, 0);
        expect(panel.model.isShowCMSidePage, !wasOpen);
        expect(client.unreadChatMessageCount.value, wasOpen ? 9 : 0);
        expect(panel.model.focusRequests, wasOpen ? 0 : 1);
        expect(panel.notifications, 1);
        panel.expectLayout(!wasOpen, start: failedCalls);
      });
    }

    test('chat panel serializes $priorState transition until native completion',
        () async {
      final panel = _ChatPanel();
      if (wasOpen) await panel.model.toggleCMSidePage();
      panel.clearObservations();
      panel.owner.serverModel.clients.single.unreadChatMessageCount.value = 9;
      panel.holdAt = 'resize';
      final first = panel.model.toggleCMSidePage();
      await panel.started.future.timeout(const Duration(seconds: 2));
      final pendingState = panel.model.isShowCMSidePage;
      final pendingUnread =
          panel.owner.serverModel.clients.single.unreadChatMessageCount.value;
      final pendingNotifications = panel.notifications;
      final pendingFocus = panel.model.focusRequests;
      final pendingCalls = panel.calls.length;
      try {
        await panel.model.toggleCMSidePage();
        expect(panel.calls.length, pendingCalls);
      } finally {
        panel.released.complete();
        await first;
      }

      expect(pendingState, wasOpen);
      expect(pendingUnread, 9);
      expect(pendingNotifications, 0);
      expect(pendingFocus, 0);
      expect(panel.model.isShowCMSidePage, !wasOpen);
      expect(panel.notifications, 1);
      expect(panel.model.focusRequests, wasOpen ? 0 : 1);
      panel.expectLayout(!wasOpen);
    });
  }

  test('chat delivery keeps a live outgoing owner', () async {
    final delivery = _ChatDelivery();
    delivery.model.page = Completer<void>();
    final task = delivery.model.receive(ChatModel.clientModeID, 'Outgoing');
    expect(delivery.model.shown.single.peerId, delivery.owner.id);
    expect(delivery.model.messages, isEmpty);
    delivery.model.page!.complete();
    await task;

    final key = delivery.model.messages.keys.single;
    expect(key.isOut, isTrue);
    expect(key.peerId, delivery.owner.id);
    expect(delivery.model.messages[key]!.chatMessages.single.text, 'Outgoing');
    expect(delivery.model.messages[key]!.chatUser.firstName, 'Outgoing peer');
    expect(delivery.model.latestReceivedKey, key);
    expect(delivery.notifications, 1);
    expect(delivery.windowCalls, isEmpty);
  });

  for (final retirement in ['close', 'session', 'ui']) {
    test('chat delivery refuses outgoing $retirement after page wait',
        () async {
      final delivery = _ChatDelivery();
      delivery.model.page = Completer<void>();
      final task = delivery.model.receive(ChatModel.clientModeID, 'Retired');
      expect(delivery.model.shown, hasLength(1));
      if (retirement == 'close') {
        delivery.owner.closed = true;
      } else if (retirement == 'session') {
        delivery.owner.sessionId = Uuid().v4obj();
        delivery.owner.id = 'replacement-peer';
      } else {
        delivery.owner.clientOwnerId = Uuid().v4obj();
      }
      delivery.model.page!.complete();
      await task;

      delivery.expectRetired();
      expect(delivery.windowCalls, isEmpty);
    });
  }

  test('chat delivery counts nothing for a retired outgoing owner',
      () async {
    final delivery = _ChatDelivery();
    final tabs = DesktopTabController(tabType: DesktopTabType.remoteScreen);
    tabs.state.value.tabs.addAll([
      TabInfo(key: delivery.owner.id, label: 'Peer', page: const SizedBox()),
      TabInfo(key: 'selected', label: 'Other', page: const SizedBox()),
    ]);
    tabs.state.value.selected = 1;
    Get.put<DesktopTabController>(tabs);
    UnreadChatCountState.init(delivery.owner.id);
    addTearDown(() {
      UnreadChatCountState.delete(delivery.owner.id);
      Get.delete<DesktopTabController>();
      tabs.state.value.pageController.dispose();
    });
    delivery.model.page = Completer<void>();
    final task = delivery.model.receive(ChatModel.clientModeID, 'Retired');
    expect(delivery.model.shown, hasLength(1));
    delivery.owner.closed = true;
    delivery.model.page!.complete();
    await task;

    delivery.expectRetired();
    expect(UnreadChatCountState.find(delivery.owner.id).value, 0);
    expect(delivery.windowCalls, isEmpty);
  });

  test('chat delivery keeps a live incoming generation', () async {
    final previousType = desktopType;
    desktopType = DesktopType.cm;
    addTearDown(() => desktopType = previousType);
    final delivery = _ChatDelivery();
    delivery.model.page = Completer<void>();
    final task = delivery.model.receive(7, 'Incoming');
    // The window answers one question after the other before the page opens.
    for (var turn = 0; turn < 5; turn++) {
      await Future<void>.delayed(Duration.zero);
    }
    expect(delivery.model.shown.single.peerId, 'incoming-peer');
    delivery.owner.sessionId = Uuid().v4obj();
    delivery.model.page!.complete();
    await task;
    await Future<void>.delayed(Duration.zero);

    final key = delivery.model.messages.keys.single;
    expect(key.isOut, isFalse);
    expect(key.peerId, 'incoming-peer');
    expect(delivery.model.messages[key]!.chatMessages.single.text, 'Incoming');
    expect(delivery.model.messages[key]!.chatUser.firstName, 'Incoming peer');
    expect(delivery.model.latestReceivedKey, key);
    expect(delivery.notifications, 1);
    expect(delivery.owner.serverModel.jumps, 1);
    // It comes forward without the keyboard, in which the owner may be typing a password for another program.
    expect(delivery.windowCalls, ['isFocused', 'showUnasked']);
  });

  test('chat delivery refuses replaced incoming generation after page wait',
      () async {
    final delivery = _ChatDelivery();
    delivery.model.page = Completer<void>();
    final task = delivery.model.receive(7, 'Retired');
    expect(delivery.model.shown, hasLength(1));
    delivery.owner.serverModel.clients[0] = _incomingClient(20);
    delivery.model.page!.complete();
    await task;
    await Future<void>.delayed(Duration.zero);

    delivery.expectRetired();
    expect(delivery.windowCalls, isEmpty);
  });

  test('chat delivery refuses replaced incoming generation after CM wait',
      () async {
    final delivery = _ChatDelivery();
    final previousType = desktopType;
    desktopType = DesktopType.cm;
    addTearDown(() => desktopType = previousType);
    final task = delivery.model.receive(7, 'Retired');
    expect(delivery.model.shown, isEmpty);
    delivery.owner.serverModel.clients[0] = _incomingClient(20);
    await task;
    await Future<void>.delayed(Duration.zero);

    delivery.expectRetired();
    expect(delivery.model.shown, isEmpty);
    expect(delivery.windowCalls, isEmpty);
  });

  test('chat reset clears outgoing bodies and preserves incoming history', () {
    final model = _chatModel();
    final keys = [
      MessageKey('same-peer', 7),
      MessageKey('other-incoming-peer', 8),
      MessageKey('same-peer', ChatModel.clientModeID),
      MessageKey('other-outgoing-peer', ChatModel.clientModeID),
    ];
    final messages = <ChatMessage>[];
    for (final key in keys) {
      final message = ChatMessage(
        user: ChatUser(id: key.peerId, firstName: 'Retained name'),
        text: 'Prior session ${key.connId}',
        createdAt: DateTime.utc(2026),
      );
      messages.add(message);
      model.insertMessage(key, message);
    }
    final bodies = keys.map((key) => model.messages[key]!).toList();
    final lists = bodies.map((body) => body.chatMessages).toList();
    expect(model.currentKey, same(keys.first));

    model.resetClientMode();

    expect(model.messages.keys, orderedEquals(keys));
    expect(model.currentKey, same(keys.first));
    for (var i = 0; i < keys.length; i++) {
      expect(model.messages[keys[i]], same(bodies[i]));
      expect(bodies[i].chatMessages, same(lists[i]));
      expect(bodies[i].chatUser, same(messages[i].user));
      expect(bodies[i].chatUser.firstName, 'Retained name');
      if (!keys[i].isOut) {
        expect(lists[i], [messages[i]]);
      }
    }
    expect(lists[2], isEmpty);
    expect(lists[3], isEmpty);
  });

  test('chat reset supports empty repeated and reused session histories', () {
    final model = _chatModel();
    final invalidSelection = model.currentKey;
    model.resetClientMode();
    expect(model.messages, isEmpty);
    expect(model.currentKey, same(invalidSelection));

    final outgoing = MessageKey('same-peer', ChatModel.clientModeID);
    final incoming = MessageKey('same-peer', 7);
    final received = ChatMessage(
      user: ChatUser(id: 'same-peer'),
      text: 'Incoming retained across reconnect',
      createdAt: DateTime.utc(2026),
    );
    model.insertMessage(incoming, received);
    final incomingBody = model.messages[incoming]!;
    for (var cycle = 0; cycle < 3; cycle++) {
      final sent = ChatMessage(
        user: ChatUser(id: 'local'),
        text: 'Outgoing session $cycle',
        createdAt: DateTime.utc(2026),
      );
      model.insertMessage(outgoing, sent);
      expect(model.messages[outgoing]!.chatMessages, [sent]);
      model.resetClientMode();
      model.resetClientMode();
      expect(model.messages[outgoing]!.chatMessages, isEmpty);
      expect(model.messages[incoming], same(incomingBody));
      expect(incomingBody.chatMessages, [received]);
    }
    final reconnected = MessageKey('same-peer', 19);
    model.updateConnIdOfKey(reconnected);
    expect(model.messages[reconnected], same(incomingBody));
    expect(model.messages.keys.where((key) => !key.isOut).single,
        same(reconnected));
    model.resetClientMode();
    expect(incomingBody.chatMessages, [received]);
  });

  test('peer decode redacts malformed JSON exception content', () {
    const secret = 'SyntheticPrivatePeerNote';
    const malformed = '[{"note":"$secret"';
    expect(
      () => jsonDecode(malformed),
      throwsA(isA<FormatException>().having(
        (error) => error.toString(),
        'rendered exception',
        contains(secret),
      )),
    );

    peers.updatePeers({'peers': malformed});

    expect(peers.peers, isEmpty);
    expect(notifications, 0);
    expect(diagnostics, ['peers(): invalid peer data']);
    expect(diagnostics.join(), isNot(contains(secret)));
  });

  test('peer decode redacts invalid shapes and field values', () {
    const secret = 'SyntheticPrivatePeerValue';
    final invalid = <Object>[
      {'note': secret},
      [secret],
      [
        {
          'id': '192.0.2.7:21118',
          'username': [secret]
        }
      ],
      [
        {
          'id': '192.0.2.7:21118',
          'alias': [secret]
        }
      ],
    ];
    for (final value in invalid) {
      peers.updatePeers({'peers': jsonEncode(value)});
      expect(peers.peers, isEmpty);
    }

    expect(notifications, 0);
    expect(
        diagnostics, List.filled(invalid.length, 'peers(): invalid peer data'));
    expect(diagnostics.join(), isNot(contains(secret)));
  });

  test('peer decode preserves valid metadata and recovers after refusal', () {
    const metadata = {
      'id': '192.0.2.7:21118',
      'username': 'local-user',
      'hostname': 'local-host',
      'platform': 'Linux',
      'alias': 'Local peer',
    };
    final valid = jsonEncode([metadata]);
    peers.updatePeers({'peers': valid, 'ids': 'next,other'});
    expect(peers.restPeerIds, ['next', 'other']);
    expect(diagnostics, isEmpty);
    final previousPeers = peers.peers;
    final previousIds = peers.restPeerIds;

    peers.updatePeers({'peers': '[invalid'});
    expect(peers.peers, same(previousPeers));
    expect(peers.restPeerIds, same(previousIds));

    peers.updatePeers({'peers': valid});
    final peer = peers.peers.single;
    expect(peer.id, metadata['id']);
    expect(peer.username, metadata['username']);
    expect(peer.hostname, metadata['hostname']);
    expect(peer.platform, metadata['platform']);
    expect(peer.alias, metadata['alias']);
    expect(notifications, 2);
    expect(diagnostics, ['peers(): invalid peer data']);
  });

  test('peer snapshot refuses malformed envelopes without partial publication',
      () {
    const secret = 'SyntheticPrivateSnapshot';
    peers.updatePeers({
      'peers': '[{"id":"192.0.2.1","alias":"Current"}]',
      'ids': '192.0.2.2',
    });
    final previousPeers = peers.peers;
    final previousIds = peers.restPeerIds;
    final invalid = <Map<String, dynamic>>[
      {},
      {'peers': null},
      {'peers': 7},
      {
        'peers': <String>[secret]
      },
      {
        'peers': <String, String>{'private': secret}
      },
      {'peers': '[]', 'ids': 7},
      {
        'peers': '[]',
        'ids': <String>[secret]
      },
      {
        'peers': '[]',
        'ids': <String, String>{'private': secret}
      },
      {'peers': '[]', 'ids': '192.0.2.3,,192.0.2.4'},
    ];
    for (final event in invalid) {
      expect(() => peers.updatePeers(event), returnsNormally);
      expect(peers.peers, same(previousPeers));
      expect(peers.restPeerIds, same(previousIds));
      expect(notifications, 1);
    }
    expect(
        diagnostics, List.filled(invalid.length, 'peers(): invalid peer data'));
    expect(diagnostics.join(), isNot(contains(secret)));
    peers.updatePeers({'peers': '[{"id":"192.0.2.5"}]'});
    expect(peers.peers.single.id, '192.0.2.5');
    expect(peers.restPeerIds, isEmpty);
    expect(notifications, 2);
  });

  test('peer snapshot refuses a malformed final row atomically', () {
    peers.updatePeers({
      'peers': '[{"id":"192.0.2.1"}]',
      'ids': '192.0.2.2',
    });
    final previousPeers = peers.peers;
    final previousIds = peers.restPeerIds;
    peers.updatePeers({
      'peers': '[{"id":"192.0.2.3"},{"username":[]}]',
      'ids': '192.0.2.4',
    });
    expect(peers.peers, same(previousPeers));
    expect(peers.restPeerIds, same(previousIds));
    expect(notifications, 1);
    expect(diagnostics, ['peers(): invalid peer data']);
  });

  test('peer snapshot admits native address separators and complete clearing',
      () {
    final observed = <List<String>>[];
    peers.addListener(() => observed.add([
          ...peers.peers.map((peer) => peer.id),
          ...peers.restPeerIds,
        ]));
    peers.updatePeers({
      'peers': '[{"id":"192.0.2.1"}]',
      'ids': '192.0.2.2, 192.0.2.3:21118, Peer.Example.:02118',
    });
    expect(observed, [
      ['192.0.2.1', '192.0.2.2', '192.0.2.3:21118', 'Peer.Example.:02118']
    ]);
    for (final empty in ['', '[]']) {
      peers.updatePeers({'peers': empty, 'ids': ''});
      expect(peers.peers, isEmpty);
      expect(peers.restPeerIds, isEmpty);
      expect(observed.last, isEmpty);
    }
    expect(notifications, 3);
    expect(diagnostics, isEmpty);
  });

  test('peer decode accepts empty input without a diagnostic', () {
    peers.updatePeers({'peers': ''});
    expect(peers.peers, isEmpty);
    expect(peers.restPeerIds, isEmpty);
    expect(notifications, 1);
    expect(diagnostics, isEmpty);
  });

  test('cached peer decode refuses data without payload diagnostics', () {
    const secret = 'SyntheticPrivateCachedPeer';
    const malformed = '{"peerInfo":{"username":"$secret"';
    expect(
      () => jsonDecode(malformed),
      throwsA(isA<FormatException>().having(
        (error) => error.toString(),
        'rendered exception',
        contains(secret),
      )),
    );
    final invalid = [
      malformed,
      '[]',
      jsonEncode({
        'updatePrivacyMode': <String, dynamic>{},
        'peerInfo': {'username': secret},
        'permissions': {'keyboard': secret},
        'streamType': 'TCP',
      }),
    ];
    for (final input in invalid) {
      expect(CachedPeerData.fromString(input), isNull);
    }
    expect(diagnostics,
        List.filled(invalid.length, 'Failed to parse CachedPeerData'));
    expect(diagnostics.join(), isNot(contains(secret)));
  });

  test('cached peer decode preserves snapshots and recovers after refusal', () {
    final data = CachedPeerData()
      ..updatePrivacyMode = {'state': 'off'}
      ..peerInfo = {
        'username': 'SyntheticPrivateCachedPeer',
        'hostname': 'local-host',
        'displays': '[]',
      }
      ..permissions = {'keyboard': true, 'clipboard': false}
      ..streamType = 'TCP';
    final encoded = data.toString();
    final decoded = CachedPeerData.fromString(encoded);
    expect(decoded, isNotNull);
    expect(decoded!.updatePrivacyMode, data.updatePrivacyMode);
    expect(decoded.peerInfo, data.peerInfo);
    expect(decoded.permissions, data.permissions);
    expect(decoded.streamType, data.streamType);
    expect(jsonDecode(decoded.toString()), jsonDecode(encoded));
    expect(diagnostics, isEmpty);

    expect(CachedPeerData.fromString(''), isNull);
    expect(CachedPeerData.fromString(encoded)!.peerInfo, data.peerInfo);
    expect(diagnostics, ['Failed to parse CachedPeerData']);
  });

  test('platform metadata refuses input without payload diagnostics', () {
    const secret = 'SyntheticPrivatePlatform';
    const malformed = '{"private":"$secret"';
    expect(
      () => jsonDecode(malformed),
      throwsA(isA<FormatException>().having(
        (error) => error.toString(),
        'rendered exception',
        contains(secret),
      )),
    );
    final info = PeerInfo()..platformAdditions = {'previous': secret};
    final previous = info.platformAdditions;
    final invalid = [malformed, '[]', '1', 7, jsonEncode(secret)];
    for (final input in invalid) {
      info.setPlatformAdditions(input);
      expect(identical(info.platformAdditions, previous), isTrue);
    }
    expect(diagnostics,
        List.filled(invalid.length, 'Failed to decode platformAdditions'));
    expect(diagnostics.join(), isNot(contains(secret)));
  });

  test('platform metadata preserves snapshots and quiet empty input', () {
    final info = PeerInfo();
    final fields = {
      'private': 'SyntheticPrivatePlatform',
      'installed': true,
      'display': {'width': 1920, 'height': 1080},
    };
    info.setPlatformAdditions(jsonEncode(fields));
    expect(info.platformAdditions, fields);
    final previous = info.platformAdditions;
    info.setPlatformAdditions(null);
    info.setPlatformAdditions('');
    expect(identical(info.platformAdditions, previous), isTrue);
    expect(diagnostics, isEmpty);

    info.setPlatformAdditions('{');
    expect(identical(info.platformAdditions, previous), isTrue);
    diagnostics.clear();
    info.setPlatformAdditions('{"replacement":2}');
    expect(info.platformAdditions, {'replacement': 2});
    expect(diagnostics, isEmpty);
  });

  test('resolution metadata refuses partial and private input', () {
    const secret = 'SyntheticPrivateResolution';
    const malformed = '[{"private":"$secret"';
    expect(
      () => jsonDecode(malformed),
      throwsA(isA<FormatException>().having(
        (error) => error.toString(),
        'rendered exception',
        contains(secret),
      )),
    );
    final info = PeerInfo()..resolutions = [Resolution(640, 480)];
    final previous = info.resolutions;
    final invalid = [
      malformed,
      jsonEncode({'missing': secret}),
      jsonEncode([
        {'width': 1920, 'height': 1080},
        secret,
      ]),
      7,
    ];
    for (final input in invalid) {
      info.setResolutions(input);
      expect(identical(info.resolutions, previous), isTrue);
    }
    expect(diagnostics,
        List.filled(invalid.length, 'Failed to parse resolutions'));
    expect(diagnostics.join(), isNot(contains(secret)));
  });

  test('resolution metadata preserves both formats and recovery', () {
    final info = PeerInfo();
    final values = [
      {'width': 1024, 'height': 768},
      {'width': 0, 'height': 720},
      {'width': 1920, 'height': 1080},
      {'width': 1920, 'height': 1200},
      {'width': -1, 'height': 720},
      {'width': 'SyntheticPrivateResolution', 'height': 720},
    ];
    for (final input in [
      values,
      {'resolutions': values}
    ]) {
      info.setResolutions(jsonEncode(input));
      expect(
        info.resolutions.map((value) => [value.width, value.height]).toList(),
        [
          [1920, 1200],
          [1920, 1080],
          [1024, 768],
        ],
      );
    }
    expect(diagnostics, isEmpty);
    final previous = info.resolutions;
    info.setResolutions('{');
    expect(identical(info.resolutions, previous), isTrue);
    diagnostics.clear();
    info.setResolutions('[]');
    expect(info.resolutions, isEmpty);
    expect(diagnostics, isEmpty);
  });
}
