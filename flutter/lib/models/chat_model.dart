import 'dart:async';
import 'dart:collection';

import 'package:desktop_multi_window/desktop_multi_window.dart';
import 'package:draggable_float_widget/draggable_float_widget.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_hbb/common/shared_state.dart';
import 'package:flutter_hbb/desktop/widgets/tabbar_widget.dart';
import 'package:flutter_hbb/desktop/widgets/unasked_window.dart';
import 'package:flutter_hbb/mobile/pages/home_page.dart';
import 'package:flutter_hbb/models/platform_model.dart';
import 'package:flutter_hbb/models/state_model.dart';
import 'package:get/get.dart';
import 'package:uuid/uuid.dart';
import 'package:window_manager/window_manager.dart';
import 'package:flutter_svg/flutter_svg.dart';

import '../consts.dart';
import '../common.dart';
import '../common/widgets/overlay.dart';
import '../main.dart';
import 'model.dart';

class MessageKey {
  final String peerId;
  final int connId;
  bool get isOut => connId == ChatModel.clientModeID;

  MessageKey(this.peerId, this.connId);

  @override
  bool operator ==(other) {
    return other is MessageKey &&
        other.peerId == peerId &&
        other.isOut == isOut;
  }

  @override
  int get hashCode => peerId.hashCode ^ isOut.hashCode;
}

class ChatUser {
  final String id;
  String? firstName;

  ChatUser({required this.id, this.firstName});
}

class ChatMessage {
  final ChatUser user;
  final DateTime createdAt;
  String text;

  ChatMessage({required this.user, required this.createdAt, this.text = ''});
}

class MessageBody {
  static const maxMessages = 256;
  static const maxTextCodeUnits = 256 * 1024;

  ChatUser chatUser;
  // What is written to him and not sent yet, while another conversation is selected.
  String draft = '';
  final List<ChatMessage> _chatMessages = [];
  late final List<ChatMessage> chatMessages = UnmodifiableListView(_chatMessages);
  int _textCodeUnits = 0;
  bool _historyLimited = false;
  bool get historyLimited => _historyLimited;

  MessageBody(this.chatUser);

  void insert(ChatMessage cm) {
    var stored = cm;
    if (cm.text.length > maxTextCodeUnits) {
      var end = maxTextCodeUnits - 1;
      final last = cm.text.codeUnitAt(end - 1);
      if (last >= 0xd800 && last <= 0xdbff) end--;
      stored = ChatMessage(user: cm.user, createdAt: cm.createdAt,
          text: '${cm.text.substring(0, end)}…');
      _historyLimited = true;
    }
    while (_chatMessages.isNotEmpty &&
        (_chatMessages.length >= maxMessages ||
            _textCodeUnits + stored.text.length > maxTextCodeUnits)) {
      _textCodeUnits -= _chatMessages.removeLast().text.length;
      _historyLimited = true;
    }
    _chatMessages.insert(0, stored);
    _textCodeUnits += stored.text.length;
  }

  void clear() {
    _chatMessages.clear();
    _textCodeUnits = 0;
    _historyLimited = false;
  }
}

class ChatModel with ChangeNotifier {
  static final clientModeID = -1;
  static const maxConversations = 64;

  OverlayEntry? chatIconOverlayEntry;
  OverlayEntry? chatWindowOverlayEntry;

  bool isConnManager = false;

  RxBool isWindowFocus = true.obs;
  BlockableOverlayState _blockableOverlayState = BlockableOverlayState();
  StreamSubscription<bool>? _middleBlockedSubscription;
  Timer? _chatInputFocusTimer;
  bool _disposed = false;
  final Rx<VoiceCallStatus> _voiceCallStatus = Rx(VoiceCallStatus.notStarted);

  Rx<VoiceCallStatus> get voiceCallStatus => _voiceCallStatus;

  TextEditingController textController = TextEditingController();
  RxInt mobileUnreadSum = 0.obs;
  MessageKey? latestReceivedKey;

  Offset chatWindowPosition = Offset(20, 80);

  void setChatWindowPosition(Offset position) {
    chatWindowPosition = position;
    notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _cancelChatInputFocus();
    _cancelMiddleBlockedSubscription();
    textController.dispose();
    super.dispose();
  }

  late final ChatUser me = ChatUser(
    id: Uuid().v4().toString(),
    firstName: translate("Me"),
  );

