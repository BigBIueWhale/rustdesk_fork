import 'dart:ui' show PointerDeviceKind;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_hbb/common.dart' as common;
import 'package:flutter_hbb/common.dart' show MyTheme;
import 'package:flutter_hbb/consts.dart';
import 'package:flutter_hbb/desktop/widgets/remote_toolbar.dart';
import 'package:flutter_hbb/generated_bridge.dart';
import 'package:flutter_hbb/models/flutter_keyboard_input.dart';
import 'package:flutter_hbb/models/input_model.dart';
import 'package:flutter_hbb/models/model.dart' show FFI, FfiModel, ConnType;
import 'package:flutter_hbb/models/native_model.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:uuid/uuid.dart';

/// What the keyboard grab of the Linux viewer is told.
class _Binding implements RustdeskImpl {
  int picturePointers = 0;

  @override
  dynamic noSuchMethod(Invocation invocation) {
    if (invocation.memberName == #translate) {
      return invocation.namedArguments[#name] as String;
    }
    if (invocation.memberName == #sessionPointerInPicture) {
      picturePointers++;
      return null;
    }
    throw StateError('Unexpected native operation: ${invocation.memberName}');
  }
}

class _Backend implements FlutterKeyboardInputBackend {
  @override
  bool useFlutterInput = false;
  final keys = <bool>[];
  /// Whether the keys go to the other computer now.
  bool get toSession => keys.isNotEmpty && keys.last;

