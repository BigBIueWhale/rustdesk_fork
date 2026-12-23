import 'dart:async';
import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

class CustomTextEdit extends StatefulWidget {
  CustomTextEdit({
    super.key,
    required this.child,
    required this.onInsert,
    required this.onDelete,
    required this.onComposing,
    required this.onAction,
    required this.onKeyEvent,
    required this.focusNode,
    this.autofocus = false,
    this.readOnly = false,
    // this.initEditingState = TextEditingValue.empty,
    this.inputType = TextInputType.text,
    this.inputAction = TextInputAction.newline,
    this.keyboardAppearance = Brightness.light,
    this.deleteDetection = false,
  });

  final Widget child;

  final void Function(String) onInsert;

  final void Function() onDelete;

  final void Function(String?) onComposing;

  final void Function(TextInputAction) onAction;

  final KeyEventResult Function(FocusNode, KeyEvent) onKeyEvent;

  final FocusNode focusNode;

  final bool autofocus;

  final bool readOnly;

  final TextInputType inputType;

  final TextInputAction inputAction;

  final Brightness keyboardAppearance;

  final bool deleteDetection;

  @override
  CustomTextEditState createState() => CustomTextEditState();
}

class CustomTextEditState extends State<CustomTextEdit> with TextInputClient {
  TextInputConnection? _connection;

  // The system keeps what is typed in a text field of its own and reports the whole text after each
  // change. This is the part of it that the terminal has already.
  String _sent = '';

  /// The word that the input method has not finished.
  String _composed = '';

  // Emptying that field is an order that takes effect later, and letters can come before. So it waits
  // for a pause, which also leaves input methods alone. While an order is on its way, the field holds
  // either what was sent or nothing.
  static const _pause = Duration(milliseconds: 100);
  Timer? _emptyTimer;
  Object? _emptyOrder;

  @override
  void initState() {
    widget.focusNode.addListener(_onFocusChange);
    super.initState();
  }

  @override
  void didUpdateWidget(CustomTextEdit oldWidget) {
    super.didUpdateWidget(oldWidget);

    if (widget.focusNode != oldWidget.focusNode) {
      oldWidget.focusNode.removeListener(_onFocusChange);
      widget.focusNode.addListener(_onFocusChange);
    }

    if (!_shouldCreateInputConnection) {
      _closeInputConnectionIfNeeded();
    } else {
      if (oldWidget.readOnly && widget.focusNode.hasFocus) {
        _openInputConnection();
      }
    }
  }

  @override
  void dispose() {
    widget.focusNode.removeListener(_onFocusChange);
    _closeInputConnectionIfNeeded();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return Focus(
      focusNode: widget.focusNode,
      autofocus: widget.autofocus,
      onKeyEvent: _onKeyEvent,
      child: widget.child,
    );
  }

  bool get hasInputConnection => _connection != null && _connection!.attached;

  void requestKeyboard() {
    if (widget.focusNode.hasFocus) {
      _openInputConnection();
    } else {
      widget.focusNode.requestFocus();
    }
  }

  void closeKeyboard() {
    if (hasInputConnection) {
      _connection?.close();
    }
  }

  void setEditableRect(Rect rect, Rect caretRect) {
    if (!hasInputConnection) {
      return;
    }

    _connection?.setEditableSizeAndTransform(
      rect.size,
      Matrix4.translationValues(0, 0, 0),
    );

    _connection?.setCaretRect(caretRect);
  }

  void _onFocusChange() {
    _openOrCloseInputConnectionIfNeeded();
  }

  KeyEventResult _onKeyEvent(FocusNode focusNode, KeyEvent event) {
    if (_currentEditingState.composing.isCollapsed) {
      return widget.onKeyEvent(focusNode, event);
    }

    return KeyEventResult.skipRemainingHandlers;
  }

  void _openOrCloseInputConnectionIfNeeded() {
    if (widget.focusNode.hasFocus && widget.focusNode.consumeKeyboardToken()) {
      _openInputConnection();
    } else if (!widget.focusNode.hasFocus) {
      _closeInputConnectionIfNeeded();
    }
  }

  bool get _shouldCreateInputConnection => kIsWeb || !widget.readOnly;

  void _openInputConnection() {
    if (!_shouldCreateInputConnection) {
      return;
    }

    if (hasInputConnection) {
      _connection!.show();
    } else {
      final config = TextInputConfiguration(
        // Without the window, Windows gives no letters.
        viewId: View.of(context).viewId,
        inputType: widget.inputType,
        inputAction: widget.inputAction,
        keyboardAppearance: widget.keyboardAppearance,
        autocorrect: false,
        enableSuggestions: false,
        enableIMEPersonalizedLearning: false,
      );

      _connection = TextInput.attach(this, config);

      _connection!.show();

      // setEditableRect(Rect.zero, Rect.zero);

      _forgetOrder();
      _fieldIsEmpty();
      _connection!.setEditingState(_initEditingState);
    }
  }