  late final Map<MessageKey, MessageBody> _messages = {};
  late final Map<MessageKey, MessageBody> _messagesView =
      UnmodifiableMapView(_messages);
  bool _conversationHistoryLimited = false;

  MessageKey _currentKey = MessageKey('', -2); // -2 is invalid value
  late bool _isShowCMSidePage = false;

  Map<MessageKey, MessageBody> get messages => _messagesView;

  bool get historyLimited => _conversationHistoryLimited ||
      (_messages[_currentKey]?.historyLimited ?? false);

  MessageKey get currentKey => _currentKey;

  bool get isShowCMSidePage => _isShowCMSidePage || cmSidePageStays;

  /// On Wayland no window can move itself, and one that grows may reach past the edge of the screen. So the window of the incoming
  /// sessions has room for the side page from the start.
  static bool cmSidePageStays = false;

  void setOverlayState(BlockableOverlayState blockableOverlayState) {
    if (_disposed ||
        (identical(_blockableOverlayState, blockableOverlayState) &&
            _middleBlockedSubscription != null)) return;
    _cancelChatInputFocus();
    _cancelMiddleBlockedSubscription();
    _blockableOverlayState = blockableOverlayState;
    _middleBlockedSubscription = _blockableOverlayState.middleBlocked.listen((v) {
      if (!v) {
        _cancelChatInputFocus();
        isWindowFocus.value = false;
      }
    });
  }

  void _cancelMiddleBlockedSubscription() {
    // GetX defers removal during delivery; pause revokes the callback immediately.
    _middleBlockedSubscription?.pause();
    unawaited(_middleBlockedSubscription?.cancel());
    _middleBlockedSubscription = null;
  }

  final WeakReference<FFI> parent;

  SessionID get sessionId => parent.target!.sessionId;
  late FocusNode inputNode;

  ChatModel(this.parent) {
    inputNode = FocusNode(
      onKey: (_, event) {
        if (event.logicalKey != LogicalKeyboardKey.enter || event.isShiftPressed) {
          return KeyEventResult.ignored;
        }

        if (event is RawKeyDownEvent && !event.repeat) {
          sendDraft();
        }
        return KeyEventResult.handled;
      },
    );
  }

  ChatUser? get currentUser => _messages[_currentKey]?.chatUser;

  showChatIconOverlay({Offset offset = const Offset(200, 50)}) {
    if (chatIconOverlayEntry != null) {
      chatIconOverlayEntry!.remove();
    }
    // mobile check navigationBar
    final bar = navigationBarKey.currentWidget;
    if (bar != null) {
      if ((bar as BottomNavigationBar).currentIndex == 1) {
        return;
      }
    }

    final overlayState = _blockableOverlayState.state;
    if (overlayState == null) return;

    final overlay = OverlayEntry(builder: (context) {
      return DraggableFloatWidget(
        config: DraggableFloatWidgetBaseConfig(
          initPositionYInTop: false,
          initPositionYMarginBorder: 100,
          borderTopContainTopBar: true,
        ),
        child: FloatingActionButton(
          onPressed: () {
            if (chatWindowOverlayEntry == null) {
              showChatWindowOverlay();
            } else {
              hideChatWindowOverlay();
            }
          },
          backgroundColor: Theme.of(context).colorScheme.primary,
          child: SvgPicture.asset('assets/chat2.svg'),
        ),
      );
    });
    overlayState.insert(overlay);
    chatIconOverlayEntry = overlay;
  }

  hideChatIconOverlay() {
    if (chatIconOverlayEntry != null) {
      chatIconOverlayEntry!.remove();
      chatIconOverlayEntry = null;
    }
  }

  showChatWindowOverlay({Offset? chatInitPos, bool takeFocus = true}) {
    if (chatWindowOverlayEntry != null) return;
    isWindowFocus.value = takeFocus;
    if (takeFocus) _blockableOverlayState.setMiddleBlocked(true);

    final overlayState = _blockableOverlayState.state;
    if (overlayState == null) return;
    if (isMobile &&
        !gFFI.chatModel.currentKey.isOut && // not in remote page
        gFFI.chatModel.latestReceivedKey != null) {
      gFFI.chatModel.changeCurrentKey(gFFI.chatModel.latestReceivedKey!);
      gFFI.chatModel.mobileClearClientUnread(gFFI.chatModel.currentKey.connId);
    }
    final overlay = OverlayEntry(builder: (context) {
      return Listener(
          onPointerDown: (_) {
            if (!isWindowFocus.value) {
              isWindowFocus.value = true;
              _blockableOverlayState.setMiddleBlocked(true);
            }
          },
          child: DraggableChatWindow(
              position: chatInitPos ?? chatWindowPosition,
              width: 250,
              height: 350,
              chatModel: this));
    });
    overlayState.insert(overlay);
    chatWindowOverlayEntry = overlay;
    if (takeFocus) requestChatInputFocus();
  }

