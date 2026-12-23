import 'dart:ui' show ViewFocusDirection, ViewFocusEvent, ViewFocusState;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_hbb/common.dart' show desktopType, DesktopType;
import 'package:flutter_hbb/common/widgets/chat_page.dart';
import 'package:flutter_hbb/desktop/widgets/tabbar_widget.dart';
import 'package:flutter_hbb/desktop/widgets/unasked_window.dart';
import 'package:flutter_hbb/generated_bridge.dart';
import 'package:flutter_hbb/models/chat_model.dart';
import 'package:flutter_hbb/models/model.dart';
import 'package:flutter_hbb/models/native_model.dart';
import 'package:flutter_hbb/models/server_model.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:uuid/uuid.dart';

class _Binding implements RustdeskImpl {
  @override
  String translate({required String name, required String locale, dynamic hint}) => name;

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnsupportedError('Unexpected access: ${invocation.memberName}');
}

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
  setUp(() => PlatformFFI.instance.ffiBind = _Binding());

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
      window.line(onTap: field.requestFocus),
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

  // Linux tells about the focus and about "active again" in two messages, in no certain order.
  for (final (isActiveFirst, hasMessage) in [(true, false), (false, false), (true, true), (false, true)]) {
    testWidgets(
        'the focus of a call is not the return of the owner, however late it comes, '
        '${isActiveFirst ? 'after' : 'before'} "active again", ${hasMessage ? 'with' : 'without'} a message in between',
        (tester) async {
      final text = TextEditingController(), field = FocusNode();
      var pressed = 0;
      final window = await open(tester, text, field, () => pressed++);
      field.requestFocus();
      await tester.pump();
      window.onWindowFocus();
      window.onWindowBlur();
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      await tester.pump();

      await window.show(mayTakeKeyboard: true);
      // The desktop takes its time.
      await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 2200)));
      if (hasMessage) await window.show(mayTakeKeyboard: false);
      void becomeActive() => tester.binding
          .handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      if (isActiveFirst) becomeActive();
      window.onWindowFocus();
      await tester.pump();
      await typeOn(tester);
      if (!isActiveFirst) becomeActive();
      await tester.pump();
      await typeOn(tester);
      // The desktop moves the focus away and back, as when a small window of its own goes.
      window.onWindowBlur();
      window.onWindowFocus();
      await tester.pump();
      await typeOn(tester);
      expect(field.hasFocus, isFalse);
      expect(tester.testTextInput.hasAnyClients, isFalse);
      expect(pressed, 0);
      expect(find.text('Click here to answer'), findsOneWidget);

      // He has read the line.
      final click = await tester.startGesture(
          tester.getCenter(find.text('Click here to answer')));
      await tester.pump(const Duration(milliseconds: 60));
      await click.up();
      await tester.pump();
      expect(find.text('Click here to answer'), findsNothing);
      expect(field.hasFocus, isTrue);
    }, variant: TargetPlatformVariant.only(TargetPlatform.linux));
  }

  testWidgets('it takes keys again when the owner comes back to it himself',
      (tester) async {
    final field = FocusNode();
    final window =
        await open(tester, TextEditingController(), field, () {});
    await window.show(mayTakeKeyboard: true);
    window.onWindowFocus();
    window.onWindowBlur();
    await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 400)));
    expect(window.isLocked.value, isTrue);
    window.onWindowFocus();
    expect(window.isLocked.value, isFalse);
    field.requestFocus();
    await tester.pump();
    expect(field.hasFocus, isTrue);

    // After a message, the first focus is his: only the icon was marked.
    window.onWindowBlur();
    await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 400)));
    await window.show(mayTakeKeyboard: false);
    expect(window.isLocked.value, isTrue);
    window.onWindowFocus();
    expect(window.isLocked.value, isFalse);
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
    unaskedWindow.onWindowBlur();
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    await tester.pump();

    await unaskedWindow.show(mayTakeKeyboard: true);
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

  // The first answer of all: the field was never used, so Flutter has no focus to give back to it. A window that came without the
  // keyboard becomes active only by this click, and nothing says in which order it hears of that.
  for (final active in ['before the click', 'between down and up', 'after the click', 'long before, by a call']) {
    testWidgets('the first click on the line leads to the chat, active $active',
        (tester) async {
      calls = [];
      isFocused = false;
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(channel,
          (call) async => call.method == 'isFocused' ? isFocused : null);
      addTearDown(() => tester.binding.defaultBinaryMessenger
          .setMockMethodCallHandler(channel, null));
      final window = UnaskedWindow();
      final chat = _Chat(_Session())..isConnManager = true;
      await tester.pumpWidget(MaterialApp(
          home: window.around(Scaffold(
              body: Column(children: [
        Expanded(child: ChatInput(chat)),
        window.line(onTap: chat.requestChatInputFocus),
      ])))));
      tester.binding.handleViewFocusChanged(ViewFocusEvent(
          viewId: tester.view.viewId,
          state: ViewFocusState.unfocused,
          direction: ViewFocusDirection.undefined));
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      await tester.pump();
      await window.show(mayTakeKeyboard: active.contains('call'));
      await tester.pump();

      void becomeActive() {
        tester.binding.handleViewFocusChanged(ViewFocusEvent(
            viewId: tester.view.viewId,
            state: ViewFocusState.focused,
            direction: ViewFocusDirection.undefined));
        tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
        window.onWindowFocus();
      }

      final line = find.text('Click here to answer');
      final place = tester.getCenter(line);
      if (active.contains('before')) becomeActive();
      if (active.contains('long')) await tester.pump(const Duration(seconds: 1));
      final click = await tester.startGesture(place);
      await tester.pump(const Duration(milliseconds: 60));
      expect(line, findsNothing);
      if (active.contains('between')) becomeActive();
      await click.up();
      await tester.pump(const Duration(milliseconds: 60));
      if (active.contains('after')) {
        await tester.pump(const Duration(milliseconds: 60));
        becomeActive();
      }
      await tester.pump(const Duration(milliseconds: 60));
      await tester.pump();
      expect(chat.inputNode.hasPrimaryFocus, isTrue);
      expect(tester.testTextInput.hasAnyClients, isTrue);
      tester.testTextInput.enterText('one moment');
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      expect(chat.sent, ['one moment']);

      await tester.pumpWidget(const SizedBox());
      chat.inputNode.dispose();
      chat.dispose();
    });
  }
}