  void _closeInputConnectionIfNeeded() {
    _forgetOrder();
    if (_connection != null && _connection!.attached) {
      _connection!.close();
      _connection = null;
    }
  }

  TextEditingValue get _initEditingState => widget.deleteDetection
      ? const TextEditingValue(
          text: '  ',
          selection: TextSelection.collapsed(offset: 2),
        )
      : const TextEditingValue(
          text: '',
          selection: TextSelection.collapsed(offset: 0),
        );

  late var _currentEditingState = _initEditingState.copyWith();

  @override
  TextEditingValue? get currentTextEditingValue {
    return _currentEditingState;
  }

  @override
  AutofillScope? get currentAutofillScope {
    return null;
  }

  @override
  void updateEditingValue(TextEditingValue value) {
    _emptyTimer?.cancel();
    final text = value.text;
    if (_emptyOrder != null &&
        _difference(_initEditingState.text, text) <= _difference(_sent, text)) {
      _forgetOrder();
      _fieldIsEmpty();
    }
    _currentEditingState = value;

    final composing = value.composing;
    if (composing.isCollapsed) {
      widget.onComposing(null);
      _send(text, composed: _composed);
      _composed = '';
      if (text != _initEditingState.text && _emptyOrder == null) {
        // A keyboard that finds nothing to delete does not report Backspace any more.
        if (text.length < _initEditingState.text.length) {
          _emptyField();
        } else {
          _emptyTimer = Timer(_pause, _emptyField);
        }
      }
    } else {
      _composed = composing.textInside(text);
      widget.onComposing(_composed);
      final finished = composing.textBefore(text);
      if (finished.startsWith(_sent)) _send(finished);
    }
  }

  /// Turns what the terminal has into [text], as a person would at the end of a line. [composed] is the word that
  /// was not finished before.
  void _send(String text, {String composed = ''}) {
    final same = _commonLength(_sent, text);
    final deleted = _sent.substring(same).characters.length;
    _sent = text;
    for (var i = 0; i < deleted; i++) {
      widget.onDelete();
    }
    if (same == text.length) return;
    final inserted = text.substring(same);
    if (composed.isNotEmpty && inserted == '$composed\n') {
      // The Enter key has finished the word. Every other text with a line break is a paste.
      widget.onInsert(composed);
      widget.onInsert('\n');
    } else {
      widget.onInsert(inserted);
    }
  }

  static int _commonLength(String a, String b) {
    var length = 0;
    while (length < min(a.length, b.length) &&
        a.codeUnitAt(length) == b.codeUnitAt(length)) {
      length++;
    }
    // Both halves of a character belong together.
    if (length > 0 && a.codeUnitAt(length - 1) & 0xFC00 == 0xD800) length--;
    return length;
  }

  /// How much was typed and deleted if the field held [from] before. It was something, because the
  /// system reports changes.
  static int _difference(String from, String to) => from == to
      ? from.length + to.length + 1
      : from.length + to.length - 2 * _commonLength(from, to);

  Future<void> _emptyField() async {
    if (!hasInputConnection) return;
    final order = _emptyOrder = Object();
    try {
      // TextInputConnection.setEditingState sends the same, but does not tell when it was done.
      await SystemChannels.textInput.invokeMethod<void>(
          'TextInput.setEditingState', _initEditingState.toJSON());
      if (identical(order, _emptyOrder)) _fieldIsEmpty();
    } catch (e) {
      debugPrint('The text field was not emptied: $e');
    } finally {
      if (identical(order, _emptyOrder)) _emptyOrder = null;
    }
  }

  void _fieldIsEmpty() {
    _currentEditingState = _initEditingState;
    _sent = _initEditingState.text;
    _composed = '';
  }

  void _forgetOrder() {
    _emptyTimer?.cancel();
    _emptyOrder = null;
  }

  @override
  void performAction(TextInputAction action) {
    // print('performAction $action');
    widget.onAction(action);
  }

  @override
  void updateFloatingCursor(RawFloatingCursorPoint point) {
    // print('updateFloatingCursor $point');
  }

  @override
  void showAutocorrectionPromptRect(int start, int end) {
    // print('showAutocorrectionPromptRect');
  }

  @override
  void connectionClosed() {
    // print('connectionClosed');
  }

  @override
  void performPrivateCommand(String action, Map<String, dynamic> data) {
    // print('performPrivateCommand $action');
  }

  @override
  void insertTextPlaceholder(Size size) {
    // print('insertTextPlaceholder');
  }

  @override
  void removeTextPlaceholder() {
    // print('removeTextPlaceholder');
  }

  @override
  void showToolbar() {
    // print('showToolbar');
  }
}