  hideChatWindowOverlay() {
    _cancelChatInputFocus();
    if (chatWindowOverlayEntry != null) {
      _blockableOverlayState.setMiddleBlocked(false);
      chatWindowOverlayEntry!.remove();
      chatWindowOverlayEntry = null;
      return;
    }
  }

  _isChatOverlayHide() =>
      ((!(isDesktop || isWebDesktop) && chatIconOverlayEntry == null) ||
          chatWindowOverlayEntry == null);

  toggleChatOverlay({Offset? chatInitPos, bool takeFocus = true}) {
    if (_isChatOverlayHide()) {
      gFFI.invokeMethod("enable_soft_keyboard", true);
      if (!(isDesktop || isWebDesktop)) {
        showChatIconOverlay();
      }
      showChatWindowOverlay(chatInitPos: chatInitPos, takeFocus: takeFocus);
    } else {
      hideChatIconOverlay();
      hideChatWindowOverlay();
    }
  }

  hideChatOverlay() {
    _cancelChatInputFocus();
    if (!_isChatOverlayHide()) {
      hideChatIconOverlay();
      hideChatWindowOverlay();
    }
  }

  showChatPage(MessageKey key, {bool takeFocus = true}) async {
    if (isDesktop) {
      if (isConnManager) {
        if (!isShowCMSidePage) {
          await toggleCMChatPage(key, takeFocus: takeFocus);
        }
      } else {
        if (_isChatOverlayHide()) {
          await toggleChatOverlay(takeFocus: takeFocus);
        }
      }
    } else {
      if (key.connId == clientModeID) {
        if (_isChatOverlayHide()) {
          await toggleChatOverlay();
        }
      }
    }
  }

  toggleCMChatPage(MessageKey key, {bool takeFocus = true}) async {
    if (currentKey != key) {
      changeCurrentKey(key);
    }
    await toggleCMSidePage(takeFocus: takeFocus);
  }

  toggleCMFilePage() async {
    await toggleCMSidePage();
  }

  var _togglingCMSidePage = false; // protect order for await
  toggleCMSidePage({bool takeFocus = true}) async {
    if (_togglingCMSidePage) return false;
    _togglingCMSidePage = true;
    try {
      final show = !_isShowCMSidePage || cmSidePageStays;
      if (!show) _cancelChatInputFocus();
      final server = show ? parent.target?.serverModel : null;
      final currentSelectedTab = server?.tabController.state.value.selectedTabInfo;
      final client = server?.clients.firstWhereOrNull(
          (client) => client.id.toString() == currentSelectedTab?.key);
      if (takeFocus) await windowManager.show();
      if (!cmSidePageStays) {
        await windowManager.setSizeAlignment(
            show
                ? kConnectionManagerWindowSizeOpenChat
                : kConnectionManagerWindowSizeClosedChat,
            Alignment.topRight);
      }
      _isShowCMSidePage = show;
      if (show) {
        if (client != null) {
          client.unreadChatMessageCount.value = 0;
        }
        if (takeFocus) requestChatInputFocus();
      }
      notifyListeners();
    } finally {
      _togglingCMSidePage = false;
    }
  }

  /// The field is the same for all conversations, but a draft must not go to somebody else.
  void _select(MessageKey key) {
    if (key != _currentKey) {
      _messages[_currentKey]?.draft = textController.text;
      textController.text = _messages[key]?.draft ?? '';
    }
    _currentKey = key;
  }

  changeCurrentKey(MessageKey key) {
    updateConnIdOfKey(key);
    String? peerName;
    if (key.connId == clientModeID) {
      peerName = parent.target?.ffiModel.pi.username;
    } else {
      peerName = parent.target?.serverModel.clients
          .firstWhereOrNull((client) => client.peerId == key.peerId)
          ?.name;
    }
    final body = _bodyFor(key, _messages[key]?.chatUser ?? ChatUser(
        id: key.peerId,
        firstName: peerName,
      ));
    if (peerName != null && peerName.isNotEmpty) {
      body.chatUser.firstName = peerName;
    }
    _select(key);
    notifyListeners();
    mobileClearClientUnread(key.connId);
  }

