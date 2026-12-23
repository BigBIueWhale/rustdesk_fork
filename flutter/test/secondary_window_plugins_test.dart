import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

void main() {
  // The file window is a secondary window with an engine of its own. A plugin that only the main window has does nothing
  // there, and without a word: with `desktop_drop` missing, Windows shows "no drop" over the whole window.
  test('the file window of Windows takes a drop', () {
    final runner = File('windows/runner/flutter_window.cpp').readAsStringSync();
    final start = runner.indexOf('DesktopMultiWindowSetWindowCreatedCallback(');
    expect(start, isNot(-1));
    final secondary = runner.substring(start, runner.indexOf('});', start));
    expect(secondary, contains('DesktopDropPluginRegisterWithRegistrar('));
  });
}
