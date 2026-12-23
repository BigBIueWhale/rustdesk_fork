import 'dart:async';
import 'dart:collection';
import 'dart:convert';
import 'package:desktop_multi_window/desktop_multi_window.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/consts.dart';
import 'package:flutter_hbb/main.dart';
import 'package:xterm/xterm.dart';

import 'model.dart';
import 'platform_model.dart';
import 'terminal_output_decoder.dart';

class TerminalModel with ChangeNotifier {
  final String id; // peer id
  final FFI parent;
  final int terminalId;
  final Future<void> Function(String data) _sendInput;
  final String Function(String text) _translate;
  late final Terminal terminal;
  late final TerminalController terminalController;

  bool _terminalOpened = false;
  bool get terminalOpened => _terminalOpened;
  Object? _openGeneration;

  bool _disposed = false;
  TerminalOutputDecoder _outputDecoder = TerminalOutputDecoder();

  bool get _isCurrent =>
      !_disposed && identical(parent.terminalModels[terminalId], this);

  var _inputBuffer = ListQueue<String>();
  Completer<void>? _inputDrain;
  // Output waits here while the terminal view has no valid dimensions, because writing before the
  // layout is complete leads to NaN errors, and while earlier output is still being written.
  final _output = ListQueue<_TerminalOutputChunk>();
  int _outputLength = 0;
  Timer? _outputTimer;
  // What a view that was never shown keeps. More lines than this has do not fit into the terminal.
  static const int _kMaxHiddenOutputChars = 1024 * 1024;
  // How long one turn of the event loop writes output. The window has to stay usable whatever the
  // remote computer sends.
  static const _kOutputSlice = Duration(milliseconds: 8);
  static const int _kOutputPieceChars = 1024;
  final Stopwatch Function() _stopwatch;
  // Programs can ask the terminal questions. No more output is read while this many answers wait.
  static const int _kMaxWaitingInput = 1024;
  // View ready state: true when terminal has valid dimensions, safe to write
  bool _terminalViewReady = false;
  bool _markViewReadyScheduled = false;
  bool _suppressTerminalOutput = false;
  bool _suppressNextTerminalDataOutput = false;

  void Function(int w, int h, int pw, int ph)? onResizeExternal;

  // The columns and rows that the remote computer knows.
  (int, int)? _toldSize;
  final Future<void> Function(int cols, int rows) _sendSize;

  Future<void> _tellSize(int cols, int rows) async {
    if (!_isCurrent || _toldSize == (cols, rows)) return;
    _toldSize = (cols, rows);
    try {
      await _sendSize(cols, rows);
    } catch (e) {
      debugPrint('[TerminalModel] Error resizing terminal: $e');
    }
  }

  Future<void> _handleInput(String data) async {
    if (!_isCurrent) return;
    // Soft keyboards (notably iOS) emit '\n' when Enter is pressed, while a
    // real keyboard's Enter sends '\r'. Some Android keyboards also emit '\n'.
    // - Peer Windows: '\r' works, '\n' is just a newline.
    // - Peer Linux: canonical-mode shells accept both, but raw-mode apps
    //   (readline, prompt_toolkit, vim, TUI frameworks) expect '\r'.
    // - Peer macOS: same as Linux, raw-mode apps expect '\r'
    //   (https://github.com/rustdesk/rustdesk/issues/14907).
    // So on mobile / web-mobile, always normalize a lone '\n' to '\r'.
    // We deliberately do not touch multi-character payloads (e.g. pasted text)
    // so embedded newlines in pasted content are preserved.
    final isMobileOrWebMobile = (isMobile || (isWeb && !isWebDesktop));
    if (isMobileOrWebMobile && data == '\n') {
      data = '\r';
    }
    _inputBuffer.addLast(data);
    final generation = _openGeneration;
    if (_terminalOpened && generation != null) {
      await _processBufferedInputAsync(generation);
    }
  }