  receive(int id, String text) async {
    final session = parent.target;
    if (session == null) {
      debugPrint("Failed to receive msg, session state is null");
      return;
    }
    if (text.isEmpty) return;
    final expectedSessionId = session.sessionId;
    final expectedClientOwnerId = session.clientOwnerId;
    final client = id == clientModeID
        ? null
        : session.serverModel.clients.firstWhereOrNull((e) => e.id == id);
    final registryGeneration = client?.registryGeneration;
    final peerId = id == clientModeID ? session.id : client?.peerId;
    if (peerId == null) {
      debugPrint("Failed to receive msg, peerId is null");
      return;
    }

    bool isCurrent() {
      if (!identical(parent.target, session)) return false;
      if (id == clientModeID) {
        return session.isCurrentSessionOwner(
                expectedSessionId, expectedClientOwnerId) &&
            session.id == peerId;
      }
      return registryGeneration != null &&
          registryGeneration > 0 &&
          session.serverModel.clients.any((candidate) =>
              candidate.id == id &&
              candidate.registryGeneration == registryGeneration &&
              candidate.peerId == peerId);
    }

    if (!isCurrent()) return;
    if (desktopType == DesktopType.cm) {
      await showCmWindow();
      if (!isCurrent()) return;
      // Before it gets its size for the chat: Windows does not change that of a minimized window.
      await unaskedWindow.show(mayTakeKeyboard: false);
      if (!isCurrent()) return;
    }

    final messagekey = MessageKey(peerId, id);

    // mobile: first message show overlay icon
    if (!isDesktop && chatIconOverlayEntry == null) {
      showChatIconOverlay();
    }
    // The user may be typing into another tab or program. A host must not draw these keys to itself, so its
    // message opens the chat in its own tab only, and neither the window nor the tab nor the focus changes. A viewer
    // must not draw the owner's keys to itself either: his window comes forward, but the field waits for his click.
    await showChatPage(messagekey, takeFocus: !isDesktop);
    if (!isCurrent()) return;
    late final ChatUser chatUser;
    if (id == clientModeID) {
      chatUser = ChatUser(
        firstName: session.ffiModel.pi.username,
        id: peerId,
      );

      if (isDesktop) {
        if (Get.isRegistered<DesktopTabController>()) {
          DesktopTabController tabController = Get.find<DesktopTabController>();
          var index = tabController.state.value.tabs
              .indexWhere((e) => e.key == session.id);
          final notSelected =
              index >= 0 && tabController.state.value.selected != index;
          if (notSelected) {
            UnreadChatCountState.find(peerId).value += 1;
          }
        }
      }
    } else {
      if (client == null) {
        debugPrint("Failed to receive msg, client is null");
        return;
      }
      if (isDesktop) {
        // disable auto jumpTo other tab when hasFocus, and mark unread message
        final currentSelectedTab =
            session.serverModel.tabController.state.value.selectedTabInfo;
        if (currentSelectedTab.key != id.toString() && inputNode.hasFocus) {
          client.unreadChatMessageCount.value += 1;
        } else {
          parent.target?.serverModel.jumpTo(id);
        }
      } else {
        if (HomePage.homeKey.currentState?.isChatPageCurrentTab != true ||
            _currentKey != messagekey) {
          client.unreadChatMessageCount.value += 1;
          mobileUpdateUnreadSum();
        }
      }
      chatUser = ChatUser(id: client.peerId, firstName: client.name);
    }
    if (!isCurrent()) return;
    insertMessage(messagekey,
        ChatMessage(text: text, user: chatUser, createdAt: DateTime.now()));
    if (id == clientModeID || _currentKey.peerId.isEmpty) {
      // client or invalid
      _select(messagekey);
      mobileClearClientUnread(messagekey.connId);
    }
    latestReceivedKey = messagekey;
    notifyListeners();
  }

  bool sendDraft() {
    if (textController.text.trim().isEmpty) return false;
    final message = ChatMessage(
      text: textController.text,
      user: me,
      createdAt: DateTime.now(),
    );
    if (!send(message)) return false;
    textController.clear();
    return true;
  }

