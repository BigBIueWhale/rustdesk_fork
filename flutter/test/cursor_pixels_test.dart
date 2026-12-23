import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter_hbb/models/model.dart';
import 'package:flutter_hbb/utils/image.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:image/image.dart' as img2;

/// On Linux and Windows the window system gets plain pixels, never a file that it would have to decode.
void main() {
  testWidgets('a scaled pointer is plain pixels in the right order',
      (tester) async {
    final image = img2.Image(width: 40, height: 30, numChannels: 4)
      ..clear(img2.ColorRgba8(10, 20, 30, 40));
    final cursor = CursorData(
        id: '7',
        revision: 1,
        image: image,
        baseData: image.getBytes(),
        hotxOrigin: 3,
        hotyOrigin: 5,
        width: 40,
        height: 30);
    final target = cursor.scaleTarget(2)!;
    expect((target.width, target.height), (80, 60));
    final pixels = cursor.dataForTarget(target)!;
    expect(pixels.length, 80 * 60 * 4);
    expect(pixels.sublist(0, 4), [10, 20, 30, 40]);
    expect(pixels.sublist(pixels.length - 4), [10, 20, 30, 40]);
  });

  testWidgets('the edges of a pointer keep their brightness in the picture',
      (tester) async {
    // White, half and nearly transparent, and a colour that is not grey.
    final plain = Uint8List.fromList(
        [255, 255, 255, 255, 255, 255, 255, 128, 255, 255, 255, 16, 200, 100, 0, 128]);
    final shown = await tester.runAsync(() async {
      final image = await decodeImageFromPixels(
          multipliedWithOpacity(plain), 4, 1, ui.PixelFormat.rgba8888);
      final bytes =
          await image!.toByteData(format: ui.ImageByteFormat.rawStraightRgba);
      image.dispose();
      return bytes!.buffer.asUint8List();
    });
    for (var at = 0; at < plain.length; at++) {
      expect(shown![at], closeTo(plain[at], 2), reason: 'byte $at');
    }
  });

  testWidgets('the own pointers have four bytes for each pixel',
      (tester) async {
    for (final own in [preDefaultCursor, preForbiddenCursor]) {
      await tester.runAsync(() async {
        while (own.cache == null) {
          await Future<void>.delayed(const Duration(milliseconds: 1));
        }
      });
      final cursor = own.cache!;
      expect(cursor.dataForTarget(cursor.scaleTarget(1)!)!.length,
          cursor.scaleTarget(1)!.rgbaBytes);
    }
  });
}
