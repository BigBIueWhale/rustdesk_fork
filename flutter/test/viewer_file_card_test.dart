import 'package:flutter/material.dart';
import 'package:flutter_hbb/desktop/widgets/viewer_file_card.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  testWidgets('the user decides whether the settings stay, and deletes them only after a question', (tester) async {
    var state = 'nothing';
    final asked = <bool>[];
    await tester.pumpWidget(MaterialApp(
        home: Material(
            child: ViewerFileSettings(
                state: () => state,
                translateText: (text) => text,
                onKeep: (keep) async {
                  asked.add(keep);
                  state = keep ? 'beside' : 'nothing';
                }))));
    expect(find.textContaining('Nothing stays'), findsOneWidget);
    expect(find.text('Delete'), findsNothing);
    await tester.tap(find.text('Keep settings beside this file'));
    await tester.pumpAndSettle();
    expect(asked, [true]);
    expect(find.textContaining('Passwords are never kept'), findsOneWidget);
    expect(find.text('Keep settings beside this file'), findsNothing);

    await tester.tap(find.text('Delete'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(asked, [true]);
    await tester.tap(find.text('Delete'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Delete'));
    await tester.pumpAndSettle();
    expect(asked, [true, false]);
    expect(find.textContaining('Nothing stays'), findsOneWidget);
  });

  testWidgets('the second copy offers nothing to change', (tester) async {
    await tester.pumpWidget(MaterialApp(
        home: Material(child: ViewerFileSettings(
                state: () => 'of-another-copy', translateText: (text) => text, onKeep: (_) async => fail('changed')))));
    expect(find.textContaining('Another window'), findsOneWidget);
    expect(find.byType(ElevatedButton), findsNothing);
    expect(find.byType(OutlinedButton), findsNothing);
  });
}
