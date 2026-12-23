import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_hbb/desktop/widgets/list_search_action_listener.dart';
import 'package:flutter_hbb/desktop/widgets/shown_drop_target.dart';
import 'package:flutter_test/flutter_test.dart';

/// A page of a tab as the file window has them: kept alive while another one is shown.
class _Page extends StatefulWidget {
  const _Page(this.number, this.dropped, {this.node, this.selected});
  final int number;
  final List<int> dropped;
  final FocusNode? node;
  final List<int>? selected;
  @override
  State<_Page> createState() => _PageState();
}

class _PageState extends State<_Page> with AutomaticKeepAliveClientMixin {
  @override
  bool get wantKeepAlive => true;

  @override
  Widget build(BuildContext context) {
    super.build(context);
    final node = widget.node;
    return ShownDropTarget(
        onDragDone: (_) => widget.dropped.add(widget.number),
        onDragEntered: (_) {},
        onDragExited: (_) {},
        child: node == null
            ? const SizedBox.expand()
            : ListSearchActionListener(
                node: node,
                buffer: TimeoutStringBuffer(),
                onNext: (_) {},
                onSearch: (_) {},
                onSelectAll: () => widget.selected!.add(widget.number),
                child: const SizedBox.expand()));
  }
}

void main() {
  testWidgets('a drop goes to the shown tab only', (tester) async {
    final dropped = <int>[];
    final pages = PageController();
    await tester.pumpWidget(MaterialApp(home: PageView(controller: pages, children: [_Page(0, dropped), _Page(1, dropped)])));

    Future<void> drop() async {
      for (final call in const [
        MethodCall('entered', [100.0, 100.0]),
        MethodCall('performOperation', ['/a/file']),
      ]) {
        await tester.binding.defaultBinaryMessenger
            .handlePlatformMessage('desktop_drop', const StandardMethodCodec().encodeMethodCall(call), (_) {});
      }
    }

    // Both pages have been shown once, so both are alive.
    pages.jumpToPage(1);
    await tester.pumpAndSettle();
    await drop();
    expect(dropped, [1]);

    pages.jumpToPage(0);
    await tester.pumpAndSettle();
    await drop();
    expect(dropped, [1, 0]);
  });

  testWidgets('the keys go to the list of the shown tab only', (tester) async {
    final selected = <int>[];
    final nodes = [FocusNode(), FocusNode()];
    final pages = PageController();
    await tester.pumpWidget(MaterialApp(
        home: PageView(controller: pages, children: [
      for (var i = 0; i < 2; i++) _Page(i, [], node: nodes[i], selected: selected)
    ])));

    Future<void> selectAll() async {
      await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyA);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    }

    // The first tab has the keyboard and keeps it when the second one is shown.
    nodes[0].requestFocus();
    await tester.pump();
    await selectAll();
    expect(selected, [0]);
    pages.jumpToPage(1);
    await tester.pumpAndSettle();
    await selectAll();
    expect(selected, [0]);

    nodes[1].requestFocus();
    await tester.pump();
    await selectAll();
    expect(selected, [0, 1]);
  });
}
