import 'package:flutter/gestures.dart';

/// Knows when this window last got an event of the pointer.
///
/// When a dialog over a picture closes, the pointer is in the picture without having moved, and Flutter reports that
/// with the time of the last movement. The click that has closed the dialog is newer. By the times alone it looks as
/// if the user had clicked somewhere else since.
class PointerClock {
  Duration _last = Duration.zero;

  void start() => GestureBinding.instance.pointerRouter.addGlobalRoute(_note);

  void stop() => GestureBinding.instance.pointerRouter.removeGlobalRoute(_note);

  void _note(PointerEvent event) => _last = event.timeStamp;

  /// Since when the pointer is where [event] reports it.
  Duration timeOf(PointerEnterEvent event) =>
      event.timeStamp > _last ? event.timeStamp : _last;
}
