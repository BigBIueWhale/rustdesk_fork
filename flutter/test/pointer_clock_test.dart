import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter_hbb/common/pointer_clock.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  testWidgets('a picture under a closed dialog is entered after the click that closed it',
      (tester) async {
    final clock = PointerClock()..start();
    addTearDown(clock.stop);
    final entered = <(Duration, Duration)>[];
    final dialog = ValueNotifier(true);
    addTearDown(dialog.dispose);
    await tester.pumpWidget(MaterialApp(
      home: Stack(children: [
        MouseRegion(
          onEnter: (event) => entered.add((event.timeStamp, clock.timeOf(event))),
          child: const SizedBox.expand(),
        ),
        ValueListenableBuilder(
          valueListenable: dialog,
          builder: (_, isOpen, __) => isOpen
              ? GestureDetector(
                  onTap: () => dialog.value = false,
                  child: const ColoredBox(color: Colors.white, child: SizedBox.expand()))
              : const SizedBox.shrink(),
        ),
      ]),
    ));
    const place = Offset(100, 100);
    const moved = Duration(seconds: 1), pressed = Duration(seconds: 2), released = Duration(milliseconds: 2100);
    final mouse = TestPointer(1, PointerDeviceKind.mouse);
    await tester.sendEventToBinding(mouse.addPointer(location: place, timeStamp: moved));
    await tester.sendEventToBinding(mouse.hover(place, timeStamp: moved));
    await tester.sendEventToBinding(mouse.down(place, timeStamp: pressed));
    await tester.sendEventToBinding(mouse.up(timeStamp: released));
    expect(entered, isEmpty);
    await tester.pumpAndSettle();
    expect(entered, [(moved, released)], reason: 'Flutter gives the time of the last movement');
  });
}
