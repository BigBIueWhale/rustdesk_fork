import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_hbb/desktop/widgets/shown_drop_target.dart';

class ListSearchActionListener extends StatelessWidget {
  final FocusNode node;
  final TimeoutStringBuffer buffer;
  final Widget child;
  final Function(String) onNext;
  final Function(String) onSearch;
  final VoidCallback? onSelectAll;

  const ListSearchActionListener(
      {super.key,
      required this.node,
      required this.buffer,
      required this.child,
      required this.onNext,
      required this.onSearch,
      this.onSelectAll});

  @mustCallSuper
  @override
  Widget build(BuildContext context) {
    return Focus(
        autofocus: true,
        onFocusChange: (hasFocus) {
          if (!hasFocus) buffer.clear();
        },
        onKeyEvent: (_, kv) {
          // Not for a list on a tab that is not shown: it would be selected or searched unseen.
          if (!isOnShownPage(context)) return KeyEventResult.ignored;
          final keyboard = HardwareKeyboard.instance;
          // Ctrl+Alt can produce text through AltGr keyboard layouts.
          if (keyboard.isMetaPressed ||
              (keyboard.isControlPressed && !keyboard.isAltPressed)) {
            final selectAll = onSelectAll;
            if (selectAll != null &&
                kv.logicalKey == LogicalKeyboardKey.keyA &&
                (Theme.of(context).platform == TargetPlatform.macOS
                    ? keyboard.isMetaPressed
                    : keyboard.isControlPressed)) {
              if (kv is KeyDownEvent) selectAll();
              return KeyEventResult.handled;
            }
            return KeyEventResult.ignored;
          }
          final ch = kv.character;
          if (ch == null) {
            return KeyEventResult.ignored;
          }
          final action = buffer.input(ch);
          switch (action) {
            case ListSearchAction.search:
              onSearch(buffer.buffer);
              break;
            case ListSearchAction.next:
              onNext(buffer.buffer);
              break;
          }
          return KeyEventResult.ignored;
        },
        focusNode: node,
        child: child);
  }
}

enum ListSearchAction { search, next }

class TimeoutStringBuffer {
  var _buffer = "";
  late DateTime _duration;

  static int timeoutMilliSec = 1500;

  String get buffer => _buffer;

  TimeoutStringBuffer() {
    _duration = DateTime.now();
  }

  void clear() {
    _buffer = "";
  }

  ListSearchAction input(String ch) {
    ch = ch.toLowerCase();
    final curr = DateTime.now();
    try {
      if (curr.difference(_duration).inMilliseconds > timeoutMilliSec) {
        _buffer = ch;
        return ListSearchAction.search;
      } else {
        if (ch == _buffer) {
          return ListSearchAction.next;
        } else {
          _buffer += ch;
          return ListSearchAction.search;
        }
      }
    } finally {
      _duration = curr;
    }
  }
}
