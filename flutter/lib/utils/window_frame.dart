import 'dart:math';
import 'dart:ui';

/// Shrinks [frame] to the screens it lies on, and moves it onto them if it had to shrink.
///
/// A window that spreads over several screens keeps its size as long as they hold it. One that
/// fits is returned unchanged, also if the user has pushed a part of it over an edge.
Rect fitWindowToScreens(Rect frame, Iterable<Rect> screens) {
  Rect? area;
  for (final screen in screens) {
    final shared = frame.intersect(screen);
    if (shared.width >= 10 && shared.height >= 10) {
      area = area?.expandToInclude(screen) ?? screen;
    }
  }
  if (area == null ||
      frame.width <= area.width && frame.height <= area.height) {
    return frame;
  }
  final width = min(frame.width, area.width);
  final height = min(frame.height, area.height);
  return Rect.fromLTWH(
      frame.left.clamp(area.left, area.right - width).toDouble(),
      frame.top.clamp(area.top, area.bottom - height).toDouble(),
      width,
      height);
}
