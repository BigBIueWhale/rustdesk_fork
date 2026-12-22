import 'dart:async';

enum AndroidScreenSharingCommand {
  requestMediaProjection,
  stopMainService,
}

/// One attempt to start screen sharing. It waits for dialogs and system screens, and a Stop can come
/// in between, so it checks [isCancelled] after every wait.
class AndroidStartAttempt {
  bool _cancelled = false;

  bool get isCancelled => _cancelled;
}

class AndroidServiceUiState {
  static const _forceStop =
      'If that does not help, force stop RustDesk in the settings of Android. That also turns off Input Control.';

  bool _observedRunning = false;
  bool _failed = false;
  String _listener = '';
  AndroidStartAttempt? _start;
  bool _stopping = false;
  Completer<void>? _whenEnded;

  bool get observedRunning => _observedRunning;

  bool get commandInFlight => _start != null || _stopping;

  bool get portOpen => _listener == 'open';

  /// Whether nothing of the service is left. A listener can outlive its service.
  bool get ended =>
      !_observedRunning && (_listener.isEmpty || _listener == 'stopped');

  /// Whether a person has to act: the service failed, or Stop left something behind.
  bool get needsAttention =>
      !_observedRunning && !_stopping && (_failed || !ended);

  bool observeRunning(bool running) {
    if (_observedRunning == running) {
      return false;
    }
    _observedRunning = running;
    if (running) {
      _failed = false;
    }
    _completeWhenEnded();
    return true;
  }

  /// The service ended itself because it could not accept connections.
  bool observeFailure() {
    final changed = !_failed;
    _failed = true;
    return changed;
  }

  /// [state] comes from `android_listener_ui_state` in Rust.
  bool observeListener(String state) {
    if (_listener == state) {
      return false;
    }
    _listener = state;
    _completeWhenEnded();
    return true;
  }

  Future<void> get whenEnded =>
      ended ? Future.value() : (_whenEnded ??= Completer<void>()).future;

  void _completeWhenEnded() {
    if (ended) {
      _whenEnded?.complete();
      _whenEnded = null;
    }
  }

  /// The error of the system if Android refused to open the port.
  String get portError {
    const prefix = 'bind-failed:';
    return _observedRunning && _listener.startsWith(prefix)
        ? _listener.substring(prefix.length)
        : '';
  }

  /// What the page says about the port, with the cause while it is closed.
  String portStatus({required bool passwordSet}) {
    if (_stopping) {
      return 'The service is stopping.';
    }
    if (!_observedRunning) {
      if (portOpen) {
        return 'Stop did not finish: the port on :21118 is still open for connections. Stop the service again. $_forceStop';
      }
      if (_listener == 'closing') {
        return 'Stop did not finish: the port on :21118 is closed, but connections of the service are still ending. $_forceStop';
      }
      if (_listener == 'unreleased') {
        return 'Stop did not finish: the port on :21118 is closed and no connection is left, but the service cannot start again yet. Stop it again. $_forceStop';
      }
      if (!ended) {
        // The listener runs on without a port, for example because another app holds it.
        return 'Stop did not finish: the port on :21118 is closed now, but the stopped service can still open it. Stop the service again. $_forceStop';
      }
      if (_failed) {
        return 'The service ended because it could not accept connections. Start it again. $_forceStop';
      }
      return passwordSet
          ? 'The port on :21118 is closed: the service is not running. It opens while the service runs and a permanent password is set; stopping also closes it.'
          : _noPassword;
    }
    return switch (_listener.split(':').first) {
      'open' =>
        "The port on :21118 is open for connections (e.g. file transfer). Starting screen sharing also shares this device's screen.",
      'no-password' => _noPassword,
      'password-unreadable' =>
        'The port on :21118 is closed: the permanent password cannot be read. Set it again.',
      'port-in-use' =>
        'The port on :21118 is closed: another app uses it. It opens when that app gives it up.',
      'bind-failed' =>
        'The port on :21118 is closed: Android refused to open it. The service keeps trying.',
      'closing' =>
        'The port on :21118 is closed: earlier connections are still ending. It opens when they have ended.',
      'unreleased' =>
        'The port on :21118 is closed: the earlier service has not been released yet. If this lasts, stop the service and start it again.',
      _ => 'The port on :21118 is about to open.',
    };
  }

  static const _noPassword =
      'The port on :21118 is closed: no permanent password is set. It opens while the service runs and a permanent password is set.';

  AndroidScreenSharingCommand screenSharingCommand({
    required bool mediaProjectionReady,
  }) {
    // MainService intentionally survives without an active MediaProjection. Its
    // lifetime therefore cannot decide whether the next screen-sharing action
    // must request capture or stop an already-active capture.
    return mediaProjectionReady
        ? AndroidScreenSharingCommand.stopMainService
        : AndroidScreenSharingCommand.requestMediaProjection;
  }

  /// Runs [command] unless another start or a stop is in flight.
  Future<bool> runStart(
      Future<void> Function(AndroidStartAttempt attempt) command) async {
    if (commandInFlight) {
      return false;
    }
    final attempt = AndroidStartAttempt();
    _start = attempt;
    try {
      await command(attempt);
      return !attempt.isCancelled;
    } finally {
      if (identical(_start, attempt)) {
        _start = null;
      }
    }
  }

  /// Runs [command] unless another stop is in flight. A start that still waits is cancelled first.
  Future<bool> runStop(Future<void> Function() command) async {
    if (_stopping) {
      return false;
    }
    _start?._cancelled = true;
    _start = null;
    _stopping = true;
    try {
      await command();
      return true;
    } finally {
      _stopping = false;
    }
  }
}
