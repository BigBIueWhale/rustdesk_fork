import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/generated_bridge.dart';
import 'package:flutter_hbb/main.dart' as application;
import 'package:flutter_hbb/models/native_model.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:get/get.dart';

class _Binding implements RustdeskImpl {
  @override
  String mainUriPrefixSync({dynamic hint}) => 'rustdesk://';
  @override
  String mainPeerIdOf({required String address, dynamic hint}) => address;
  @override
  String translate({required String name, required String locale, dynamic hint}) => name;
  @override
  String getLocalFlutterOption({required String k, dynamic hint}) => '';

  @override
  dynamic noSuchMethod(Invocation invocation) => throw UnsupportedError('Unexpected access: ${invocation.memberName}');
}

void main() {
  const channel = MethodChannel('window_manager');

  /// What the main window is told when it has a question while it is hidden or not.
  Future<List<String>> ask(WidgetTester tester, {required bool isVisible}) async {
    final calls = <String>[];
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(channel, (call) async {
      calls.add(call.method);
      if (call.method == 'isVisible') return isVisible;
      return call.method.startsWith('is') ? false : null;
    });
    addTearDown(() => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(channel, null));
    await tester.runAsync(mainWindowAsks);
    return calls;
  }

  testWidgets('on Linux, a question in the hidden main window is seen', (tester) async {
    final calls = await ask(tester, isVisible: false);
    expect(calls, containsAllInOrder(['isVisible', 'show', 'focus']));
  });

  testWidgets('a visible main window comes forward without the keyboard', (tester) async {
    final calls = await ask(tester, isVisible: true);
    expect(calls, contains('showUnasked'));
    expect(calls, isNot(contains('focus')));
  });

  testWidgets('another start with an address is asked about in the main window', (tester) async {
    PlatformFFI.instance.ffiBind = _Binding();
    isTest = true;
    addTearDown(() => isTest = false);
    await initGlobalFFI();
    final calls = <String>[];
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(channel, (call) async {
      calls.add(call.method);
      return call.method.startsWith('is') ? false : null;
    });
    addTearDown(() => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(channel, null));
    await tester.pumpWidget(GetMaterialApp(navigatorKey: globalKey, home: const Scaffold()));
    application.listenToOtherStarts();

    final event = jsonEncode({'name': 'on_url_scheme_received', 'url': 'rustdesk://terminal/192.0.2.10'});
    expect(PlatformFFI.instance.eventDispatcher.dispatch(event), isTrue);
    await tester.pumpAndSettle();

    expect(find.textContaining('192.0.2.10'), findsOneWidget);
    expect(calls, contains('show'));
    gFFI.dialogManager.dismissAll();
    await tester.pumpAndSettle();
  });
}
