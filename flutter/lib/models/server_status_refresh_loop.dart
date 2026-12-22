import 'dart:async';

import 'package:flutter/widgets.dart';

/// Whether somebody can see this window or, on a phone, this app. Before the first message about that,
/// yes.
bool get canBeSeen =>
    WidgetsBinding.instance.lifecycleState != AppLifecycleState.hidden &&
    WidgetsBinding.instance.lifecycleState != AppLifecycleState.paused;

/// For a loop that is needed only while [canBeSeen]. Whoever closes the loop disposes this too.
AppLifecycleListener wakeWhenVisible(ServerStatusRefreshLoop loop) =>
    AppLifecycleListener(onStateChange: (_) {
      if (canBeSeen) loop.wake();
    });

/// Owns one controlled-side status refresh schedule.
///
/// A refresh turn is never overlapped by a timer tick: the next one-shot timer
/// is armed only after the complete current turn has settled. [close] cancels a
/// pending timer and waits for an in-flight turn before retirement completes.
///
/// It rests while [isNeeded] says that nobody sees what it refreshes. Whatever
/// changes that answer calls [wake], and the next turn begins at once. If the
/// system does not say that a window is shown again, its turn of each minute
/// keeps it from showing something old for good.
class ServerStatusRefreshLoop {
  ServerStatusRefreshLoop({
    required Duration interval,
    required Future<void> Function() refresh,
    required void Function(Object error, StackTrace stackTrace) onError,
    bool Function()? isNeeded,
  })  : _interval = interval,
        _refresh = refresh,
        _onError = onError,
        _isNeeded = isNeeded;

  final Duration _interval;
  final Future<void> Function() _refresh;
  final void Function(Object error, StackTrace stackTrace) _onError;
  final bool Function()? _isNeeded;

  static const _rest = Duration(minutes: 1);

  /// The timer that is set is that of the rest.
  bool _rests = false;
  Timer? _timer;
  Future<void>? _activeTurn;
  bool _started = false;
  bool _closed = false;

  void start({Future<bool> Function()? initialReady}) {
    if (_started) {
      throw StateError('server status refresh loop is already started');
    }
    if (_closed) {
      throw StateError('server status refresh loop is closed');
    }
    _started = true;
    _arm(Duration.zero, initialReady);
  }

  void wake() {
    if (_rests) {
      _timer?.cancel();
      _timer = null;
      _arm(Duration.zero, null);
    }
  }

  Future<void> close() async {
    _closed = true;
    _timer?.cancel();
    _timer = null;
    final activeTurn = _activeTurn;
    if (activeTurn != null) {
      await activeTurn;
    }
  }

  void _arm(Duration delay, Future<bool> Function()? initialReady) {
    if (_closed) return;
    if (_timer != null || _activeTurn != null) {
      throw StateError('server status refresh loop already owns scheduled work');
    }
    _rests = false;
    _timer = Timer(delay, () {
      _timer = null;
      _rests = false;
      _beginTurn(initialReady);
    });
  }

  void _beginTurn(Future<bool> Function()? initialReady) {
    final turn = Future<void>.microtask(() => _runTurn(initialReady));
    _activeTurn = turn;
    unawaited(turn.whenComplete(() {
      if (identical(_activeTurn, turn)) {
        _activeTurn = null;
      }
      if (_closed) return;
      final rests = !(_isNeeded?.call() ?? true);
      _arm(rests ? _rest : _interval, null);
      _rests = rests;
    }));
  }

  Future<void> _runTurn(Future<bool> Function()? initialReady) async {
    if (_closed) return;
    try {
      final ready = initialReady == null || await initialReady();
      if (!_closed && ready) {
        await _refresh();
      }
    } catch (error, stackTrace) {
      _onError(error, stackTrace);
    }
  }
}
