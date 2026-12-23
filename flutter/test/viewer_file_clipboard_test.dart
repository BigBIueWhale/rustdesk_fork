import 'package:flutter/services.dart';
import 'package:flutter_hbb/common/viewer_file_clipboard.dart';
import 'package:flutter_test/flutter_test.dart';

class _Inner implements BinaryMessenger {
  final sent = <String>[];

  @override
  Future<ByteData?>? send(String channel, ByteData? message) {
    sent.add(channel == SystemChannels.platform.name
        ? const JSONMethodCodec().decodeMethodCall(message).method
        : channel);
    return Future.value(const JSONMethodCodec().encodeSuccessEnvelope(null));
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void main() {
  late _Inner inner;
  late List<String> copied;
  MethodChannel platform({required bool isViewerFile, bool refuse = false}) {
    inner = _Inner();
    copied = [];
    return MethodChannel(
        SystemChannels.platform.name,
        const JSONMethodCodec(),
        CopyingMessenger(inner, isViewerFile: () => isViewerFile, copy: (text) async {
          if (refuse) throw StateError('no clipboard');
          copied.add(text);
        }));
  }

  test('every copy in the viewer file goes through our own code', () async {
    final channel = platform(isViewerFile: true);
    await channel.invokeMethod<void>('Clipboard.setData', {'text': 'from the terminal'});
    await channel.invokeMethod<void>('Clipboard.getData', 'text/plain');
    await channel.invokeMethod<void>('HapticFeedback.vibrate');
    expect(copied, ['from the terminal']);
    expect(inner.sent, ['Clipboard.getData', 'HapticFeedback.vibrate']);
  });

  test('the installed program copies as before', () async {
    await platform(isViewerFile: false).invokeMethod<void>('Clipboard.setData', {'text': 'text'});
    expect(copied, isEmpty);
    expect(inner.sent, ['Clipboard.setData']);
  });

  test('a copy that fails says so', () async {
    final channel = platform(isViewerFile: true, refuse: true);
    await expectLater(channel.invokeMethod<void>('Clipboard.setData', {'text': 'text'}),
        throwsA(isA<PlatformException>()));
    expect(inner.sent, isEmpty);
  });
}
