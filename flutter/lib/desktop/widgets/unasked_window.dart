import 'package:flutter/material.dart';
import 'package:window_manager/window_manager.dart';

import '../../common.dart';

/// The window of the incoming sessions comes to the front when a viewer calls or writes. Its owner may be typing into another
/// program just then, perhaps a password. The window does not ask for the keyboard, but the desktop can give it one. So nothing in it
/// takes keys from then on, neither the chat nor a button, until he clicks into it or comes back to it himself.
class UnaskedWindow with WindowListener {
  final _keys = FocusNode(
      debugLabel: 'incoming sessions', canRequestFocus: false, skipTraversal: true);
  final isLocked = ValueNotifier(false);
  // After a call, the desktop gives the window the focus, and it may take its time.
  var _desktopGivesFocus = false;
  var _hasFocus = false;
  final _away = Stopwatch();

  /// On Linux only the icon gets a mark, unless [mayTakeKeyboard].
  Future<void> show({required bool mayTakeKeyboard}) async {
    try {
      // He is there already.
      if (await windowManager.isFocused()) return;
      _setLocked(true);
      // A message after a call changes nothing about that.
      if (isLinux && mayTakeKeyboard) _desktopGivesFocus = true;
      await windowManager.showUnasked(mayTakeKeyboard: mayTakeKeyboard);
    } catch (e) {
      debugPrint('The window of the incoming sessions: $e');
    }
  }

  void _setLocked(bool value) {
    _keys.descendantsAreFocusable = !value;
    isLocked.value = value;
  }

  void _click() {
    _desktopGivesFocus = false;
    _setLocked(false);
  }

  @override
  void onWindowBlur() {
    _hasFocus = false;
    _away
      ..reset()
      ..start();
  }

  @override
  void onWindowFocus() {
    if (_hasFocus) return;
    _hasFocus = true;
    if (_desktopGivesFocus) {
      _desktopGivesFocus = false;
      return;
    }
    // Nobody comes back so fast. The desktop has only moved the focus to and fro.
    if (_away.isRunning && _away.elapsed < const Duration(milliseconds: 300)) return;
    _setLocked(false);
  }

  Widget around(Widget child) => Listener(
      onPointerDown: (_) => _click(),
      child: Focus.withExternalFocusNode(focusNode: _keys, child: child));

  /// Says so while the window takes no keys. It goes as soon as the button is down, so it does not wait for the whole click.
  Widget line({void Function()? onTap}) => ValueListenableBuilder(
      valueListenable: isLocked,
      builder: (context, isLocked, _) => isLocked
          ? Listener(
              onPointerDown: (_) {
                _click();
                onTap?.call();
              },
              child: Container(
                width: double.infinity,
                color: MyTheme.accent,
                padding: const EdgeInsets.symmetric(vertical: 5),
                child: Text(translate('Click here to answer'),
                    textAlign: TextAlign.center,
                    style: const TextStyle(color: Colors.white, fontSize: 13)),
              ))
          : const SizedBox.shrink());
}

final unaskedWindow = UnaskedWindow();
