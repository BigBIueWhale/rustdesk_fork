import 'package:flutter/widgets.dart' show Orientation;
import 'package:flutter_hbb/mobile/widgets/orientation_follower.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  testWidgets('a refused update is asked for again until the picture fits', (tester) async {
    var refusals = 2, asked = 0, fitted = 0;
    final follower = OrientationFollower(
        fit: () async => ++asked > refusals, isWanted: () => true, onFitted: () => fitted++);
    follower.follow(Orientation.landscape);
    follower.follow(Orientation.landscape);
    await tester.pump(OrientationFollower.pause);
    expect((asked, fitted), (1, 0));
    await tester.pump(OrientationFollower.pause);
    await tester.pump(OrientationFollower.pause);
    expect((asked, fitted), (3, 1));
    follower.follow(Orientation.landscape);
    await tester.pump(OrientationFollower.pause * 3);
    expect(asked, 3, reason: 'it fits already');
    refusals = 0;
    follower.follow(Orientation.portrait);
    await tester.pump(OrientationFollower.pause);
    expect((asked, fitted), (4, 2));
    follower.dispose();
  });

  testWidgets('a page that is closed or belongs to another session asks no more', (tester) async {
    var isWanted = true, asked = 0;
    final follower = OrientationFollower(
        fit: () async { asked++; return false; }, isWanted: () => isWanted);
    follower.follow(Orientation.landscape);
    await tester.pump(OrientationFollower.pause);
    isWanted = false;
    await tester.pump(OrientationFollower.pause * 5);
    expect(asked, 1);
    isWanted = true;
    follower.follow(Orientation.landscape);
    await tester.pump(OrientationFollower.pause);
    follower.dispose();
    await tester.pump(OrientationFollower.pause * 5);
    expect(asked, 2);
  });
}
