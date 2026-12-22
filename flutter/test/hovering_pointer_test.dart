import 'dart:ui';

import 'package:flutter/gestures.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_hbb/common/hovering_pointer.dart';
import 'package:flutter_test/flutter_test.dart';

PointerData event(PointerChange change, double x,
        {int buttons = 0, PointerDeviceKind kind = PointerDeviceKind.touch}) =>
    PointerData(
        change: change,
        kind: kind,
        physicalX: x,
        physicalY: 10,
        buttons: buttons,
        timeStamp: const Duration(milliseconds: 7));

void main() {
  test('a finger stays a finger', () {
    final mice = <int>{};
    for (final change in [
      PointerChange.add,
      PointerChange.down,
      PointerChange.move,
      PointerChange.up,
      PointerChange.remove
    ]) {
      final data = event(change, 1);
      expect(identical(correctPointer(data, mice), data), isTrue);
    }
  });

  test('a touch screen that hovers is a mouse from then on', () {
    final mice = <int>{};
    expect(correctPointer(event(PointerChange.add, 1), mice).kind,
        PointerDeviceKind.touch);
    expect(correctPointer(event(PointerChange.hover, 1), mice).kind,
        PointerDeviceKind.mouse);
    final down = correctPointer(
        event(PointerChange.down, 3, buttons: kSecondaryMouseButton), mice);
    expect(down.kind, PointerDeviceKind.mouse);
    expect(down.buttons, kSecondaryMouseButton);
    expect(down.physicalX, 3);
    expect(down.timeStamp, const Duration(milliseconds: 7));
    final pen = event(PointerChange.hover, 1, kind: PointerDeviceKind.stylus);
    expect(identical(correctPointer(pen, mice), pen), isTrue);
  });

  testWidgets('such a pointer enters and leaves a mouse region',
      (tester) async {
    final seen = <String>[];
    await tester.pumpWidget(Directionality(
      textDirection: TextDirection.ltr,
      child: Align(
        alignment: Alignment.topLeft,
        child: MouseRegion(
          onEnter: (_) => seen.add('enter'),
          onExit: (_) => seen.add('exit'),
          child: Listener(
            onPointerDown: (e) => seen.add('down ${e.buttons}'),
            behavior: HitTestBehavior.opaque,
            child: const SizedBox(width: 100, height: 100),
          ),
        ),
      ),
    ));
    final dispatcher = tester.binding.platformDispatcher;
    final deliver = dispatcher.onPointerDataPacket;
    addTearDown(() => dispatcher.onPointerDataPacket = deliver);
    treatHoveringTouchAsMouse(dispatcher);
    final scale = tester.view.devicePixelRatio;
    void send(PointerChange change, double x, {int buttons = 0}) =>
        dispatcher.onPointerDataPacket!(PointerDataPacket(data: [
          PointerData(
              viewId: tester.view.viewId,
              change: change,
              kind: PointerDeviceKind.touch,
              pointerIdentifier: 1,
              physicalX: x * scale,
              physicalY: 10 * scale,
              buttons: buttons)
        ]));
    send(PointerChange.add, 20);
    send(PointerChange.hover, 20);
    send(PointerChange.down, 20, buttons: kSecondaryMouseButton);
    send(PointerChange.up, 20);
    send(PointerChange.hover, 300);
    expect(seen, ['enter', 'down $kSecondaryMouseButton', 'exit']);
  });
}