  TerminalModel(this.parent, this.terminalId,
      {Future<void> Function(String data)? sendInput,
      Future<void> Function(int cols, int rows)? sendSize,
      String Function(String text)? translateText,
      Stopwatch Function() stopwatch = Stopwatch.new})
      : id = parent.id,
        _translate = translateText ?? translate,
        _stopwatch = stopwatch,
        _sendInput = sendInput ??
            ((data) => bind.sessionSendTerminalInput(
                  sessionId: parent.sessionId,
                  terminalId: terminalId,
                  data: data,
                )),
        _sendSize = sendSize ??
            ((cols, rows) => bind.sessionResizeTerminal(
                  sessionId: parent.sessionId,
                  terminalId: terminalId,
                  rows: rows,
                  cols: cols,
                )) {
    terminal = Terminal(maxLines: 10000);
    terminalController = TerminalController();

    // Setup terminal callbacks
    terminal.onOutput = (data) {
      if (_suppressTerminalOutput) return;
      _handleInput(data);
    };

    terminal.confirmLines = _confirmLines;

    terminal.onResize = (w, h, pw, ph) async {
      if (!_isCurrent) return;
      // Validate all dimensions before using them
      if (w > 0 && h > 0 && pw > 0 && ph > 0) {
        debugPrint(
            '[TerminalModel] Terminal resized to ${w}x$h (pixel: ${pw}x$ph)');

        // This piece of code must be placed before the conditional check in order to initialize properly.
        onResizeExternal?.call(w, h, pw, ph);

        // Mark terminal view as ready and flush any buffered output on first valid resize.
        // Must be after onResizeExternal so the view layer has valid dimensions before flushing.
        if (!_terminalViewReady) {
          _scheduleMarkViewReady();
        }

        if (_terminalOpened) await _tellSize(w, h);
      } else {
        debugPrint(
            '[TerminalModel] Invalid terminal dimensions: ${w}x$h (pixel: ${pw}x$ph)');
      }
    };
  }

  static const int _kMaxShownPaste = 2000;
  // Enter often follows a paste at once, and then it was meant for the program.
  static const _kIgnoredEnter = Duration(seconds: 1);

