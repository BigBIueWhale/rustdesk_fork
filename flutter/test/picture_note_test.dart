import 'package:flutter/material.dart';
import 'package:flutter_hbb/common/widgets/overlay.dart';
import 'package:flutter_hbb/generated_bridge.dart';
import 'package:flutter_hbb/models/native_model.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:get/get.dart';

class _Binding implements RustdeskImpl {
  @override
  String translate({required String name, required String locale, dynamic hint}) => name;

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnsupportedError('Unexpected access: ${invocation.memberName}');
}

void main() {
  setUpAll(() => PlatformFFI.instance.ffiBind = _Binding());

  testWidgets('a display without a new picture says so until it has one',
      (tester) async {
    final notes = <int, String>{}.obs;
    final silentSeconds = 0.obs;
    var clicks = 0;
    // As large as a display in a window that shows sixteen of them, and as one
    // that has a window for itself.
    for (final size in [const Size(80, 45), const Size(800, 600)]) {
      await tester.pumpWidget(MaterialApp(
        home: Center(
          child: SizedBox.fromSize(
            size: size,
            child: Stack(fit: StackFit.expand, children: [
              GestureDetector(
                  onTap: () => clicks++, child: const ColoredBox(color: Colors.red)),
              PictureNote(notes, 1,
                  takesInput: () =>
                      silentSeconds.value == 0 && size.width > 100),
            ]),
          ),
        ),
      ));
      expect(find.byType(Text), findsNothing);

      notes[0] = 'another display';
      await tester.pump();
      expect(find.byType(Text), findsNothing);

      const note = 'There is not enough memory to show display {2}. '
          'Show fewer displays, or choose a lower resolution.';
      notes[1] = note;
      await tester.pump();
      expect(find.byType(Text), findsOneWidget);
      expect(find.textContaining('Mouse and keyboard'),
          size.width > 100 ? findsOneWidget : findsNothing);
      // A phone that shows nothing takes no input either.
      notes[1] = kPhoneShowsNothing;
      await tester.pump();
      expect(find.textContaining('Mouse and keyboard'), findsNothing);
      notes[1] = note;
      await tester.pump();
      // Nothing is sent while the remote computer does not answer.
      silentSeconds.value = 5;
      await tester.pump();
      expect(find.textContaining('Mouse and keyboard'), findsNothing);
      expect(find.textContaining('not enough memory'), findsOneWidget);
      silentSeconds.value = 0;
      await tester.pump();
      expect(tester.takeException(), isNull);
      // The picture is covered, and the remote computer gets the click.
      final cover = tester.widget<Container>(find.descendant(
          of: find.byType(PictureNote), matching: find.byType(Container)));
      expect(cover.color!.opacity, greaterThan(0.7));
      expect(tester.getSize(find.byWidget(cover)), size);
      clicks = 0;
      await tester.tapAt(tester.getCenter(find.byType(PictureNote)));
      expect(clicks, 1);

      notes.remove(1);
      await tester.pump();
      expect(find.byType(Text), findsNothing);
      notes.clear();
    }
  });
}
