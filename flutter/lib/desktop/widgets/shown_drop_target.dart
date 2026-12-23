import 'package:desktop_drop/desktop_drop.dart';
import 'package:flutter/material.dart';

/// A [DropTarget] on the page of a tab, which takes a drop only while the page is shown.
///
/// Every [DropTarget] of a window hears every drop. A page that is scrolled away is kept alive with a transform of zero,
/// and [DropTarget] then finds any position inside of it, so each open tab would take the drop: dropped files would go to
/// every computer that has a tab.
class ShownDropTarget extends StatelessWidget {
  const ShownDropTarget({
    super.key,
    required this.onDragDone,
    required this.onDragEntered,
    required this.onDragExited,
    required this.child,
  });

  final OnDragDoneCallback onDragDone;
  final OnDragCallback<DropEventDetails> onDragEntered;
  final OnDragCallback<DropEventDetails> onDragExited;
  final Widget child;

  static bool _isShown(BuildContext context) {
    final box = context.findRenderObject();
    return box is RenderBox && box.getTransformTo(null).determinant() != 0;
  }

  @override
  Widget build(BuildContext context) {
    return DropTarget(
        onDragDone: (detail) {
          if (_isShown(context)) onDragDone(detail);
        },
        onDragEntered: (detail) {
          if (_isShown(context)) onDragEntered(detail);
        },
        onDragExited: onDragExited,
        child: child);
  }
}