  /// Any connected computer can replace the clipboard, so the user sees what would run here.
  Future<bool> _confirmLines(String text) async {
    if (!_isCurrent) return false;
    final start = text.characters.take(_kMaxShownPaste).string;
    final lines = const LineSplitter().convert(text).length;
    var takesEnter = false;
    final wait = Timer(_kIgnoredEnter, () => takesEnter = true);
    final confirmed = await parent.dialogManager.show<bool>(
        (setState, close, context) => CustomAlertDialog(
              title: Text(_translate('Paste')),
              content: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                mainAxisSize: MainAxisSize.min,
                children: [
                  Text(_translate('Each line runs as soon as it is pasted.')),
                  Text(_translate('Lines: {$lines}')),
                  const SizedBox(height: 10),
                  Text(start.length < text.length ? '$start\u2026' : start,
                      style: const TextStyle(fontFamily: 'monospace')),
                ],
              ),
              actions: [
                dialogButton('Cancel',
                    onPressed: () => close(false),
                    isOutline: true,
                    translateText: _translate),
                dialogButton('Paste',
                    onPressed: () => close(true), translateText: _translate),
              ],
              onSubmit: () {
                if (takesEnter) close(true);
              },
              onCancel: () => close(false),
            ),
        tag: 'paste-$terminalId').whenComplete(wait.cancel);
    return confirmed == true && _isCurrent;
  }

  void onReady() {
    if (!_isCurrent) return;
    parent.dialogManager.dismissAll();

    // Fire and forget - don't block onReady. If the transport reconnects while
    // this model is still open, re-send OpenTerminal so the remote service marks
    // the persistent session active again and resumes output streaming.
    openTerminal(force: _terminalOpened).catchError((e) {
      debugPrint('[TerminalModel] Error opening terminal: $e');
    });
  }

  Future<void> openTerminal({bool force = false}) async {
    if (!_isCurrent) return;
    if (_terminalOpened && !force) return;
    // Request the remote side to open a terminal with default shell
    // The remote side will decide which shell to use based on its OS

    // Get terminal dimensions, ensuring they are valid
    int rows = 24;
    int cols = 80;

    if (terminal.viewHeight > 0) {
      rows = terminal.viewHeight;
    }
    if (terminal.viewWidth > 0) {
      cols = terminal.viewWidth;
    }

    debugPrint(
        '[TerminalModel] Opening terminal $terminalId, sessionId: ${parent.sessionId}, size: ${cols}x$rows');
    _toldSize = (cols, rows);
    try {
      await bind
          .sessionOpenTerminal(
        sessionId: parent.sessionId,
        terminalId: terminalId,
        rows: rows,
        cols: cols,
      )
          .timeout(
        const Duration(seconds: 5),
        onTimeout: () {
          throw TimeoutException(
              'sessionOpenTerminal timed out after 5 seconds');
        },
      );
      debugPrint('[TerminalModel] sessionOpenTerminal called successfully');
    } catch (e) {
      debugPrint('[TerminalModel] Error calling sessionOpenTerminal: $e');
      // Optionally show error to user
      if (e is TimeoutException) {
        _writeToTerminal('Failed to open terminal: Connection timeout\r\n');
      }
    }
  }

  Future<void> sendVirtualKey(String data) async {
    return _handleInput(data);
  }

  Future<void> closeTerminal() async {
    if (_isCurrent && _terminalOpened) {
      final generation = _openGeneration;
      try {
        await bind
            .sessionCloseTerminal(
          sessionId: parent.sessionId,
          terminalId: terminalId,
        )
            .timeout(
          const Duration(seconds: 3),
          onTimeout: () {
            throw TimeoutException(
                'sessionCloseTerminal timed out after 3 seconds');
          },
        );
        debugPrint('[TerminalModel] sessionCloseTerminal called successfully');
      } catch (e) {
        debugPrint('[TerminalModel] Error calling sessionCloseTerminal: $e');
        // Continue with cleanup even if close fails
      }
      if (!_isCurrent || !identical(_openGeneration, generation)) return;
      _openGeneration = null;
      _terminalOpened = false;
      _retireTerminalInput();
      _retireTerminalOutput();
      notifyListeners();
    }
  }

  static int getTerminalIdFromEvt(Map<String, dynamic> evt) {
    if (evt.containsKey('terminal_id')) {
      final v = evt['terminal_id'];
      if (v is int) {
        // Desktop and mobile send terminal_id as an int
        return v;
      } else if (v is String) {
        // Web sends terminal_id as a string
        final parsed = int.tryParse(v);
        if (parsed != null) {
          return parsed;
        } else {
          debugPrint(
              '[TerminalModel] Failed to parse terminal_id as integer: $v. Expected a numeric string.');
          return 0;
        }
      } else {
        // Unexpected type, log and handle gracefully
        debugPrint(
            '[TerminalModel] Unexpected terminal_id type: ${v.runtimeType}, value: $v. Expected int or String.');
        return 0;
      }
    } else {
      debugPrint('[TerminalModel] Event does not contain terminal_id');
      return 0;
    }
  }

  static bool getSuccessFromEvt(Map<String, dynamic> evt) {
    if (evt.containsKey('success')) {
      final v = evt['success'];
      if (v is bool) {
        // Desktop and mobile
        return v;
      } else if (v is String) {
        // Web
        return v.toLowerCase() == 'true';
      } else {
        // Unexpected type, log and handle gracefully
        debugPrint(
            '[TerminalModel] Unexpected success type: ${v.runtimeType}, value: $v. Expected bool or String.');
        return false;
      }
    } else {
      debugPrint('[TerminalModel] Event does not contain success');
      return false;
    }
  }

  void handleTerminalResponse(Map<String, dynamic> evt) {
    final String? type = evt['type'];
    final int evtTerminalId = getTerminalIdFromEvt(evt);
    final cost = costOfEvt(evt);

    // Only handle events for this terminal
    if (!_isCurrent || evtTerminalId != terminalId) {
      debugPrint(
          '[TerminalModel] Ignoring event for terminal $evtTerminalId (not mine)');
      _outputDone(cost);
      return;
    }

    if (type == 'data') {
      _handleTerminalData(evt, cost);
      return;
    }
    try {
      switch (type) {
        case 'opened':
          _handleTerminalOpened(evt);
          break;
        case 'closed':
          _handleTerminalClosed(evt);
          break;
        case 'error':
          _handleTerminalError(evt);
          break;
      }
    } finally {
      _outputDone(cost);
    }
  }

  /// What the native side counts for an event until it is told that the event is dealt with.
  static int costOfEvt(Map<String, dynamic> evt) {
    final cost = evt['cost'];
    return cost is int ? cost : 0;
  }

  void _outputDone(int cost) {
    if (cost > 0) parent.terminalOutputShown(cost);
  }

  void _handleTerminalOpened(Map<String, dynamic> evt) {
    final bool success = getSuccessFromEvt(evt);
    final String message = evt['message']?.toString() ?? '';
    final String? serviceId = evt['service_id']?.toString();

    debugPrint(
        '[TerminalModel] Terminal opened response: success=$success, message=$message, service_id=$serviceId');

    if (success) {
      if (_terminalOpened) _retireTerminalInput();
      _retireTerminalOutput();
      _outputDecoder = TerminalOutputDecoder();
      final generation = Object();
      _openGeneration = generation;
      _terminalOpened = true;
      // With a saved password the login can be faster than the first layout of the window.
      unawaited(_tellSize(terminal.viewWidth, terminal.viewHeight));

      // On reconnect, the server may replay recent output. That replay can include
      // terminal queries like DSR/DA; xterm answers them through onOutput as
      // "^[[1;1R^[[2;2R^[[>0;0;0c", which must not be sent back to the peer.
      final replayTerminalOutput = evt['replay_terminal_output'];
      _suppressNextTerminalDataOutput = replayTerminalOutput == true ||
          message == 'Reconnected to existing terminal with pending output';

      // Fallback: if terminal view is not yet ready but already has valid
      // dimensions (e.g. layout completed before open response arrived),
      // mark view ready now to avoid output stuck in buffer indefinitely.
      if (!_terminalViewReady &&
          terminal.viewWidth > 0 &&
          terminal.viewHeight > 0) {
        _scheduleMarkViewReady();
      }

      // Process any buffered input
      _processBufferedInputAsync(generation).then((_) {
        if (_isCurrent && identical(_openGeneration, generation)) {
          notifyListeners();
        }
      }).catchError((e) {
        debugPrint('[TerminalModel] Error processing buffered input: $e');
        if (_isCurrent && identical(_openGeneration, generation)) {
          notifyListeners();
        }
      });

      final persistentSessions =
          (evt['persistent_sessions'] as List<dynamic>? ?? [])
              .whereType<int>()
              .where((id) => !parent.terminalModels.containsKey(id))
              .toList();
      if (kWindowId != null && persistentSessions.isNotEmpty) {
        DesktopMultiWindow.invokeMethod(
            kWindowId!,
            kWindowEventRestoreTerminalSessions,
            jsonEncode({
              'peer_id': id,
              'persistent_sessions': persistentSessions,
            }));
      }
    } else {
      _writeToTerminal('Failed to open terminal: $message\r\n');
    }
  }

  Future<void> _processBufferedInputAsync(Object generation) {
    final active = _inputDrain;
    if (active != null) return active.future;
    final completion = Completer<void>();
    _inputDrain = completion;
    unawaited(_drainTerminalInput(_inputBuffer, generation, completion));
    return completion.future;
  }

  Future<void> _drainTerminalInput(ListQueue<String> buffer, Object generation,
      Completer<void> completion) async {
    try {
      while (_isCurrent &&
          identical(_openGeneration, generation) &&
          buffer.isNotEmpty) {
        final data = buffer.removeFirst();
        try {
          await _sendInput(data);
        } catch (e) {
          debugPrint('[TerminalModel] Error sending terminal input: $e');
        }
      }
    } finally {
      buffer.clear();
      if (identical(_inputDrain, completion)) _inputDrain = null;
      completion.complete();
    }
  }

  void _retireTerminalInput() {
    _inputBuffer.clear();
    _inputBuffer = ListQueue<String>();
    _inputDrain = null;
  }

  void _handleTerminalData(Map<String, dynamic> evt, int cost) {
    final data = evt['data'];
    var text = '';
    var suppressOutput = false;

    if (data != null) {
      suppressOutput = _suppressNextTerminalDataOutput;
      _suppressNextTerminalDataOutput = false;
      try {
        List<int> bytes;
        if (data is String) {
          // Try to decode as base64 first
          try {
            bytes = base64Decode(data);
          } on FormatException {
            // If base64 decode fails, treat as plain text
            bytes = utf8.encode(data);
          }
        } else if (data is List) {
          // Handle if data comes as byte array
          bytes = List<int>.from(data);
        } else {
          debugPrint('[TerminalModel] Unknown data type: ${data.runtimeType}');
          bytes = const [];
        }

        text = _outputDecoder.add(bytes);
      } catch (e) {
        debugPrint('[TerminalModel] Failed to process terminal data: $e');
      }
    }
    _writeToTerminal(text,
        suppressTerminalOutput: suppressOutput, cost: cost);
  }

  /// Write text to the terminal, after everything that waits already.
  /// All terminal output should go through this method to avoid NaN errors
  /// from writing before the terminal view has valid layout dimensions.
  void _writeToTerminal(
    String text, {
    bool suppressTerminalOutput = false,
    int cost = 0,
  }) {
    if (!_isCurrent || text.isEmpty) {
      _outputDone(cost);
      return;
    }
    if (!_terminalViewReady) {
      // The host does not have to wait for a view that may never be shown, so this output has a
      // limit of its own. Whole chunks go, to preserve ANSI sequences.
      _outputDone(cost);
      cost = 0;
      while (_output.isNotEmpty &&
          _outputLength + text.length > _kMaxHiddenOutputChars) {
        _outputLength -= _output.removeFirst().text.length;
      }
    }
    _output.add(_TerminalOutputChunk(
        text, _openGeneration, suppressTerminalOutput, cost));
    _outputLength += text.length;
    if (_terminalViewReady && _outputTimer == null) _writeWaitingOutput();
  }

  /// Writes waiting output for one slice of time, and leaves the rest to a later turn of the event
  /// loop.
  void _writeWaitingOutput() {
    _outputTimer = null;
    final clock = _stopwatch()..start();
    var done = 0;
    while (_output.isNotEmpty) {
      final answersWait = _inputBuffer.length >= _kMaxWaitingInput;
      if (answersWait || clock.elapsed >= _kOutputSlice) {
        _outputTimer = Timer(answersWait ? _kOutputSlice : Duration.zero,
            _writeWaitingOutput);
        break;
      }
      final chunk = _output.first;
      if (chunk.endsStream) {
        terminal.resetOutputParser();
      } else {
        _writeTerminalPiece(chunk);
        if (chunk.written < chunk.text.length) continue;
      }
      _output.removeFirst();
      _outputLength -= chunk.text.length;
      done += chunk.cost;
    }
    _outputDone(done);
  }

  void _writeTerminalPiece(_TerminalOutputChunk chunk) {
    final text = chunk.text;
    final start = chunk.written;
    var end = start + _kOutputPieceChars;
    if (end >= text.length) {
      end = text.length;
    } else if (text.codeUnitAt(end - 1) & 0xFC00 == 0xD800) {
      end++; // Both halves of a character belong to one piece.
    }
    chunk.written = end;

    final previous = _suppressTerminalOutput;
    _suppressTerminalOutput = previous ||
        chunk.suppressTerminalOutput ||
        !_terminalOpened ||
        !identical(_openGeneration, chunk.openGeneration);
    try {
      terminal.write(text.substring(start, end));
    } catch (e) {
      debugPrint('[TerminalModel] Failed to write terminal output: $e');
    } finally {
      _suppressTerminalOutput = previous;
    }
  }

  /// Mark terminal view as ready and flush buffered output.
  void _scheduleMarkViewReady() {
    if (!_isCurrent || _terminalViewReady || _markViewReadyScheduled) return;
    _markViewReadyScheduled = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _markViewReadyScheduled = false;
      if (!_isCurrent || _terminalViewReady) return;
      if (terminal.viewWidth > 0 && terminal.viewHeight > 0) {
        _markViewReady();
      }
    });
    WidgetsBinding.instance.ensureVisualUpdate();
  }

  void _markViewReady() {
    if (_terminalViewReady) return;
    _terminalViewReady = true;
    _writeWaitingOutput();
  }

  void _handleTerminalClosed(Map<String, dynamic> evt) {
    _openGeneration = null;
    _terminalOpened = false;
    _retireTerminalInput();
    _retireTerminalOutput();
    final int exitCode = evt['exit_code'] ?? 0;
    _writeToTerminal('\r\nTerminal closed with exit code: $exitCode\r\n');
    notifyListeners();
  }

  void _handleTerminalError(Map<String, dynamic> evt) {
    final String message = evt['message'] ?? 'Unknown error';
    _writeToTerminal('\r\nTerminal error: $message\r\n');
  }

  /// Ends the current output stream. What has arrived of it is still shown.
  void _retireTerminalOutput() {
    _writeToTerminal(_outputDecoder.finish(), suppressTerminalOutput: true);
    if (_isCurrent && _output.isNotEmpty) {
      _output.add(_TerminalOutputChunk.endOfStream());
    } else {
      _dropWaitingOutput();
      terminal.resetOutputParser();
    }
    _suppressNextTerminalDataOutput = false;
  }

  void _dropWaitingOutput() {
    _outputTimer?.cancel();
    _outputTimer = null;
    while (_output.isNotEmpty) {
      _outputDone(_output.removeFirst().cost);
    }
    _outputLength = 0;
  }

  @override
  void dispose() {
    if (_disposed) return;
    _disposed = true;
    _openGeneration = null;
    _terminalOpened = false;
    _retireTerminalOutput();
    _retireTerminalInput();
    _markViewReadyScheduled = false;
    terminalController.clearSelection();
    terminalController.dispose();
    // Terminal cleanup is handled server-side when service closes
    super.dispose();
  }
}

class _TerminalOutputChunk {
  final String text;
  final Object? openGeneration;
  final bool suppressTerminalOutput;
  final int cost;
  final bool endsStream;
  int written = 0;

  _TerminalOutputChunk(
    this.text,
    this.openGeneration,
    this.suppressTerminalOutput,
    this.cost,
  ) : endsStream = false;

  /// What is unfinished in the output before this does not concern the output after it.
  _TerminalOutputChunk.endOfStream()
      : text = '',
        openGeneration = null,
        suppressTerminalOutput = true,
        cost = 0,
        endsStream = true;
}
