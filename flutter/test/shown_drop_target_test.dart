import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_hbb/desktop/widgets/shown_drop_target.dart';
import 'package:flutter_test/flutter_test.dart';

/// A page of a tab as the file window has them: kept alive while another one is shown.
class _Page extends StatefulWidget {
  const _Page(this.number, this.dropped);
  final int number;
  final List<int> dropped;
  @override
  State<_Page> createState() => _PageState();
}

class _PageState extends State<_Page> with AutomaticKeepAliveClientMixin {
  @override
  bool get wantKeepAlive => true;

  @override
  Widget build(BuildContext context) {
    super.build(context);
    return ShownDropTarget(
        onDragDone: (_) => widget.dropped.add(widget.number),
        onDragEntered: (_) {},
        onDragExited: (_) {},
        child: const SizedBox.expand());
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
}
