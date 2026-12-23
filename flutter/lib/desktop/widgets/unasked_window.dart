import 'package:flutter/widgets.dart';
import 'package:window_manager/window_manager.dart';

/// The window of the incoming sessions comes to the front when a viewer calls or writes. Its owner may be typing into another
/// program just then, perhaps a password. The window does not ask for the keyboard, but the desktop can give it one. So nothing in it
/// takes keys from then on, neither the chat nor a button, until he clicks into it or comes back to it himself.
class UnaskedWindow with WindowListener {
  final _keys = FocusNode(
      debugLabel: 'incoming sessions', canRequestFocus: false, skipTraversal: true);
  final _shown = Stopwatch();

  bool get takesKeys => _keys.descendantsAreFocusable;

  /// On Linux only the icon gets a mark, unless [mayTakeKeyboard].
  Future<void> show({required bool mayTakeKeyboard}) async {
    try {
      // He is there already.
      if (await windowManager.isFocused()) return;
      _keys.descendantsAreFocusable = false;
      _shown
        ..reset()
        ..start();
      await windowManager.showUnasked(mayTakeKeyboard: mayTakeKeyboard);
    } catch (e) {
      debugPrint('The window of the incoming sessions: $e');
    }
  }

  void _takeKeys() => _keys.descendantsAreFocusable = true;

  @override
  void onWindowBlur() => _takeKeys();

  @override
  void onWindowFocus() {
    // Right after it was shown, the desktop has given it the focus, and not he.
    if (_shown.elapsed > const Duration(seconds: 2)) _takeKeys();
  }

  Widget around(Widget child) => Listener(
      onPointerDown: (_) => _takeKeys(),
      child: Focus.withExternalFocusNode(focusNode: _keys, child: child));
}

final unaskedWindow = UnaskedWindow();
