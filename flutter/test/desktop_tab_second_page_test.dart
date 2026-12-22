import 'package:flutter/material.dart';
import 'package:flutter_hbb/desktop/widgets/tabbar_widget.dart';
import 'package:flutter_hbb/models/state_model.dart';
import 'package:flutter_test/flutter_test.dart';

final _events = <String>[];

class _Page extends StatefulWidget {
  final String id;
  _Page(this.id) : super(key: ValueKey(id));

  @override
  State<_Page> createState() => _PageState();
}

class _PageState extends State<_Page> with AutomaticKeepAliveClientMixin {
  @override
  bool get wantKeepAlive => true;

  @override
  void initState() {
    super.initState();
    _events.add('open ${widget.id}');
  }

  @override
  void dispose() {
    _events.add('close ${widget.id}');
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    super.build(context);
    return Center(child: Text(widget.id));
  }
}

TabInfo _tab(String id) => TabInfo(key: id, label: id, page: _Page(id));

void main() {
  testWidgets('every tab opens its page once', (tester) async {
    _events.clear();
    stateGlobal.showTabBar.value = false;
    final controller =
        DesktopTabController(tabType: DesktopTabType.remoteScreen);
    controller.add(_tab('first'));
    await tester.pumpWidget(MaterialApp(
        home: Scaffold(body: DesktopTab(controller: controller))));
    await tester.pump();
    for (final id in ['second', 'third']) {
      controller.add(_tab(id));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 100));
      await tester.pump(const Duration(seconds: 1));
      expect(find.text(id), findsOneWidget);
    }
    controller.jumpTo(0);
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));
    expect(find.text('first'), findsOneWidget);
    expect(_events, ['open first', 'open second', 'open third']);
  });
}
