import 'package:flutter/material.dart';
import 'package:flutter_hbb/desktop/pages/file_manager_page.dart';
import 'package:flutter_hbb/desktop/widgets/menu_button.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  testWidgets('every button above the files can be reached in a narrow window', (tester) async {
    for (final isLocal in [true, false]) {
      // As in a wide window, in one that fills half of a small screen, and narrower than all buttons together.
      for (final width in [500.0, 192.0, 100.0]) {
        final pressed = <int>[];
        await tester.pumpWidget(MaterialApp(
          home: Scaffold(
            body: Center(
              child: SizedBox(
                width: width,
                child: FileButtons(isLocal: isLocal, buttons: [
                  for (var at = 0; at < 4; at++)
                    MenuButton(
                      onPressed: () => pressed.add(at),
                      color: Colors.white,
                      hoverColor: Colors.grey,
                      child: Icon(Icons.more_vert, key: ValueKey(at), size: 32),
                    ),
                ], send: [
                  ElevatedButton(onPressed: () => pressed.add(4), child: const Text('Send')),
                ]),
              ),
            ),
          ),
        ));
        expect(tester.takeException(), isNull);
        final buttons = [for (var at = 0; at < 4; at++) find.byKey(ValueKey(at)), find.text('Send')];
        for (final button in buttons) {
          await tester.tap(button);
        }
        expect(pressed, [0, 1, 2, 3, 4], reason: 'width $width');
        final sameLine = tester.getCenter(buttons.first).dy == tester.getCenter(buttons.last).dy;
        expect(sameLine, width == 500);
        final send = tester.getCenter(buttons.last).dx, menu = tester.getCenter(buttons[3]).dx;
        if (sameLine) expect(send > menu, isLocal);
      }
    }
  });
}