  @override
  void enterOrLeave(common.SessionID session, bool enter) => keys.add(enter);

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw StateError('Unexpected keyboard operation: ${invocation.memberName}');
}

class _Session implements FFI {
  _Session(this.backend) {
    ffiModel = FfiModel(WeakReference<FFI>(this), compareVersion: (_, __) => 1);
    ffiModel.pi.platform = 'Linux';
    inputModel = InputModel(WeakReference<FFI>(this), keyboardBackend: backend);
  }
  final _Backend backend;
  @override
  common.SessionID sessionId = const Uuid().v4obj();
  @override
  common.SessionID clientOwnerId = const Uuid().v4obj();
  @override
  final String id = 'bar-menu-test';
  @override
  final connType = ConnType.defaultConn;
  @override
  late final FfiModel ffiModel;
  @override
  late final InputModel inputModel;
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

const _icon = ValueKey('bar-button');
const _picture = ValueKey('picture');
const _elsewhere = Offset(790, 590);

/// The bar over the picture, wired as `_RemotePageState._onThePicture` and `enterView` wire them.
Widget _page(_Session session, {bool bar = true, FocusNode? keys}) {
  final input = session.inputModel;
  return MaterialApp(
    theme: MyTheme.lightTheme.copyWith(platform: TargetPlatform.linux),
    home: Scaffold(body: Column(children: [
      if (bar)
        Listener(
          onPointerDown: input.pointerInPicture,
          child: MouseRegion(
            onEnter: (event) {
              input.pointerInPicture(event);
              input.pointerOnControls(true);
            },
            onExit: (_) => input.pointerOnControls(false),
            child: IconSubmenuButton(
              tooltip: 'Tools',
              ffi: session,
              color: const Color(0xff123456),
              hoverColor: const Color(0xff00dd00),
              icon: const SizedBox(key: _icon, width: 32, height: 32),
              menuChildrenGetter: (_) => [
                MenuItemButton(onPressed: () {}, child: const Text('First')),
                MenuItemButton(onPressed: () {}, child: const Text('Second')),
              ],
            ),
          ),
        ),
      Focus(
        focusNode: keys,
        child: MouseRegion(
          onEnter: (event) {
            input.pointerInPicture(event);
            input.enterOrLeave(true);
          },
          onExit: (_) => input.enterOrLeave(false),
          child: Listener(
            behavior: HitTestBehavior.opaque,
            onPointerHover: input.pointerInPicture,
            onPointerDown: input.pointerInPicture,
            child: const SizedBox(key: _picture, width: 400, height: 300),
          ),
        ),
      ),
      // Room beside the picture and the bar, which belongs to neither.
      const Expanded(child: SizedBox.expand()),
    ])),
  );
}

Future<TestGesture> _mouse(WidgetTester tester) async {
  final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
  await mouse.addPointer(location: _elsewhere);
  addTearDown(mouse.removePointer);
  return mouse;
}

/// The pointer comes onto the button, is pressed there and stays.
Future<TestGesture> _openMenu(WidgetTester tester) async {
  final mouse = await _mouse(tester);
  await mouse.moveTo(tester.getCenter(find.byKey(_icon)));
  await tester.pumpAndSettle();
  await mouse.down(tester.getCenter(find.byKey(_icon)));
  await mouse.up();
  await tester.pumpAndSettle();
  expect(find.text('First'), findsOneWidget);
  return mouse;
}

Future<void> _escape(WidgetTester tester) async {
  await tester.sendKeyEvent(LogicalKeyboardKey.escape);
  await tester.pumpAndSettle();
  expect(find.text('First'), findsNothing);
}

void main() {
  late _Binding binding;
  late _Session session;
  setUp(() {
    binding = _Binding();
    PlatformFFI.instance.ffiBind = binding;
    session = _Session(_Backend());
  });
  tearDown(() => session.inputModel.relativeMouseMode.close());

  testWidgets('an open menu of the bar has the keys, though the pointer rests on its button', (tester) async {
    await tester.pumpWidget(_page(session));
    final mouse = await _mouse(tester);
    await mouse.moveTo(tester.getCenter(find.byKey(_icon)));
    await tester.pumpAndSettle();
    expect(session.backend.toSession, isTrue, reason: 'on the bar, without a menu, the keys go to the other computer');
    await mouse.down(tester.getCenter(find.byKey(_icon)));
    await mouse.up();
    await tester.pumpAndSettle();
    expect(find.text('First'), findsOneWidget);
    expect(session.backend.toSession, isFalse);

    // The arrows walk the menu and Escape closes it.
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.pumpAndSettle();
    expect(Focus.of(tester.element(find.text('First'))).hasPrimaryFocus, isTrue);
    await _escape(tester);
    expect(session.backend.toSession, isTrue, reason: 'the keys return without a movement of the mouse');
  });

  testWidgets('the picture gets no keys while a menu is open, and gets them when it closes', (tester) async {
    await tester.pumpWidget(_page(session));
    final mouse = await _openMenu(tester);
    final before = binding.picturePointers;
    session.backend.keys.clear();
    await mouse.moveTo(tester.getCenter(find.byKey(_picture)));
    await tester.pumpAndSettle();
    expect(find.text('First'), findsOneWidget);
    expect(session.backend.keys, everyElement(isFalse));
    expect(binding.picturePointers, before, reason: 'a report of the pointer would take the keyboard back');
    await _escape(tester);
    expect(session.backend.toSession, isTrue);
    await mouse.moveBy(const Offset(3, 3));
    await tester.pumpAndSettle();
    expect(binding.picturePointers, greaterThan(before));
  });

  testWidgets('a menu that closes after the pointer has gone leaves the keys here', (tester) async {
    await tester.pumpWidget(_page(session));
    final mouse = await _openMenu(tester);
    await mouse.moveTo(_elsewhere);
    await tester.pumpAndSettle();
    await _escape(tester);
    expect(session.backend.toSession, isFalse);
  });

  testWidgets('a bar that goes away with its menu open gives the keys back', (tester) async {
    await tester.pumpWidget(_page(session));
    final mouse = await _openMenu(tester);
    await mouse.moveTo(tester.getCenter(find.byKey(_picture)));
    await tester.pumpAndSettle();
    expect(session.backend.toSession, isFalse);
    await tester.pumpWidget(_page(session, bar: false));
    await tester.pumpAndSettle();
    expect(session.backend.toSession, isTrue);
  });

  testWidgets('with Flutter as input source the focus returns to the session', (tester) async {
    final keys = FocusNode();
    addTearDown(keys.dispose);
    session.backend.useFlutterInput = true;
    session.inputModel.onKeyboardReturned = keys.requestFocus;
    await tester.pumpWidget(_page(session, keys: keys));
    await _openMenu(tester);
    expect(keys.hasFocus, isFalse);
    await _escape(tester);
    expect(keys.hasPrimaryFocus, isTrue);
  });
}
