import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_hbb/common.dart' show desktopType, DesktopType;
import 'package:flutter_hbb/common/widgets/chat_page.dart';
import 'package:flutter_hbb/desktop/widgets/tabbar_widget.dart';
import 'package:flutter_hbb/desktop/widgets/unasked_window.dart';
import 'package:flutter_hbb/models/chat_model.dart';
import 'package:flutter_hbb/models/model.dart';
import 'package:flutter_hbb/models/server_model.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:uuid/uuid.dart';

class _Server implements ServerModel {
  @override
  final clients = [
    Client(7, true, false, false, 'Viewer', 'viewer', true, true, true)
      ..registryGeneration = 1
  ];
  @override
  final tabController = DesktopTabController(tabType: DesktopTabType.cm)
    ..state.value.tabs.add(
        TabInfo(key: '7', label: 'Viewer', page: const SizedBox()));

  @override
  void jumpTo(int id) {}

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnsupportedError('Unexpected access: ${invocation.memberName}');
}

class _Session implements FFI {
  @override
  final sessionId = const Uuid().v4obj();
  @override
  final clientOwnerId = const Uuid().v4obj();
  @override
  final serverModel = _Server();

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnsupportedError('Unexpected access: ${invocation.memberName}');
}

class _Chat extends ChatModel {
  _Chat(_Session session) : super(WeakReference<FFI>(session));

  @override
  final me = ChatUser(id: 'owner');
  final sent = <String>[];

  @override
  bool send(ChatMessage message) {
    sent.add(message.text);
    return true;
  }
}

void main() {
  late List<MethodCall> calls;
  late bool isFocused;
  const channel = MethodChannel('window_manager');

  Future<UnaskedWindow> open(WidgetTester tester, TextEditingController text,
      FocusNode field, void Function() onPressed) async {
    calls = [];
    isFocused = false;
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(channel,
        (call) async {
      calls.add(call);
      return call.method == 'isFocused' ? isFocused : null;
    });
    addTearDown(() => tester.binding.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, null));
    final window = UnaskedWindow();
    await tester.pumpWidget(MaterialApp(
        home: window.around(Scaffold(
            body: Column(children: [
      TextField(controller: text, focusNode: field),
      TextButton(onPressed: onPressed, child: const Text('Accept')),
    ])))));
    return window;
  }

  /// What a person types who has not noticed that another window has the keyboard: name, Tab, password, Enter.
  Future<void> typeOn(WidgetTester tester) async {
    for (final key in [
      LogicalKeyboardKey.keyA,
      LogicalKeyboardKey.tab,
      LogicalKeyboardKey.keyB,
      LogicalKeyboardKey.space,
      LogicalKeyboardKey.tab,
      LogicalKeyboardKey.enter
    ]) {
      await tester.sendKeyEvent(key);
      await tester.pump();
    }
  }

  testWidgets('a window that comes unasked takes no key until a click',
      (tester) async {
    final text = TextEditingController(), field = FocusNode();
    var pressed = 0;
    final window = await open(tester, text, field, () => pressed++);
    // The owner has used the chat before and works in another program now.
    field.requestFocus();
    await tester.pump();
    expect(tester.testTextInput.hasAnyClients, isTrue);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    await tester.pump();

    await window.show(mayTakeKeyboard: true);
    expect(calls.last.method, 'showUnasked');
    expect(calls.last.arguments, {'mayTakeKeyboard': true});
    // The desktop gives it the keyboard.
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    window.onWindowFocus();
    await tester.pump();
    expect(field.hasFocus, isFalse);
    expect(tester.testTextInput.hasAnyClients, isFalse);
    await typeOn(tester);
    expect(field.hasFocus, isFalse);
    expect(pressed, 0);

    // One click is enough, also a very short one.
    await tester.tap(find.byType(TextField));
    await tester.pump();
    expect(field.hasFocus, isTrue);
    expect(tester.testTextInput.hasAnyClients, isTrue);
    await tester.tap(find.text('Accept'));
    expect(pressed, 1);
  }, variant: TargetPlatformVariant.only(TargetPlatform.linux));

  testWidgets('it takes keys again when the owner comes back to it himself',
      (tester) async {
    final field = FocusNode();
    final window =
        await open(tester, TextEditingController(), field, () {});
    await window.show(mayTakeKeyboard: true);
    window.onWindowFocus();
    expect(window.takesKeys, isFalse);
    window.onWindowBlur();
    window.onWindowFocus();
    expect(window.takesKeys, isTrue);
    field.requestFocus();
    await tester.pump();
    expect(field.hasFocus, isTrue);
  });

  testWidgets('nothing changes for an owner who is in the window already',
      (tester) async {
    final field = FocusNode();
    final window =
        await open(tester, TextEditingController(), field, () {});
    field.requestFocus();
    await tester.pump();
    isFocused = true;
    await window.show(mayTakeKeyboard: false);
    expect(calls.map((call) => call.method), ['isFocused']);
    expect(field.hasFocus, isTrue);
  });

  testWidgets('what the owner types elsewhere never goes to a viewer that writes to him',
      (tester) async {
    calls = [];
    isFocused = false;
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(channel,
        (call) async {
      calls.add(call);
      return call.method == 'isFocused' ? isFocused : null;
    });
    addTearDown(() => tester.binding.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, null));
    final previousType = desktopType;
    desktopType = DesktopType.cm;
    addTearDown(() => desktopType = previousType);
    // As on Wayland, where the chat has its room from the start.
    ChatModel.cmSidePageStays = true;
    addTearDown(() => ChatModel.cmSidePageStays = false);
    final session = _Session();
    final chat = _Chat(session)..isConnManager = true;
    await tester.pumpWidget(MaterialApp(
        home: unaskedWindow.around(Scaffold(body: ChatInput(chat)))));
    // He has written to this viewer before, and there is still a draft in the field.
    await tester.enterText(find.byType(TextField), 'draft');
    await tester.pump();
    expect(chat.inputNode.hasFocus, isTrue);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    await tester.pump();

    for (var i = 0; i < 8; i++) {
      await chat.receive(7, 'message $i');
      // The desktop gives the window the keyboard, and he types on.
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      unaskedWindow.onWindowFocus();
      await tester.pump(const Duration(milliseconds: 200));
      await typeOn(tester);
      expect(chat.inputNode.hasFocus, isFalse);
      expect(tester.testTextInput.hasAnyClients, isFalse);
    }
    expect(chat.sent, isEmpty);
    expect(chat.textController.text, 'draft');
    expect(calls.map((call) => call.method).toSet(), {'isFocused', 'showUnasked'});

    // Now he comes to the window and answers.
    await tester.tap(find.byType(TextField));
    await tester.pump();
    isFocused = true;
    await chat.receive(7, 'last message');
    expect(chat.inputNode.hasFocus, isTrue);
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    expect(chat.sent, ['draft']);

    await tester.pumpWidget(const SizedBox());
    chat.inputNode.dispose();
    chat.dispose();
  });
}
