import 'package:flutter/gestures.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_hbb/common/widgets/gestures.dart';
import 'package:flutter_test/flutter_test.dart';

/// The recognizers of remote_input.dart compete for the same finger, so what one of them does shows only together.
Widget _surface(List<String> log) => Directionality(
    textDirection: TextDirection.ltr,
    child: RawGestureDetector(
        behavior: HitTestBehavior.opaque,
        gestures: <Type, GestureRecognizerFactory>{
          TapGestureRecognizer:
              GestureRecognizerFactoryWithHandlers<TapGestureRecognizer>(
                  () => TapGestureRecognizer(), (r) => r..onTap = () => log.add('tap')),
          DoubleTapGestureRecognizer:
              GestureRecognizerFactoryWithHandlers<DoubleTapGestureRecognizer>(
                  () => DoubleTapGestureRecognizer(),
                  (r) => r..onDoubleTap = () => log.add('double tap')),
          LongPressGestureRecognizer:
              GestureRecognizerFactoryWithHandlers<LongPressGestureRecognizer>(
                  () => LongPressGestureRecognizer(),
                  (r) => r..onLongPress = () => log.add('long press')),
          HoldTapMoveGestureRecognizer:
              GestureRecognizerFactoryWithHandlers<HoldTapMoveGestureRecognizer>(
                  () => HoldTapMoveGestureRecognizer(),
                  (r) => r..onHoldDragStart = (_) => log.add('hold drag')),
          DoubleFinerTapGestureRecognizer:
              GestureRecognizerFactoryWithHandlers<DoubleFinerTapGestureRecognizer>(
                  () => DoubleFinerTapGestureRecognizer(),
                  (r) => r..onDoubleFinerTap = (_) => log.add('two fingers')),
          CustomTouchGestureRecognizer:
              GestureRecognizerFactoryWithHandlers<CustomTouchGestureRecognizer>(
                  () => CustomTouchGestureRecognizer(),
                  (r) => r..onOneFingerPanStart = (_) => log.add('pan')),
        },
        child: const SizedBox.expand()));

void main() {
  const at = Offset(200, 200);

  testWidgets('one finger: tap, double tap, long press and pan', (tester) async {
    final log = <String>[];
    await tester.pumpWidget(_surface(log));

    for (final hold in [0, 60, 200]) {
      final finger = await tester.startGesture(at);
      await tester.pump(Duration(milliseconds: hold));
      await finger.up();
      await tester.pump(const Duration(seconds: 1));
      expect(log, ['tap'], reason: 'held for $hold ms');
      log.clear();
    }

    // The gap between the taps, and how long each one lasts: quick, ordinary and slow.
    for (final (gap, hold) in [(50, 0), (120, 90), (250, 150)]) {
      for (var tap = 0; tap < 2; tap++) {
        final finger = await tester.startGesture(at);
        await tester.pump(Duration(milliseconds: hold));
        await finger.up();
        await tester.pump(Duration(milliseconds: gap));
      }
      await tester.pump(const Duration(seconds: 1));
      expect(log, ['double tap'], reason: '$gap ms between two taps of $hold ms');
      log.clear();
    }

    final finger = await tester.startGesture(at);
    await tester.pump(const Duration(seconds: 1));
    await finger.up();
    await tester.pump(const Duration(seconds: 1));
    expect(log, ['long press']);
    log.clear();

    await tester.dragFrom(at, const Offset(0, 100));
    await tester.pump(const Duration(seconds: 1));
    expect(log, ['pan']);
  });

  testWidgets('two fingers: a tap in either order', (tester) async {
    final log = <String>[];
    await tester.pumpWidget(_surface(log));
    for (final firstUp in [0, 1]) {
      final fingers = [await tester.startGesture(at), await tester.startGesture(at + const Offset(80, 0))];
      await tester.pump(const Duration(milliseconds: 60));
      await fingers[firstUp].up();
      await tester.pump(const Duration(milliseconds: 20));
      await fingers[1 - firstUp].up();
      await tester.pump(const Duration(seconds: 1));
      expect(log, ['two fingers']);
      log.clear();
    }
  });
}
