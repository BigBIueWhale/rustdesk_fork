import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_hbb/desktop/widgets/viewer_file_card.dart';
import 'package:flutter_hbb/models/platform_model.dart';

/// Flutter copies by itself, for example a selected part of the chat or of a terminal. The viewer in a single file leaves
/// nothing on the computer, so there every copy goes through our own code. It marks the text for no history and no cloud,
/// and the text is removed when the viewer closes. In the installed program, nothing changes.
class CopyingMessenger implements BinaryMessenger {
  CopyingMessenger(this._inner,
      {bool Function()? isViewerFile, Future<void> Function(String text)? copy})
      : _isViewerFile = isViewerFile ?? (() => viewerFileState().isNotEmpty),
        _copy = copy ?? ((text) => bind.mainCopySecret(text: text));

  final BinaryMessenger _inner;
  final bool Function() _isViewerFile;
  final Future<void> Function(String text) _copy;

  static const _codec = JSONMethodCodec();

  @override
  Future<ByteData?>? send(String channel, ByteData? message) {
    if (channel == SystemChannels.platform.name && message != null) {
      final call = _codec.decodeMethodCall(message);
      final arguments = call.arguments;
      if (call.method == 'Clipboard.setData' && arguments is Map && _isViewerFile()) {
        return _answer(arguments['text'] as String? ?? '');
      }
    }
    return _inner.send(channel, message);
  }

  Future<ByteData?> _answer(String text) async {
    try {
      await _copy(text);
      return _codec.encodeSuccessEnvelope(null);
    } catch (err) {
      return _codec.encodeErrorEnvelope(code: 'copy', message: '$err');
    }
  }

  @override
  void setMessageHandler(String channel, MessageHandler? handler) =>
      _inner.setMessageHandler(channel, handler);

  @override
  // ignore: deprecated_member_use
  Future<void> handlePlatformMessage(String channel, ByteData? data,
          PlatformMessageResponseCallback? callback) =>
      // ignore: deprecated_member_use
      _inner.handlePlatformMessage(channel, data, callback);
}

class CopyingBinding extends WidgetsFlutterBinding {
  @override
  BinaryMessenger createBinaryMessenger() =>
      CopyingMessenger(super.createBinaryMessenger());

  /// In place of `WidgetsFlutterBinding.ensureInitialized`, once in each window.
  static void ensureInitialized() => CopyingBinding();
}
