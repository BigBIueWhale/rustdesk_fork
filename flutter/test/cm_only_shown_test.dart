import 'package:flutter/material.dart';
import 'package:flutter_hbb/desktop/pages/server_page.dart';
import 'package:flutter_hbb/generated_bridge.dart';
import 'package:flutter_hbb/models/native_model.dart';
import 'package:flutter_hbb/models/server_model.dart';
import 'package:flutter_test/flutter_test.dart';

class _Binding implements RustdeskImpl {
  @override
  String translate({required String name, required String locale, dynamic hint}) => name;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

Client _client(int id, {required bool onlyShown}) =>
    Client(id, true, false, false, 'Peer', '192.0.2.10', true, true, true)
      ..registryGeneration = id + 100
      ..onlyShown = onlyShown;

void main() {
  testWidgets('a session that ignores the manager has a sentence and no button', (tester) async {
    PlatformFFI.instance.ffiBind = _Binding();
    for (final onlyShown in [false, true]) {
      await tester.pumpWidget(MaterialApp(
        home: Scaffold(
          // The window of the connection manager is this wide.
          body: SizedBox(
            width: 300,
            height: 400,
            child: CmControlPanel(client: _client(7, onlyShown: onlyShown)),
          ),
        ),
      ));
      expect(tester.takeException(), isNull);
      expect(find.text('Disconnect'), onlyShown ? findsNothing : findsOneWidget);
      expect(find.textContaining('Only it can end this session'), onlyShown ? findsOneWidget : findsNothing);
    }
  });

  test('closing the window ends the sessions that listen to it', () async {
    final asked = <int>[];
    await requestCmClientClosures(
        [_client(1, onlyShown: true), _client(2, onlyShown: false)], (id, generation) async {
      expect(generation, id + 100);
      asked.add(id);
      return true;
    });
    expect(asked, [2]);
  });
}