  bool send(ChatMessage message) {
    String trimmedText = message.text.trim();
    if (trimmedText.isEmpty) {
      return false;
    }
    final session = parent.target;
    if (session == null) return false;
    final client = _currentKey.isOut
        ? null
        : session.serverModel.clients
            .firstWhereOrNull((client) =>
                client.id == _currentKey.connId &&
                client.peerId == _currentKey.peerId &&
                client.registryGeneration > 0 &&
                !client.disconnected);
    if (!_currentKey.isOut && client == null) return false;
    message.text = trimmedText;
    insertMessage(_currentKey, message);
    if (_currentKey.isOut) {
      bind.sessionSendChat(sessionId: session.sessionId, text: message.text);
    } else if (client != null) {
      bind.cmSendChat(
          connId: client.id,
          registryGeneration: client.registryGeneration,
          msg: message.text);
    }

    notifyListeners();
    inputNode.requestFocus();
    return true;
  }

  insertMessage(MessageKey key, ChatMessage message) {
    updateConnIdOfKey(key);
    _bodyFor(key, message.user).insert(message);
  }

  MessageBody _bodyFor(MessageKey key, ChatUser user) {
    final existing = _messages.remove(key);
    if (existing != null) {
      _messages[key] = existing;
      return existing;
    }
    if (_messages.length >= maxConversations) {
      final oldest = _messages.keys.firstWhere((key) => key != _currentKey);
      _messages.remove(oldest);
      _conversationHistoryLimited = true;
    }
    final body = MessageBody(user);
    _messages[key] = body;
    return body;
  }

  updateConnIdOfKey(MessageKey key) {
    if (_messages.keys
            .toList()
            .firstWhereOrNull((e) => e == key && e.connId != key.connId) !=
        null) {
      final value = _messages.remove(key);
      if (value != null) {
        _messages[key] = value;
      }
    }
    if (_currentKey == key || _currentKey.peerId.isEmpty) {
      _currentKey = key; // hash != assign
    }
  }

  void mobileUpdateUnreadSum() {
    if (!isMobile) return;
    var sum = 0;
    parent.target?.serverModel.clients
        .map((e) => sum += e.unreadChatMessageCount.value)
        .toList();
    Future.delayed(Duration.zero, () {
      mobileUnreadSum.value = sum;
    });
  }

  void mobileClearClientUnread(int id) {
    if (!isMobile) return;
    final client = parent.target?.serverModel.clients
        .firstWhereOrNull((client) => client.id == id);
    if (client != null) {
      Future.delayed(Duration.zero, () {
        client.unreadChatMessageCount.value = 0;
        mobileUpdateUnreadSum();
      });
    }
  }

  close() {
    _cancelChatInputFocus();
    hideChatIconOverlay();
    hideChatWindowOverlay();
    notifyListeners();
  }

  resetClientMode() {
    for (final entry in _messages.entries) {
      if (entry.key.isOut) {
        entry.value.clear();
      }
    }
  }

  void requestChatInputFocus() {
    if (_disposed) return;
    _cancelChatInputFocus();
    _chatInputFocusTimer = Timer(const Duration(milliseconds: 100), () {
      _chatInputFocusTimer = null;
      if (inputNode.hasListeners && inputNode.canRequestFocus) {
        inputNode.requestFocus();
      }
    });
  }

  void _cancelChatInputFocus() {
    _chatInputFocusTimer?.cancel();
    _chatInputFocusTimer = null;
  }

  void onVoiceCallWaiting() {
    _voiceCallStatus.value = VoiceCallStatus.waitingForResponse;
  }

  void onVoiceCallStarted() {
    _voiceCallStatus.value = VoiceCallStatus.connected;
    if (isAndroid) {
      parent.target?.invokeMethod("on_voice_call_started");
    }
  }

  void onVoiceCallClosed(String reason) {
    _voiceCallStatus.value = VoiceCallStatus.notStarted;
    if (isAndroid) {
      // We can always invoke "on_voice_call_closed"
      // no matter if the `_voiceCallStatus` was `VoiceCallStatus.notStarted` or not.
      parent.target?.invokeMethod("on_voice_call_closed");
    }
  }

  void onVoiceCallIncoming() {
    if (isConnManager) {
      _voiceCallStatus.value = VoiceCallStatus.incoming;
    }
  }

  void closeVoiceCall() {
    bind.sessionCloseVoiceCall(sessionId: sessionId);
  }
}

enum VoiceCallStatus {
  notStarted,
  waitingForResponse,
  connected,
  // Connection manager only.
  incoming
}
