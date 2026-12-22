import 'dart:ui';

import 'package:flutter_hbb/utils/window_frame.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  const small = Rect.fromLTWH(0, 27, 1280, 773);
  const right = Rect.fromLTWH(1280, 0, 1920, 1080);

  test('a window larger than its screen shrinks to it and moves onto it', () {
    expect(fitWindowToScreens(const Rect.fromLTWH(0, 53, 1300, 740), [small]),
        const Rect.fromLTWH(0, 53, 1280, 740));
    expect(
        fitWindowToScreens(const Rect.fromLTWH(200, 300, 2560, 1400), [small]),
        small);
  });

  test('a window that fits stays where the user put it', () {
    for (final frame in const [
      Rect.fromLTWH(100, 100, 800, 600),
      Rect.fromLTWH(900, 500, 800, 600),
      Rect.fromLTWH(-400, 100, 800, 600),
    ]) {
      expect(fitWindowToScreens(frame, [small]), frame);
    }
  });

  test('a window across two screens keeps its size while both are there', () {
    const frame = Rect.fromLTWH(200, 100, 2600, 700);
    expect(fitWindowToScreens(frame, [small, right]), frame);
    expect(fitWindowToScreens(frame, [small]).width, 1280);
  });
}
