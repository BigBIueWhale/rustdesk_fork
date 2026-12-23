import 'dart:typed_data';

/// One decoded picture in memory that Dart does not own.
class TakenRgba {
  TakenRgba(this.bytes, [this._release]);

  /// Nobody may read this after [release].
  final Uint8List bytes;
  void Function()? _release;

  /// Frees the picture now, and not when Dart cleans up.
  void release() {
    final release = _release;
    _release = null;
    release?.call();
  }
}
