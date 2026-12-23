import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/common/widgets/system_password_dialog.dart';
import 'package:flutter_rust_bridge/flutter_rust_bridge.dart' show FfiException;
import 'package:flutter_test/flutter_test.dart';

class _Fixture {
  final typed = <(String, bool)>[];
  int deleted = 0;
  bool isSaved = false;
  Object? failure;
  bool isOpen = true;

  Future<void> show(WidgetTester tester, {String reason = '', bool canSave = true}) async {
    await tester.pumpWidget(MaterialApp(
        home: Material(
            child: SystemPasswordDialog(
      isSaved: () async => isSaved,
      type: (password, save) async {
        if (failure != null) throw failure!;
        typed.add((password, save));
      },
      delete: () async => deleted++,
      close: DialogClose(isCurrent: () => isOpen, complete: (_) => isOpen = false),
      reason: reason,
      canSave: canSave,
      translateText: (text) => text,
    ))));
    await tester.pumpAndSettle();
  }
}

void main() {
  testWidgets('it is typed once, and saved only if the user wants that', (tester) async {
    for (final save in [false, true]) {
      await tester.pumpWidget(const SizedBox());
      final fixture = _Fixture();
      await fixture.show(tester);
      expect(find.textContaining('every program that runs under your account here can read it'), findsOneWidget);
      expect(find.text('Delete'), findsNothing);
      await tester.tap(find.text('Type it'));
      await tester.pumpAndSettle();
      expect(fixture.typed, isEmpty);
      await tester.enterText(find.byType(TextField), 'a password');
      if (save) await tester.tap(find.byType(Checkbox));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Type it'));
      await tester.pumpAndSettle();
      expect(fixture.typed, [('a password', save)]);
      expect(fixture.isOpen, isFalse);
    }
  });

  testWidgets('a failure is shown without the password, and it can be tried again', (tester) async {
    final fixture = _Fixture()
      ..failure = const FfiException('RESULT_ERROR', 'there is no connection at the moment\nbacktrace');
    await fixture.show(tester, reason: 'the saved password cannot be read on this computer');
    expect(find.text('the saved password cannot be read on this computer'), findsOneWidget);
    await tester.enterText(find.byType(TextField), 'a password');
    await tester.tap(find.text('Type it'));
    await tester.pumpAndSettle();
    expect(find.text('there is no connection at the moment'), findsOneWidget);
    expect(fixture.isOpen, isTrue);
    fixture.failure = null;
    await tester.tap(find.text('Type it'));
    await tester.pumpAndSettle();
    expect(fixture.typed, [('a password', false)]);
  });

  testWidgets('the viewer in a single file types it and does not offer to save it', (tester) async {
    final fixture = _Fixture();
    await fixture.show(tester, canSave: false);
    expect(find.byType(Checkbox), findsNothing);
    await tester.enterText(find.byType(TextField), 'a password');
    await tester.tap(find.text('Type it'));
    await tester.pumpAndSettle();
    expect(fixture.typed, [('a password', false)]);
  });

  testWidgets('a saved one can be deleted', (tester) async {
    final fixture = _Fixture()..isSaved = true;
    await fixture.show(tester);
    await tester.tap(find.text('Delete'));
    await tester.pumpAndSettle();
    expect((fixture.deleted, fixture.typed.length, fixture.isOpen), (1, 0, false));
  });
}
