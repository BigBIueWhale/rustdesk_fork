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
  bool _observedRunning = false;
  AndroidStartAttempt? _start;
  bool _stopping = false;

  bool get observedRunning => _observedRunning;

  bool get commandInFlight => _start != null || _stopping;

  bool observeRunning(bool running) {
    if (_observedRunning == running) {
      return false;
    }
    _observedRunning = running;
    return true;
  }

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
