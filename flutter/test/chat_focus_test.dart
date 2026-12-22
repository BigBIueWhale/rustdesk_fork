import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/common/shared_state.dart';
import 'package:flutter_hbb/common/widgets/overlay.dart';
import 'package:flutter_hbb/desktop/widgets/tabbar_widget.dart';
import 'package:flutter_hbb/models/chat_model.dart';
import 'package:flutter_hbb/generated_bridge.dart';
import 'package:flutter_hbb/models/model.dart';
import 'package:flutter_hbb/models/native_model.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:get/get.dart';
import 'package:uuid/uuid.dart';

class _Binding implements RustdeskImpl {
  @override
  String translate({required String name, required String locale, dynamic hint}) => name;

  @override
  String getLocalFlutterOption({required String k, dynamic hint}) => '';

  @override
  Future<void> setLocalFlutterOption({required String k, required String v, dynamic hint}) async {}

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnsupportedError('Unexpected access: ${invocation.memberName}');
}

class _Peer implements PeerInfo {
  @override
  String get username => 'host';

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnsupportedError('Unexpected access: ${invocation.memberName}');
}

class _PeerModel implements FfiModel {
  @override
  final PeerInfo pi = _Peer();

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnsupportedError('Unexpected access: ${invocation.memberName}');
}

class _Session implements FFI {
  @override
  String id = 'A';

  @override
  SessionID sessionId = const Uuid().v4obj();

  @override
  UuidValue clientOwnerId = const Uuid().v4obj();

  @override
  final ffiModel = _PeerModel();

  @override
  late ChatModel chatModel;

  @override
  Future<bool> invokeMethod(String method, [dynamic arguments]) async => false;

  @override
  bool isCurrentSessionOwner(SessionID sessionId, UuidValue owner) => true;

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnsupportedError('Unexpected access: ${invocation.memberName}');
}

void main() {
  testWidgets('a message of a host changes neither window nor tab nor focus',
      (tester) async {
    final windowCalls = <String>[];
    for (final name in ['mixin.one/flutter_multi_window', 'window_manager']) {
      final channel = MethodChannel(name);
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(channel,
          (call) async {
        windowCalls.add(call.method);
        // As if the window were minimized.
        return call.method.contains('inimized') ? true : null;
      });
      addTearDown(() => tester.binding.defaultBinaryMessenger
          .setMockMethodCallHandler(channel, null));
    }
    final session = _Session();
    final chat = session.chatModel = ChatModel(WeakReference<FFI>(session));
    PlatformFFI.instance.ffiBind = _Binding();
    gFFI = session;
    draggablePositions.load();
    final overlay = BlockableOverlayState();
    chat.setOverlayState(overlay);
    final tabs = DesktopTabController(tabType: DesktopTabType.remoteScreen);
    for (final id in ['A', 'B']) {
      UnreadChatCountState.init(id);
      addTearDown(() => UnreadChatCountState.delete(id));
      tabs.add(TabInfo(key: id, label: id, page: const SizedBox()));
    }
    Get.put<DesktopTabController>(tabs);
    addTearDown(() => Get.delete<DesktopTabController>());

    final other = FocusNode();
    final typed = TextEditingController();
    await tester.pumpWidget(MaterialApp(
      navigatorKey: globalKey,
      theme: MyTheme.lightTheme,
      home: Scaffold(
        body: Row(children: [
          // The page of A, and what the user is typing into.
          Expanded(
              child: BlockableOverlay(
                  underlying: const SizedBox.expand(), state: overlay)),
          Expanded(child: TextField(focusNode: other, controller: typed)),
        ]),
      ),
    ));
    other.requestFocus();
    await tester.pump();

    await chat.receive(ChatModel.clientModeID, 'come here');
    // The field of the chat has to be there before it can take the focus.
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));
    await tester.pump();
    expect(windowCalls, isEmpty);
    expect(tabs.state.value.selectedTabInfo.key, 'B');
    expect(UnreadChatCountState.find('A').value, 1);
    expect(other.hasFocus, isTrue);
    expect(chat.inputNode.hasFocus, isFalse);
    expect(overlay.middleBlocked.value, isFalse);
    // The message is there for whoever comes to the tab.
    expect(chat.chatWindowOverlayEntry, isNotNull);
    expect(chat.messages[chat.currentKey]!.chatMessages.single.text, 'come here');

    // Nothing is counted for the tab that the user looks at.
    session.id = 'B';
    await chat.receive(ChatModel.clientModeID, 'here');
    expect(UnreadChatCountState.find('B').value, 0);

    // Whoever opens the chat can type at once.
    chat.hideChatWindowOverlay();
    chat.showChatWindowOverlay();
    await tester.pump(const Duration(seconds: 1));
    expect(chat.inputNode.hasFocus, isTrue);

    chat.hideChatWindowOverlay();
    await tester.pumpWidget(const SizedBox());
    chat.inputNode.dispose();
    chat.dispose();
  });
}
