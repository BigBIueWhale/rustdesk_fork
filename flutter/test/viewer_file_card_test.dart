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

  testWidgets('the start page says that settings are kept, and lets the user leave them', (tester) async {
    var state = 'beside';
    Widget page() => MaterialApp(
        home: Material(
            child: ViewerFileNotice(
                state: () => state, translateText: (text) => text, onLeave: () async => state = 'nothing')));
    await tester.pumpWidget(page());
    expect(find.textContaining('are kept in the folder'), findsOneWidget);
    await tester.tap(find.text('Keep nothing this time'));
    await tester.pumpAndSettle();
    expect(state, 'nothing');
    expect(find.byType(TextButton), findsNothing);
    for (final other in ['', 'alone', 'of-another-copy', 'only-read', 'failed']) {
      state = other;
      await tester.pumpWidget(const SizedBox());
      await tester.pumpWidget(page());
      expect(find.byType(TextButton), findsNothing, reason: other);
    }
  });

  testWidgets('what could not be removed is said, and can be tried again in both places', (tester) async {
    for (final isStartPage in [true, false]) {
      var state = 'beside';
      var attempts = 0;
      Future<void> tryAgain() async {
        if (++attempts == 2) state = 'nothing';
      }
      await tester.pumpWidget(const SizedBox());
      await tester.pumpWidget(MaterialApp(
          home: Material(
              child: isStartPage
                  ? ViewerFileNotice(
                      state: () => state,
                      translateText: (text) => text,
                      onLeave: () async => state = 'still-there',
                      onTryAgain: tryAgain)
                  : ViewerFileSettings(
                      state: () => state,
                      translateText: (text) => text,
                      onKeep: (_) async => state = 'still-there',
                      onTryAgain: tryAgain))));
      await tester.tap(find.text(isStartPage ? 'Keep nothing this time' : 'Delete'));
      await tester.pumpAndSettle();
      if (!isStartPage) {
        await tester.tap(find.text('Delete'));
        await tester.pumpAndSettle();
      }
      expect(find.textContaining('Not everything could be removed'), findsOneWidget);
      await tester.tap(find.text('Try again'));
      await tester.pumpAndSettle();
      expect(find.textContaining('Not everything could be removed'), findsOneWidget);
      await tester.tap(find.text('Try again'));
      await tester.pumpAndSettle();
      expect(attempts, 2);
      expect(find.text('Try again'), findsNothing);
    }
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
