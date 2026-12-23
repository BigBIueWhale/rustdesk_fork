import 'package:desktop_drop/desktop_drop.dart';
import 'package:flutter/material.dart';

/// Whether what [context] builds is on the page of the tab that is shown.
///
/// A page that is scrolled away is kept alive with a transform of zero. It keeps the keyboard focus if it had it.
bool isOnShownPage(BuildContext context) {
  final box = context.findRenderObject();
  return box != null && box.getTransformTo(null).determinant() != 0;
}

/// A [DropTarget] on the page of a tab, which takes a drop only while the page is shown.
///
/// Every [DropTarget] of a window hears every drop. With its transform of zero, a page that is scrolled away finds any
/// position inside of itself, so each open tab would take the drop: dropped files would go to every computer that has a
/// tab.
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

  @override
  Widget build(BuildContext context) {
    return DropTarget(
        onDragDone: (detail) {
          if (isOnShownPage(context)) onDragDone(detail);
        },
        onDragEntered: (detail) {
          if (isOnShownPage(context)) onDragEntered(detail);
        },
        onDragExited: onDragExited,
        child: child);
  }
}
