import 'dart:async';

import 'package:flutter/widgets.dart' show Orientation;

/// Fits the remote picture to a phone that is turned.
///
/// Turning can begin a new round of the presentation at the same moment, and the
/// canvas refuses an update that belongs to the round before. Nothing else would
/// ask again, so this does until the picture fits.
class OrientationFollower {
  OrientationFollower({required this.fit, required this.isWanted, this.onFitted});

  /// The layout needs a moment until the canvas can read its new size.
  static const pause = Duration(milliseconds: 200);

  /// Returns whether the canvas has taken the size that it has now.
  final Future<bool> Function() fit;
  final bool Function() isWanted;
  final void Function()? onFitted;

  Orientation? _fitted;
  Orientation? _wanted;
  Timer? _timer;

  /// Call this with each build.
  void follow(Orientation orientation) {
    if (orientation == _wanted && (_timer != null || orientation == _fitted)) {
      return;
    }
    _wanted = orientation;
    _fitSoon();
  }

  void _fitSoon() {
    _timer?.cancel();
    _timer = Timer(pause, () async {
      final orientation = _wanted;
      if (!isWanted()) {
        _timer = null;
        return;
      }
      final isDone = await fit();
      if (orientation != _wanted) return;
      if (isDone) {
        _timer = null;
        _fitted = orientation;
        if (isWanted()) onFitted?.call();
      } else {
        _fitSoon();
      }
    });
  }

  void dispose() {
    _timer?.cancel();
    _wanted = null;
  }
}
