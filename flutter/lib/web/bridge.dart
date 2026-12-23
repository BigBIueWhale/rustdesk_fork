import 'dart:async';
import 'dart:js' as js;
import 'dart:convert';
import 'dart:typed_data';
import 'package:flutter/foundation.dart';
import 'package:uuid/uuid.dart';

import 'package:flutter_hbb/consts.dart';

enum PasswordMutationOutcome { Applied, Denied, Failed, Uncertain, Former }

enum PublicPortChange { Open, Taken, Refused, NoPassword, Saved, Denied, Failed }

enum WakeOutcome {
  Sent,
  NoCards,
  NoNetwork,
  PasswordNeeded,
  HelperNotReached,
  HelperTooOld,
  Failed
}

class WakeAnswer {
  const WakeAnswer({required this.outcome, required this.reason});

  final WakeOutcome outcome;
  final String reason;
}

enum RecordingSettingOutcome { Applied, Denied, Failed, Uncertain }

class RecordingSettingChange {
  const RecordingSettingChange({required this.outcome, this.enabled});
  final RecordingSettingOutcome outcome;
  final bool? enabled;
}

class SoundInput {
  const SoundInput({required this.id, required this.label});

  final String id;
  final String label;
}

class ProxyChoice {
  const ProxyChoice(
      {required this.address, required this.user, required this.hasPassword});

  final String address;
  final String user;
  final bool hasPassword;
}

class PeerCredentialStatus {
  const PeerCredentialStatus({
    required this.hasSavedPrs,
    required this.canForget,
  });

  final bool hasSavedPrs;
  final bool canForget;
}

final _privateConstructorUsedError = UnsupportedError(
    'It seems like you constructed your class using `MyClass._()`. This constructor is only meant to be used by freezed and you are not supposed to need it nor use it.\nPlease check the documentation here for more information: https://github.com/rrousselGit/freezed#adding-getters-and-methods-to-our-models');

mixin _$EventToUI {
  Object get field0 => throw _privateConstructorUsedError;
}

sealed class EventToUI {
  const factory EventToUI.event(
    String field0,
  ) = EventToUI_Event;
  const factory EventToUI.rgba(
    int field0,
    int field1,
  ) = EventToUI_Rgba;
  const factory EventToUI.texture(
    int field0,
  ) = EventToUI_Texture;
  const factory EventToUI.cursorPosition(
    int field0,
    int field1,
    int field2,
  ) = EventToUI_CursorPosition;
  const factory EventToUI.cursorData(
    String field0,
    int field1,
    int field2,
    int field3,
    int field4,
    int field5,
    Uint8List field6,
    int field7,
  ) = EventToUI_CursorData;
  const factory EventToUI.cursorId(
    String field0,
    int field1,
    int field2,
  ) = EventToUI_CursorId;
  const factory EventToUI.cursorUnavailable(
    String field0,
    int field1,
  ) = EventToUI_CursorUnavailable;
}

class EventToUI_Event implements EventToUI {
  const EventToUI_Event(final String field0) : this.field = field0;
  final String field;
  String get field0 => field;
}

class EventToUI_Rgba implements EventToUI {
  const EventToUI_Rgba(final int field0, final int field1)
      : f0 = field0,
        f1 = field1;
  final int f0;
  final int f1;
  int get field0 => f0;
  int get field1 => f1;
}

class EventToUI_Texture implements EventToUI {
  const EventToUI_Texture(final int field0) : f0 = field0;
  final int f0;
  int get field0 => f0;
}

class EventToUI_CursorPosition implements EventToUI {
  const EventToUI_CursorPosition(
      final int field0, final int field1, final int field2)
      : f0 = field0,
        f1 = field1,
        f2 = field2;
  final int f0;
  final int f1;
  final int f2;
  int get field0 => f0;
  int get field1 => f1;
  int get field2 => f2;
}

class EventToUI_CursorData implements EventToUI {
  const EventToUI_CursorData(
      final String field0,
      final int field1,
      final int field2,
      final int field3,
      final int field4,
      final int field5,
      final Uint8List field6,
      final int field7)
      : f0 = field0,
        f1 = field1,
        f2 = field2,
        f3 = field3,
        f4 = field4,
        f5 = field5,
        f6 = field6,
        f7 = field7;
  final String f0;
  final int f1;
  final int f2;
  final int f3;
  final int f4;
  final int f5;
  final Uint8List f6;
  final int f7;
  String get field0 => f0;
  int get field1 => f1;
  int get field2 => f2;
  int get field3 => f3;
  int get field4 => f4;
  int get field5 => f5;
  Uint8List get field6 => f6;
  int get field7 => f7;
}

class EventToUI_CursorId implements EventToUI {
  const EventToUI_CursorId(
      final String field0, final int field1, final int field2)
      : f0 = field0,
        f1 = field1,
        f2 = field2;
  final String f0;
  final int f1;
  final int f2;
  String get field0 => f0;
  int get field1 => f1;
  int get field2 => f2;
}

class EventToUI_CursorUnavailable implements EventToUI {
  const EventToUI_CursorUnavailable(final String field0, final int field1)
      : f0 = field0,
        f1 = field1;
  final String f0;
  final int f1;
  String get field0 => f0;
  int get field1 => f1;
}

class RustdeskImpl {
  UuidValue? _keyboardSession;
  UuidValue? _keyboardClient;
  String _keyboardRound = '';
  int _keyboardEpoch = 0;
  int _keyboardRetiredEpoch = 0;
  final _keyboardHeld = List<MapEntry<String, String>?>.filled(9, null);

  void _releaseWebKeyboard(int? slot) {
    for (var i = 0; i < _keyboardHeld.length; ++i) {
      if (slot != null && slot != i) continue;
      final release = _keyboardHeld[i];
      if (release != null) {
        js.context.callMethod('setByName', [release.key, release.value]);
        _keyboardHeld[i] = null;
      }
    }
  }

  void _sendWebKeyboard(UuidValue session, UuidValue client, String round,
      int epoch, int? slot, String operation, Map<String, dynamic> event) {
    if (_keyboardSession != session || _keyboardClient != client ||
        _keyboardRound != round || epoch <= _keyboardRetiredEpoch ||
        epoch < _keyboardEpoch) throw StateError('Web keyboard owner was retired');
    if (epoch != _keyboardEpoch) {
      _releaseWebKeyboard(null);
      _keyboardEpoch = epoch;
    }
    if (slot != null) {
      if (slot < 0 || slot >= 9) throw ArgumentError('Invalid modifier slot');
      if (event['down'] == 'true') {
        if (_keyboardHeld[slot] != null) return;
        final release = {...event}..remove('down')..remove('press')
          ..remove('alt')..remove('ctrl')..remove('shift')..remove('command');
        js.context.callMethod('setByName', [operation, jsonEncode(event)]);
        _keyboardHeld[slot] = MapEntry(operation, jsonEncode(release));
        return;
      } else if (event['press'] != 'true') {
        _releaseWebKeyboard(slot);
        return;
      }
    }
    js.context.callMethod('setByName', [operation, jsonEncode(event)]);
  }

  Future<void> _setByNameImmediately(List<dynamic> arguments) {
    js.context.callMethod('setByName', arguments);
    return Future<void>.value();
  }

  Future<void> stopGlobalEventStream({required String appType, dynamic hint}) {
    throw UnimplementedError("stopGlobalEventStream");
  }

  int peerGetSessionsCount(
      {required String id, required int connType, dynamic hint}) {
    return 0;
  }

  String sessionAddExistedSync(
      {required String id,
      required UuidValue sessionId,
      required UuidValue clientOwnerId,
      required Int32List displays,
      required bool isViewCamera,
      dynamic hint}) {
    return '';
  }

  String sessionAddExistedForMoveSync(
      {required String peerId,
      required UuidValue sessionId,
      required UuidValue clientOwnerId,
      required UuidValue sourceSessionId,
      required UuidValue sourceClientOwnerId,
      required Int32List displays,
      required bool isViewCamera,
      dynamic hint}) {
    return 'Desktop tab transfer is unavailable on web';
  }

  String sessionAddSync(
      {required UuidValue sessionId,
      required UuidValue clientOwnerId,
      required String id,
      required bool isFileTransfer,
      required bool isViewCamera,
      required bool isPortForward,
      required bool isRdp,
      required bool isTerminal,
      required String password,
      String? connToken,
      dynamic hint}) {
    final String result = js.context.callMethod('setByName', [
      'session_add_sync',
      jsonEncode({
        'id': id,
        'password': password,
        'isFileTransfer': isFileTransfer,
        'isViewCamera': isViewCamera,
        'isTerminal': isTerminal
      })
    ]);
    if (result.isEmpty) {
      _keyboardHeld.fillRange(0, 9, null);
      _keyboardSession = sessionId;
      _keyboardClient = clientOwnerId;
      _keyboardRound = const Uuid().v4();
      _keyboardEpoch = 0;
      _keyboardRetiredEpoch = 0;
    }
    return result;
  }

  Future<void> sessionAddMobile(
      {required UuidValue sessionId,
      required UuidValue clientOwnerId,
      required String id,
      required bool isFileTransfer,
      required bool isViewCamera,
      required bool isPortForward,
      required bool isRdp,
      required bool isTerminal,
      required String password,
      String? connToken,
      dynamic hint}) {
    return Future.error(
        UnsupportedError('Mobile session preparation is unavailable on web'));
  }

  Stream<EventToUI> sessionStart(
      {required UuidValue sessionId,
      required UuidValue clientOwnerId,
      required String id,
      dynamic hint}) {
    js.context.callMethod('setByName', [
      'session_start',
      jsonEncode({'id': id})
    ]);
    return Stream.empty();
  }

  Future<bool?> sessionGetRemember(
      {required UuidValue sessionId, dynamic hint}) {
    return Future(
        () => js.context.callMethod('getByName', ['remember']) == 'true');
  }

  Future<bool?> sessionGetToggleOption(
      {required UuidValue sessionId, required String arg, dynamic hint}) {
    return Future(
        () => sessionGetToggleOptionSync(sessionId: sessionId, arg: arg));
  }

  bool sessionGetToggleOptionSync(
      {required UuidValue sessionId, required String arg, dynamic hint}) {
    return 'true' == js.context.callMethod('getByName', ['option:toggle', arg]);
  }

  Future<String?> sessionGetOption(
      {required UuidValue sessionId, required String arg, dynamic hint}) {
    return Future(
        () => js.context.callMethod('getByName', ['option:session', arg]));
  }

  String? sessionGetOptionSync(
      {required UuidValue sessionId, required String arg, dynamic hint}) {
    return js.context.callMethod('getByName', ['option:session', arg]);
  }

  Future<void> sessionLogin(
      {required UuidValue sessionId,
      required String password,
      required bool remember,
      dynamic hint}) {
    return Future(() => js.context.callMethod('setByName', [
          'login',
          jsonEncode({'password': password, 'remember': remember})
        ]));
  }

  Future<void> sessionClose(
      {required UuidValue sessionId,
      required UuidValue clientOwnerId,
      dynamic hint}) async {
    if (_keyboardSession == sessionId && _keyboardClient == clientOwnerId) {
      _releaseWebKeyboard(null);
      _keyboardSession = null;
      _keyboardClient = null;
    }
    js.context.callMethod('setByName', ['session_close']);
  }

  Future<void> sessionRefresh(
      {required UuidValue sessionId,
      required UuidValue clientOwnerId,
      dynamic hint}) {
    return Future(() => js.context.callMethod('setByName', ['refresh']));
  }

  Future<void> sessionRecordScreen(
      {required UuidValue sessionId, required bool start, dynamic hint}) {
    throw UnimplementedError("sessionRecordScreen");
  }

  String sessionGetRecordingStatus({required UuidValue sessionId, dynamic hint}) {
    return 'stopped';
  }

  Future<void> sessionReconnect(
      {required UuidValue sessionId,
      required bool byClick,
      dynamic hint}) async {
    if (_keyboardSession == sessionId) {
      _releaseWebKeyboard(null);
      _keyboardRound = const Uuid().v4();
    }
    js.context.callMethod('setByName', ['reconnect']);
  }

  bool sessionSetConnectPassword(
      {required UuidValue sessionId,
      required int credentialPromptRound,
      required String password,
      required bool remember,
      dynamic hint}) {
    // The web backend has no round-bound credential-replacement operation. Keep the
    // shared UI interface closed rather than inventing an unowned JavaScript command.
    return false;
  }

  Future<bool> sessionGetAudioMuted(
      {required UuidValue sessionId, required UuidValue clientOwnerId, dynamic hint}) async {
    final value = js.context.callMethod('getByName', ['option:toggle', 'disable-audio']);
    if (value == 'true') return true;
    if (value == 'false') return false;
    throw StateError('Mute preference is unavailable');
  }

  Future<bool> sessionSetAudioMuted(
      {required UuidValue sessionId, required UuidValue clientOwnerId,
      required bool muted, dynamic hint}) async {
    final current = js.context.callMethod('getByName', ['option:toggle', 'disable-audio']);
    if (current != 'true' && current != 'false') {
      throw StateError('Mute preference is unavailable');
    }
    if ((current == 'true') != muted) {
      js.context.callMethod('setByName', ['option:toggle', 'disable-audio']);
    }
    final effective = js.context.callMethod('getByName', ['option:toggle', 'disable-audio']);
    if (effective != (muted ? 'true' : 'false')) {
      throw StateError('Mute preference was not confirmed');
    }
    return muted;
  }

  Future<void> sessionToggleOption(
      {required UuidValue sessionId, required String value, dynamic hint}) {
    return Future(
        () => js.context.callMethod('setByName', ['option:toggle', value]));
  }

  Future<void> sessionTogglePrivacyMode(
      {required UuidValue sessionId,
      required String implKey,
      required bool on,
      dynamic hint}) {
    return Future(() => js.context.callMethod('setByName', [
          'toggle_privacy_mode',
          jsonEncode({'impl_key': implKey, 'on': on})
        ]));
  }

  Future<int> sessionGetCustomScalePercent(
      {required UuidValue sessionId, dynamic hint}) async {
    final String? value = js.context.callMethod(
        'getByName', ['option:flutter:peer', kCustomScalePercentKey]);
    if (value == null || value.isEmpty) return 100;
    final percent = int.tryParse(value);
    if (percent == null || percent < kScaleCustomMinPercent ||
        percent > kScaleCustomMaxPercent) {
      throw StateError('Invalid custom scale');
    }
    return percent;
  }

  Future<int> sessionSetCustomScalePercent(
      {required UuidValue sessionId, required int percent, dynamic hint}) async {
    if (percent < kScaleCustomMinPercent || percent > kScaleCustomMaxPercent) {
      throw StateError('Invalid custom scale');
    }
    js.context.callMethod('setByName', [
      'option:flutter:peer',
      jsonEncode({'name': kCustomScalePercentKey, 'value': percent.toString()})
    ]);
    js.context.callMethod('setByName', [
      'option:session',
      jsonEncode({'name': 'view_style', 'value': kRemoteViewStyleCustom})
    ]);
    if (await sessionGetCustomScalePercent(sessionId: sessionId) != percent ||
        await sessionGetViewStyle(sessionId: sessionId) != kRemoteViewStyleCustom) {
      throw StateError('Custom scale was not applied');
    }
    return percent;
  }

  void _validateSavedCanvas(String value) {
    if (value.isEmpty) return;
    if (value.length > 1024) throw StateError('Saved canvas exceeds its size limit');
    final fields = jsonDecode(value);
    if (fields is! Map<String, dynamic> || fields.length != 6) {
      throw StateError('Invalid saved canvas');
    }
    for (final key in ['xCursor', 'yCursor', 'xCanvas', 'yCanvas', 'scale']) {
      final number = fields[key];
      if (number is! num || !number.isFinite || (key == 'scale' && number <= 0)) {
        throw StateError('Invalid saved canvas');
      }
    }
    final display = fields['currentDisplay'];
    if (display is! int || display < -1 || display > 2147483647) {
      throw StateError('Invalid saved canvas display');
    }
  }

  Future<String> sessionGetSavedCanvas(
      {required UuidValue sessionId, dynamic hint}) async {
    final String value = js.context.callMethod(
        'getByName', ['option:flutter:peer', 'canvas']) ?? '';
    _validateSavedCanvas(value);
    return value;
  }

  Future<String> sessionSetSavedCanvas(
      {required UuidValue sessionId, required String value, dynamic hint}) async {
    _validateSavedCanvas(value);
    js.context.callMethod('setByName', [
      'option:flutter:peer', jsonEncode({'name': 'canvas', 'value': value})
    ]);
    final effective = await sessionGetSavedCanvas(sessionId: sessionId);
    if (effective != value) throw StateError('Canvas state was not saved');
    return value;
  }

  int getNextTextureKey({dynamic hint}) {
    return 0;
  }

  String getLocalFlutterOption({required String k, dynamic hint}) {
    return js.context.callMethod('getByName', ['option:flutter:local', k]);
  }

  Future<void> setLocalFlutterOption(
      {required String k, required String v, dynamic hint}) {
    return Future(() => js.context.callMethod('setByName', [
          'option:flutter:local',
          jsonEncode({'name': k, 'value': v})
        ]));
  }

  String getLocalKbLayoutType({dynamic hint}) {
    return js.context.callMethod('getByName', ['option:local', 'kb_layout']);
  }

  Future<void> setLocalKbLayoutType(
      {required String kbLayoutType, dynamic hint}) {
    return Future(() => js.context.callMethod('setByName', [
          'option:local',
          jsonEncode({'name': 'kb_layout', 'value': kbLayoutType})
        ]));
  }

  Future<String?> sessionGetViewStyle(
      {required UuidValue sessionId, dynamic hint}) {
    return Future(() =>
        js.context.callMethod('getByName', ['option:session', 'view_style']));
  }

  Future<String> sessionSetViewStyle(
      {required UuidValue sessionId, required String value, dynamic hint}) async {
    if (!['original', 'adaptive', 'custom'].contains(value)) {
      throw StateError('Invalid view style');
    }
    js.context.callMethod('setByName', [
      'option:session',
      jsonEncode({'name': 'view_style', 'value': value})
    ]);
    final effective = await sessionGetViewStyle(sessionId: sessionId);
    if (effective != value) throw StateError('View style was not applied');
    return value;
  }

  Future<int?> sessionGetTrackpadSpeed(
      {required UuidValue sessionId, dynamic hint}) {
    throw UnimplementedError("sessionGetTrackpadSpeed");
  }

  Future<int> sessionSetTrackpadSpeed(
      {required UuidValue sessionId, required int value, dynamic hint}) {
    throw UnimplementedError("sessionSetTrackpadSpeed");
  }

  Future<String> sessionGetScrollStyle(
      {required UuidValue sessionId, dynamic hint}) async {
    final String? stored = js.context.callMethod('getByName', ['option:session', 'scroll_style']);
    final value = stored == null || stored.isEmpty ? kRemoteScrollStyleAuto : stored;
    if (![kRemoteScrollStyleAuto, kRemoteScrollStyleBar, kRemoteScrollStyleEdge].contains(value)) {
      throw StateError('Invalid scroll style');
    }
    return value;
  }

  Future<String> sessionSetScrollStyle(
      {required UuidValue sessionId, required String value, dynamic hint}) async {
    if (![kRemoteScrollStyleAuto, kRemoteScrollStyleBar, kRemoteScrollStyleEdge].contains(value)) {
      throw StateError('Invalid scroll style');
    }
    js.context.callMethod('setByName', [
          'option:session',
          jsonEncode({'name': 'scroll_style', 'value': value})
        ]);
    if (await sessionGetScrollStyle(sessionId: sessionId) != value) {
      throw StateError('Scroll style was not applied');
    }
    return value;
  }

  Future<String?> sessionGetImageQuality(
      {required UuidValue sessionId, dynamic hint}) {
    return Future(() => js.context.callMethod('getByName', ['image_quality']));
  }

  Future<String> sessionSetImageQualityPreset(
      {required UuidValue sessionId, required String value, dynamic hint}) async {
    if (!['low', 'balanced', 'best'].contains(value)) {
      throw StateError('Invalid image quality preset');
    }
    js.context.callMethod('setByName', ['image_quality', value]);
    final effective = await sessionGetImageQuality(sessionId: sessionId);
    if (effective != value) throw StateError('Image quality preset was not applied');
    return value;
  }

  Future<String?> sessionGetKeyboardMode(
      {required UuidValue sessionId, dynamic hint}) {
    final mode =
        js.context.callMethod('getByName', ['option:session', 'keyboard_mode']);
    return Future(() => mode == '' ? null : mode);
  }

  Future<String> sessionSetKeyboardMode(
      {required UuidValue sessionId, required String value, dynamic hint}) async {
    js.context.callMethod('setByName', [
      'option:session',
      jsonEncode({'name': 'keyboard_mode', 'value': value})
    ]);
    final effective = await sessionGetKeyboardMode(sessionId: sessionId);
    if (effective != value) throw StateError('Keyboard mode was not applied');
    return value;
  }

  Future<bool> sessionGetReverseMouseWheel(
      {required UuidValue sessionId, required UuidValue clientOwnerId, dynamic hint}) async {
    final String? stored = js.context
        .callMethod('getByName', ['option:session', 'reverse_mouse_wheel']);
    final value = stored == null || stored.isEmpty
        ? mainGetUserDefaultOption(key: kKeyReverseMouseWheel) : stored;
    if (value == 'Y') return true;
    if (value == 'N' || value.isEmpty) return false;
    throw StateError('Invalid reverse mouse wheel preference');
  }

  Future<bool> sessionSetReverseMouseWheel(
      {required UuidValue sessionId, required UuidValue clientOwnerId,
      required bool value, dynamic hint}) async {
    js.context.callMethod('setByName', [
          'option:session',
          jsonEncode({'name': 'reverse_mouse_wheel', 'value': value ? 'Y' : 'N'})
        ]);
    if (await sessionGetReverseMouseWheel(
        sessionId: sessionId, clientOwnerId: clientOwnerId) != value) {
      throw StateError('Reverse mouse wheel was not applied');
    }
    return value;
  }

  String? sessionGetDisplaysAsIndividualWindows(
      {required UuidValue sessionId, dynamic hint}) {
    return js.context.callMethod(
        'getByName', ['option:session', 'displays_as_individual_windows']);
  }

  Future<void> sessionSetDisplaysAsIndividualWindows(
      {required UuidValue sessionId, required String value, dynamic hint}) {
    return Future.value();
  }

  String? sessionGetUseAllMyDisplaysForTheRemoteSession(
      {required UuidValue sessionId, dynamic hint}) {
    return '';
  }

  Future<void> sessionSetUseAllMyDisplaysForTheRemoteSession(
      {required UuidValue sessionId, required String value, dynamic hint}) {
    return Future.value();
  }

  Future<Int32List?> sessionGetCustomImageQuality(
      {required UuidValue sessionId, dynamic hint}) {
    try {
      return Future(() => Int32List.fromList([
            int.parse(js.context.callMethod(
                'getByName', ['option:session', 'custom_image_quality']))
          ]));
    } catch (e) {
      return Future.value(null);
    }
  }

  bool sessionIsKeyboardModeSupported(
      {required UuidValue sessionId, required String mode, dynamic hint}) {
    if (mainGetInputSource(hint: hint) == 'Input source 1') {
      return [kKeyMapMode, kKeyTranslateMode].contains(mode);
    } else {
      return [kKeyLegacyMode, kKeyMapMode].contains(mode);
    }
  }

  bool sessionIsMultiUiSession({required UuidValue sessionId, dynamic hint}) {
    return false;
  }

  Future<int> sessionSetCustomImageQuality(
      {required UuidValue sessionId, required int value, dynamic hint}) async {
    await Future(() => js.context.callMethod('setByName', [
          'custom_image_quality',
          value,
        ]));
    final effective = await sessionGetCustomImageQuality(sessionId: sessionId);
    if (effective == null || effective.isEmpty || effective.first != value) {
      throw StateError('Custom image quality was not applied');
    }
    return effective.first;
  }

  Future<int> sessionSetCustomFps(
      {required UuidValue sessionId, required int fps, dynamic hint}) async {
    await Future(
        () => js.context.callMethod('setByName', ['custom-fps', fps]));
    final effective = int.tryParse(
        await sessionGetOption(sessionId: sessionId, arg: 'custom-fps') ?? '');
    if (effective != fps) throw StateError('Custom FPS was not applied');
    return fps;
  }

  Future<void> sessionLockScreen({required UuidValue sessionId, dynamic hint}) {
    return Future(() => js.context.callMethod('setByName', ['lock_screen']));
  }

  Future<void> sessionCtrlAltDel({required UuidValue sessionId, dynamic hint}) {
    return Future(() => js.context.callMethod('setByName', ['ctrl_alt_del']));
  }

  Future<void> sessionSwitchDisplay(
      {required UuidValue sessionId,
      required UuidValue clientOwnerId,
      required Int32List value,
      dynamic hint}) {
    return Future(() => js.context.callMethod('setByName', [
          'switch_display',
          jsonEncode({
            'sessionId': sessionId.toString(),
            'clientOwnerId': clientOwnerId.toString(),
            'value': value
          })
        ]));
  }

  void sessionHandleFlutterKeyEvent(
      {required UuidValue sessionId,
      required UuidValue clientOwnerId,
      required int inputEpoch,
      required String inputRound,
      required int inputSequence,
      int? modifierSlot,
      required String character,
      required int usbHid,
      required int lockModes,
      required bool downOrUp,
      dynamic hint}) {
    _sendWebKeyboard(sessionId, clientOwnerId, inputRound, inputEpoch,
        modifierSlot, 'flutter_key_event', {
            'name': character,
            'usb_hid': usbHid,
            'lock_modes': lockModes,
            if (downOrUp) 'down': 'true',
          });
  }

  void sessionHandleFlutterRawKeyEvent(
      {required UuidValue sessionId,
      required UuidValue clientOwnerId,
      required int inputEpoch,
      required String inputRound,
      required int inputSequence,
      int? modifierSlot,
      required String name,
      required int platformCode,
      required int positionCode,
      required int lockModes,
      required bool downOrUp,
      dynamic hint}) {
    throw UnimplementedError("sessionHandleFlutterRawKeyEvent");
  }

  void sessionEnterOrLeave(
      {required UuidValue sessionId, required bool enter, dynamic hint}) {
    js.context.callMethod('setByName', ['enter_or_leave', enter]);
  }

  void sessionPointerInPicture(
      {required UuidValue sessionId,
      required int timeUs,
      required bool isDrag,
      dynamic hint}) {}

  void sessionAskForPhoneClip({required UuidValue sessionId, dynamic hint}) {}

  void sessionSetPicturesSeen(
      {required UuidValue sessionId, required bool seen, dynamic hint}) {}

  void sessionInputKey(
      {required UuidValue sessionId,
      required UuidValue clientOwnerId,
      required int inputEpoch,
      required String inputRound,
      required int inputSequence,
      int? modifierSlot,
      required String name,
      required bool down,
      required bool press,
      required bool alt,
      required bool ctrl,
      required bool shift,
      required bool command,
      dynamic hint}) {
    _sendWebKeyboard(sessionId, clientOwnerId, inputRound, inputEpoch,
        modifierSlot, 'input_key', {
            'name': name,
            if (down) 'down': 'true',
            if (press) 'press': 'true',
            if (alt) 'alt': 'true',
            if (ctrl) 'ctrl': 'true',
            if (shift) 'shift': 'true',
            if (command) 'command': 'true'
          });
  }

  Future<String> sessionKeyboardInputRound({required UuidValue sessionId,
      required UuidValue clientOwnerId, dynamic hint}) async {
    if (_keyboardSession != sessionId || _keyboardClient != clientOwnerId) {
      throw StateError('Web keyboard owner is unavailable');
    }
    return _keyboardRound;
  }

  void sessionReleaseFlutterModifiers({required UuidValue sessionId,
      required UuidValue clientOwnerId, required int inputEpoch,
      required int inputSequence, int? modifierSlot, dynamic hint}) {
    if (_keyboardSession != sessionId || _keyboardClient != clientOwnerId ||
        inputEpoch < _keyboardEpoch) return;
    _releaseWebKeyboard(modifierSlot);
    if (modifierSlot == null && inputEpoch > _keyboardRetiredEpoch) {
      _keyboardRetiredEpoch = inputEpoch;
    }
  }

  Future<void> sessionInputString(
      {required UuidValue sessionId, required String value, dynamic hint}) {
    return Future(
        () => js.context.callMethod('setByName', ['input_string', value]));
  }

  Future<void> sessionSendChat(
      {required UuidValue sessionId, required String text, dynamic hint}) {
    return Future(
        () => js.context.callMethod('setByName', ['send_chat', text]));
  }

  Future<void> sessionPeerOption(
      {required UuidValue sessionId,
      required String name,
      required String value,
      dynamic hint}) {
    return Future(() => js.context.callMethod('setByName', [
          'option:session',
          jsonEncode({'name': name, 'value': value})
        ]));
  }

  Future<String> sessionGetPeerOption(
      {required UuidValue sessionId, required String name, dynamic hint}) {
    return Future(
        () => js.context.callMethod('getByName', ['option:session', name]));
  }

  Future<ProxyChoice> mainGetProxy({dynamic hint}) =>
      throw UnimplementedError('mainGetProxy');

  Future<void> mainTryProxyAgain({dynamic hint}) =>
      throw UnimplementedError('mainTryProxyAgain');

  Future<void> mainSetProxy(
          {required String address,
          required String user,
          String? password,
          dynamic hint}) =>
      throw UnimplementedError('mainSetProxy');

  Future<void> sessionClickForPicture(
      {required UuidValue sessionId, dynamic hint}) {
    return Future(
        () => js.context.callMethod('setByName', ['input_os_password', '']));
  }

  Future<bool> sessionTypeSavedSystemPassword(
          {required UuidValue sessionId, dynamic hint}) =>
      throw UnimplementedError('sessionTypeSavedSystemPassword');

  Future<void> sessionTypeSystemPassword(
          {required UuidValue sessionId,
          required String password,
          required bool save,
          dynamic hint}) =>
      throw UnimplementedError('sessionTypeSystemPassword');

  Future<bool> sessionHasSystemPassword(
          {required UuidValue sessionId, dynamic hint}) =>
      throw UnimplementedError('sessionHasSystemPassword');

  Future<void> sessionDeleteSystemPassword(
          {required UuidValue sessionId, dynamic hint}) =>
      throw UnimplementedError('sessionDeleteSystemPassword');

  Future<void> sessionReadRemoteDir(
      {required UuidValue sessionId,
      required String path,
      required bool includeHidden,
      dynamic hint}) {
    return _setByNameImmediately([
      'read_remote_dir',
      jsonEncode({'path': path, 'include_hidden': includeHidden})
    ]);
  }

  Future<void> sessionSendFiles(
      {required UuidValue sessionId,
      required int actId,
      required String path,
      required String to,
      required int fileNum,
      required bool includeHidden,
      required bool isRemote,
      required bool isDir,
      dynamic hint}) {
    return _setByNameImmediately([
      'send_files',
      jsonEncode({
        'id': actId,
        'path': path,
        'to': to,
        'file_num': fileNum,
        'include_hidden': includeHidden,
        'is_remote': isRemote,
        'is_dir': isDir,
      })
    ]);
  }

  Future<void> sessionSetConfirmOverrideFile(
      {required UuidValue sessionId,
      required int actId,
      required int fileNum,
      required bool needOverride,
      required bool remember,
      required bool isUpload,
      dynamic hint}) {
    return _setByNameImmediately([
      'confirm_override_file',
      jsonEncode({
        'id': actId,
        'file_num': fileNum,
        'need_override': needOverride,
        'remember': remember,
        'is_upload': isUpload
      })
    ]);
  }

  Future<void> sessionRemoveFile(
      {required UuidValue sessionId,
      required int actId,
      required String path,
      required int fileNum,
      required bool isRemote,
      dynamic hint}) {
    return _setByNameImmediately([
      'remove_file',
      jsonEncode({
        'id': actId,
        'path': path,
        'file_num': fileNum,
        'is_remote': isRemote
      })
    ]);
  }

  Future<void> sessionReadDirToRemoveRecursive(
      {required UuidValue sessionId,
      required int actId,
      required String path,
      required bool isRemote,
      required bool showHidden,
      dynamic hint}) {
    return _setByNameImmediately([
      'read_dir_to_remove_recursive',
      jsonEncode({
        'id': actId,
        'path': path,
        'is_remote': isRemote,
        'show_hidden': showHidden
      })
    ]);
  }

  Future<void> sessionRemoveAllEmptyDirs(
      {required UuidValue sessionId,
      required int actId,
      required String path,
      required bool isRemote,
      dynamic hint}) {
    return _setByNameImmediately([
      'remove_all_empty_dirs',
      jsonEncode({'id': actId, 'path': path, 'is_remote': isRemote})
    ]);
  }

  Future<void> sessionCancelJob(
      {required UuidValue sessionId, required int actId, dynamic hint}) {
    return _setByNameImmediately(['cancel_job', actId]);
  }

  Future<void> sessionCreateDir(
      {required UuidValue sessionId,
      required int actId,
      required String path,
      required bool isRemote,
      dynamic hint}) {
    return _setByNameImmediately([
      'create_dir',
      jsonEncode({'id': actId, 'path': path, 'is_remote': isRemote})
    ]);
  }

  Future<String> sessionReadLocalDirSync(
      {required UuidValue sessionId,
      required String path,
      required bool showHidden,
      dynamic hint}) {
    throw UnimplementedError("sessionReadLocalDirSync");
  }

  Future<String> sessionGetPlatform(
      {required UuidValue sessionId, required bool isRemote, dynamic hint}) {
    if (isRemote) {
      return Future(() => js.context.callMethod('getByName', ['platform']));
    } else {
      return Future(() => 'Web');
    }
  }

  Future<void> sessionLoadLastTransferJobs(
      {required UuidValue sessionId, dynamic hint}) {
    throw UnimplementedError("sessionLoadLastTransferJobs");
  }

  Future<void> sessionAddJob(
      {required UuidValue sessionId,
      required int actId,
      required String path,
      required String to,
      required int fileNum,
      required bool includeHidden,
      required bool isRemote,
      dynamic hint}) {
    throw UnimplementedError("sessionAddJob");
  }

  Future<void> sessionResumeJob(
      {required UuidValue sessionId,
      required int actId,
      required bool isRemote,
      dynamic hint}) {
    throw UnimplementedError("sessionResumeJob");
  }

  Future<void> sessionChangeResolution(
      {required UuidValue sessionId,
      required int display,
      required int width,
      required int height,
      dynamic hint}) {
    // note: restore on disconnected
    return Future(() => js.context.callMethod('setByName', [
          'change_resolution',
          jsonEncode({'display': display, 'width': width, 'height': height})
        ]));
  }

  Future<void> sessionSetSize(
      {required UuidValue sessionId,
      required UuidValue clientOwnerId,
      required int display,
      required int width,
      required int height,
      dynamic hint}) {
    return Future.value();
  }

  String sessionSetSizeSync(
      {required UuidValue sessionId,
      required UuidValue clientOwnerId,
      required int display,
      required int width,
      required int height,
      dynamic hint}) {
    return '';
  }

  Future<void> sessionSendSelectedSessionId(
      {required UuidValue sessionId, required String sid, dynamic hint}) {
    return Future(
        () => js.context.callMethod('setByName', ['selected_sid', sid]));
  }

  Future<List<SoundInput>> mainGetSoundInputs({dynamic hint}) {
    throw UnimplementedError("mainGetSoundInputs");
  }

  Future<String> mainGetOption({required String key, dynamic hint}) {
    return Future.value(mainGetOptionSync(key: key));
  }

  String mainGetOptionSync({required String key, dynamic hint}) {
    return js.context.callMethod('getByName', ['option', key]);
  }

  Future<String> mainGetError({dynamic hint}) {
    throw UnimplementedError("mainGetError");
  }

  Future<void> mainSetOption(
      {required String key, required String value, dynamic hint}) {
    js.context.callMethod('setByName', [
      'option',
      jsonEncode({'name': key, 'value': value})
    ]);
    return Future.value();
  }

  // get server settings
  Future<String> mainGetOptions({dynamic hint}) {
    return Future(() => mainGetOptionsSync());
  }

  // get server settings
  String mainGetOptionsSync({dynamic hint}) {
    return js.context.callMethod('getByName', ['options']);
  }

  String mainGetIncomingRecordingStatus({dynamic hint}) => 'null';

  String mainGetIncomingRecordingSetting({dynamic hint}) => '{"enabled":null,"pending":false}';

  Future<RecordingSettingChange> mainSetIncomingRecording({required bool enabled, dynamic hint}) async =>
      const RecordingSettingChange(outcome: RecordingSettingOutcome.Denied);

  Future<String> mainGetAppName({dynamic hint}) {
    return Future.value(mainGetAppNameSync(hint: hint));
  }

  String mainGetAppNameSync({dynamic hint}) {
    return js.context.callMethod('getByName', ['app-name']);
  }

  String mainUriPrefixSync({dynamic hint}) {
    return '${mainGetAppNameSync().toLowerCase()}://';
  }

  Future<String> mainGetVersion({dynamic hint}) {
    return Future(() => js.context.callMethod('getByName', ['version']));
  }

  Future<List<String>> mainGetFav({dynamic hint}) {
    List<String> favs = [];
    try {
      favs = (jsonDecode(js.context.callMethod('getByName', ['fav']))
              as List<dynamic>)
          .map((e) => e.toString())
          .toList();
    } catch (e) {
      debugPrint('Failed to load favs: $e');
    }
    return Future.value(favs);
  }

  Future<void> mainSetFavorites(
      {required List<String> ids, required bool favorite, dynamic hint}) {
    final requested = List<String>.of(ids);
    return Future(() {
      final stored = js.context.callMethod('getByName', ['fav']);
      final favs = stored == null || stored == ''
          ? <String>[]
          : (jsonDecode(stored) as List<dynamic>).cast<String>();
      if (favorite) {
        for (final id in requested) {
          if (!favs.contains(id)) favs.add(id);
        }
      } else {
        favs.removeWhere(requested.contains);
      }
      js.context.callMethod('setByName', ['fav', jsonEncode(favs)]);
    });
  }

  String mainGetPeerUiInfo({required String id, dynamic hint}) {
    throw UnimplementedError("mainGetPeerUiInfo");
  }

  Future<void> mainStartStatusSync({dynamic hint}) {
    throw UnimplementedError("mainStartStatusSync");
  }

  String mainGetLocalOption({required String key, dynamic hint}) {
    return js.context.callMethod('getByName', ['option:local', key]);
  }

  // Do not return the real environment variables.
  // Use the global variable as the environment variable in web.
  String mainGetEnv({required String key, dynamic hint}) {
    return js.context.callMethod('getByName', ['envvar', key]);
  }

  Future<void> mainSetLocalOption(
      {required String key, required String value, dynamic hint}) {
    return Future(() => js.context.callMethod('setByName', [
          'option:local',
          jsonEncode({'name': key, 'value': value})
        ]));
  }

  String mainGetInputSource({dynamic hint}) {
    final inputSource =
        js.context.callMethod('getByName', ['option:local', 'input-source']);
    // // js grab mode
    // export const CONFIG_INPUT_SOURCE_1 = "Input source 1";
    // // flutter grab mode
    // export const CONFIG_INPUT_SOURCE_2 = "Input source 2";
    return inputSource != '' ? inputSource : 'Input source 1';
  }

  Future<void> mainSetInputSource(
      {required UuidValue sessionId, required String value, dynamic hint}) {
    return Future(() => js.context.callMethod('setByName', [
          'option:local',
          jsonEncode({'name': 'input-source', 'value': value})
        ]));
  }

  Future<String> mainGetPeerOption(
      {required String id, required String key, dynamic hint}) {
    return Future(() => mainGetPeerOptionSync(id: id, key: key, hint: hint));
  }

  String mainGetPeerOptionSync(
      {required String id, required String key, dynamic hint}) {
    return js.context.callMethod('getByName', [
      'option:peer',
      jsonEncode({'id': id, 'name': key})
    ]);
  }

  String mainGetPeerFlutterOptionSync(
      {required String id, required String k, dynamic hint}) {
    return js.context.callMethod('getByName', ['option:flutter:peer', k]);
  }

  void mainSetPeerFlutterOptionSync(
      {required String id,
      required String k,
      required String v,
      dynamic hint}) {
    js.context.callMethod('setByName', [
      'option:flutter:peer',
      jsonEncode({'name': k, 'value': v})
    ]);
  }

  Future<void> mainSetPeerOption(
      {required String id,
      required String key,
      required String value,
      dynamic hint}) {
    _setPeerOption(id: id, key: key, value: value);
    return Future.value();
  }

  void _setPeerOption(
      {required String id,
      required String key,
      required String value}) {
    js.context.callMethod('setByName', [
      'option:peer',
      jsonEncode({'id': id, 'name': key, 'value': value})
    ]);
  }

  Future<void> mainForgetPassword({required String id, dynamic hint}) {
    return mainSetPeerOption(id: id, key: 'password', value: '');
  }

  Future<PeerCredentialStatus> mainGetPeerCredentialStatus(
      {required String id, dynamic hint}) {
    throw UnimplementedError('mainGetPeerCredentialStatus');
  }

  Future<bool> mainPeerExists({required String id, dynamic hint}) {
    return Future(
        () => js.context.callMethod('getByName', ['peer_exists', id]));
  }

  Future<void> mainLoadRecentPeers({dynamic hint}) {
    return Future(
        () => js.context.callMethod('getByName', ['load_recent_peers']));
  }

  Future<void> mainLoadFavPeers({dynamic hint}) {
    return Future(() => js.context.callMethod('getByName', ['load_fav_peers']));
  }

  Future<void> mainNotifyThemeChanged({dynamic hint}) {
    throw UnimplementedError("mainNotifyThemeChanged");
  }

  Future<void> mainChangeLanguage({required String lang, dynamic hint}) {
    throw UnimplementedError("mainChangeLanguage");
  }

  String mainVideoSaveDirectory({required bool root, dynamic hint}) {
    throw UnimplementedError("mainVideoSaveDirectory");
  }

  Future<String> mainSetUserDefaultOption(
      {required String key, required String value, dynamic hint}) {
    js.context.callMethod('setByName', [
      'option:user:default',
      jsonEncode({'name': key, 'value': value})
    ]);
    return Future.value(mainGetUserDefaultOption(key: key));
  }

  String mainGetUserDefaultOption({required String key, dynamic hint}) {
    return js.context.callMethod('getByName', ['option:user:default', key]);
  }

  String mainGetMainDisplay({dynamic hint}) {
    return js.context.callMethod('getByName', ['main_display']);
  }

  String mainGetDisplays({dynamic hint}) {
    throw UnimplementedError("mainGetDisplays");
  }

  Future<void> sessionAddPortForward(
      {required UuidValue sessionId,
      required int localPort,
      required String remoteHost,
      required int remotePort,
      dynamic hint}) {
    throw UnimplementedError("sessionAddPortForward");
  }

  Future<void> sessionRemovePortForward(
      {required UuidValue sessionId, required int localPort, dynamic hint}) {
    throw UnimplementedError("sessionRemovePortForward");
  }

  Future<void> sessionRequestRdpLaunch(
      {required UuidValue sessionId, dynamic hint}) {
    throw UnimplementedError("sessionRequestRdpLaunch");
  }

  Future<void> sessionRequestVoiceCall(
      {required UuidValue sessionId, dynamic hint}) {
    throw UnimplementedError("sessionRequestVoiceCall");
  }

  Future<void> sessionCloseVoiceCall(
      {required UuidValue sessionId, dynamic hint}) {
    throw UnimplementedError("sessionCloseVoiceCall");
  }

  Future<bool> cmHandleIncomingVoiceCall(
      {required int id,
      required int registryGeneration,
      required int callId,
      required bool accept,
      dynamic hint}) {
    throw UnimplementedError("cmHandleIncomingVoiceCall");
  }

  Future<bool> cmCloseVoiceCall(
      {required int id,
      required int registryGeneration,
      required int callId,
      dynamic hint}) {
    throw UnimplementedError("cmCloseVoiceCall");
  }

  Future<String> mainGetLastRemoteId({dynamic hint}) {
    return Future(() => mainGetLocalOption(key: 'last_remote_id'));
  }

  Future<String> mainGetHomeDir({dynamic hint}) {
    return Future.value('');
  }

  Future<String> mainGetLangs({dynamic hint}) {
    return Future(() => js.context.callMethod('getByName', ['langs']));
  }

  Future<String> cmGetClientsState({dynamic hint}) {
    throw UnimplementedError("cmGetClientsState");
  }

  Future<int> cmGetClientsLength({dynamic hint}) {
    throw UnimplementedError("cmGetClientsLength");
  }

  Future<void> mainInit({required String appDir, dynamic hint}) {
    return Future.value();
  }

  Future<void> mainDeviceId({required String id, dynamic hint}) {
    // TODO: ?
    throw UnimplementedError("mainDeviceId");
  }

  Future<void> mainDeviceName({required String name, dynamic hint}) {
    // TODO: ?
    throw UnimplementedError("mainDeviceName");
  }

  Future<void> mainRemovePeer({required String id, dynamic hint}) {
    return Future(
        () => js.context.callMethod('setByName', ['remove_peer', id]));
  }

  Future<bool> mainNeedsAdministratorWindow({dynamic hint}) {
    return Future.value(false);
  }

  Future<void> mainCopySecret({required String text, dynamic hint}) {
    throw UnimplementedError("mainCopySecret");
  }

  Future<bool> mainOpenAdministratorWindow({dynamic hint}) {
    throw UnimplementedError("mainOpenAdministratorWindow");
  }

  Future<bool> mainCanRequestShareRdpChange({dynamic hint}) {
    throw UnimplementedError("mainCanRequestShareRdpChange");
  }

  int getDoubleClickTime({dynamic hint}) {
    return 500;
  }

  Future<void> sessionSendPointer(
      {required UuidValue sessionId, required String msg, dynamic hint}) {
    throw UnimplementedError("sessionSendPointer");
  }

  void sessionSendMouse(
      {required UuidValue sessionId, required String msg, dynamic hint}) {
    js.context.callMethod('setByName', ['send_mouse', msg]);
  }

  Future<void> sessionRestartRemoteDevice(
      {required UuidValue sessionId, required UuidValue clientOwnerId, dynamic hint}) {
    return Future(() => js.context.callMethod('setByName', ['restart']));
  }

  Future<String> sessionAlternativeCodecs(
      {required UuidValue sessionId, dynamic hint}) {
    return Future(
        () => js.context.callMethod('getByName', ['alternative_codecs']));
  }

  Future<void> sessionChangePreferCodec(
      {required UuidValue sessionId, dynamic hint}) {
    return Future(
        () => js.context.callMethod('setByName', ['change_prefer_codec']));
  }

  Future<void> sessionOnWaitingForImageDialogShow(
      {required UuidValue sessionId, dynamic hint}) {
    return Future.value();
  }

  Future<void> sessionToggleVirtualDisplay(
      {required UuidValue sessionId,
      required int index,
      required bool on,
      dynamic hint}) {
    return Future(() => js.context.callMethod('setByName', [
          'toggle_virtual_display',
          jsonEncode({'index': index, 'on': on})
        ]));
  }

  Future<void> mainSetHomeDir({required String home, dynamic hint}) {
    throw UnimplementedError("mainSetHomeDir");
  }

  String mainGetDataDirIos({dynamic hint}) {
    throw UnimplementedError("mainGetDataDirIos");
  }

  Future<PublicPortChange> mainSetPublicPort({required int port, dynamic hint}) {
    throw UnimplementedError("mainSetPublicPort");
  }

  Future<WakeAnswer> mainWakeComputer(
      {required String id,
      required String helper,
      required String password,
      required bool remember,
      dynamic hint}) {
    throw UnimplementedError("mainWakeComputer");
  }

  Future<bool> mainComputerAnswers(
      {required String id, required bool byClick, dynamic hint}) {
    throw UnimplementedError("mainComputerAnswers");
  }

  Future<String> mainWakeHelpers({required String id, dynamic hint}) {
    throw UnimplementedError("mainWakeHelpers");
  }

  Future<String> mainWakeReadiness({required String id, dynamic hint}) {
    return Future.value('{"cards":0,"isReady":null}');
  }

  String mainPeerIdOf({required String address, dynamic hint}) {
    throw UnimplementedError("mainPeerIdOf");
  }

  String mainPasswordWeakness({required String password, dynamic hint}) {
    throw UnimplementedError("mainPasswordWeakness");
  }

  String mainSuggestPassword({dynamic hint}) {
    throw UnimplementedError("mainSuggestPassword");
  }

  Future<PasswordMutationOutcome> mainSetPermanentPasswordWithResult(
      {required String password, dynamic hint}) {
    throw UnimplementedError("mainSetPermanentPasswordWithResult");
  }

  Future<void> mainCreateShortcut({required String id, dynamic hint}) {
    throw UnimplementedError("mainCreateShortcut");
  }

  Future<void> cmSendChat(
      {required int connId,
      required int registryGeneration,
      required String msg,
      dynamic hint}) {
    throw UnimplementedError("cmSendChat");
  }

  Future<bool> cmCloseConnection(
      {required int connId, required int registryGeneration, dynamic hint}) {
    throw UnimplementedError("cmCloseConnection");
  }

  Future<bool> cmRemoveDisconnectedConnection(
      {required int connId, required int registryGeneration, dynamic hint}) {
    throw UnimplementedError("cmRemoveDisconnectedConnection");
  }

  Future<bool> cmShouldHide({dynamic hint}) {
    throw UnimplementedError("cmShouldHide");
  }

  Future<String> mainGetBuildDate({dynamic hint}) {
    return Future(() => js.context.callMethod('getByName', ['build_date']));
  }

  String translate(
      {required String name, required String locale, dynamic hint}) {
    return js.context.callMethod('getByName', [
      'translate',
      jsonEncode({'locale': locale, 'text': name})
    ]);
  }

  bool sessionTakeCursorPosition(
      {required UuidValue sessionId,
      required UuidValue clientOwnerId,
      required int x,
      required int y,
      required int publication,
      dynamic hint}) {
    return false;
  }

  bool sessionTakeCursorShape(
      {required UuidValue sessionId,
      required UuidValue clientOwnerId,
      required String id,
      required int revision,
      required int publication,
      required bool accepted,
      dynamic hint}) {
    return false;
  }

  bool sessionRegisterPixelbufferTexture(
      {required UuidValue sessionId,
      required UuidValue clientOwnerId,
      required int display,
      required int ptr,
      required bool register,
      dynamic hint}) {
    return false;
  }

  // Dup to the function in hbb_common, lib.rs
  // Maybe we need to move this function to js part.
  int versionToNumber({required String v, dynamic hint}) {
    return int.tryParse(
            js.context.callMethod('getByName', ['get_version_number', v])) ??
        0;
  }

  Future<bool> optionSynced({dynamic hint}) {
    return Future.value(true);
  }

  bool mainIsInstalled({dynamic hint}) {
    throw UnimplementedError("mainIsInstalled");
  }

  void mainInitInputSource({dynamic hint}) {
    throw UnimplementedError("mainIsInstalled");
  }

  bool mainIsInstalledLowerVersion({dynamic hint}) {
    throw UnimplementedError("mainIsInstalledLowerVersion");
  }

  bool mainIsInstalledDaemon({required bool prompt, dynamic hint}) {
    throw UnimplementedError("mainIsInstalledDaemon");
  }

  bool mainIsProcessTrusted({required bool prompt, dynamic hint}) {
    throw UnimplementedError("mainIsProcessTrusted");
  }

  bool mainIsCanScreenRecording({required bool prompt, dynamic hint}) {
    throw UnimplementedError("mainIsCanScreenRecording");
  }

  bool mainIsCanInputMonitoring({required bool prompt, dynamic hint}) {
    throw UnimplementedError("mainIsCanInputMonitoring");
  }

  bool mainIsShareRdp({dynamic hint}) {
    throw UnimplementedError("mainIsShareRdp");
  }

  Future<void> mainSetShareRdp({required bool enable, dynamic hint}) {
    throw UnimplementedError("mainSetShareRdp");
  }

  Future<void> setCurSessionId({required UuidValue sessionId, dynamic hint}) {
    throw UnimplementedError("setCurSessionId");
  }

  Future<void> mainOnMainWindowClose({dynamic hint}) {
    throw UnimplementedError("mainOnMainWindowClose");
  }

  bool mainCurrentIsWayland({dynamic hint}) {
    return false;
  }

  bool mainHideDock({dynamic hint}) {
    throw UnimplementedError("mainHideDock");
  }

  bool mainHasFileClipboard({dynamic hint}) {
    return false;
  }

  Future<void> cmInit({dynamic hint}) {
    throw UnimplementedError("cmInit");
  }

  Future<void> mainStartIpcUrlServer({dynamic hint}) {
    throw UnimplementedError("mainStartIpcUrlServer");
  }

  Future<void> mainTestWallpaper({required int second, dynamic hint}) {
    // TODO: implement mainTestWallpaper
    return Future.value();
  }

  Future<bool> mainSupportRemoveWallpaper({dynamic hint}) {
    // TODO: implement mainSupportRemoveWallpaper
    return Future.value(false);
  }

  bool isIncomingOnly({dynamic hint}) {
    return false;
  }

  bool isOutgoingOnly({dynamic hint}) {
    return false;
  }

  bool isCustomClient({dynamic hint}) {
    // is_custom_client() checks if app name is not "RustDesk"
    return mainGetAppNameSync(hint: hint) != "RustDesk";
  }

  bool isDisableSettings({dynamic hint}) {
    // Checks HARD_SETTINGS["disable-settings"] == "Y"
    return mainGetHardOption(key: "disable-settings", hint: hint) == "Y";
  }

  // R-G4 / R-SV6 (§19): isDisableAb / isDisableGroupPanel / isDisableAccount web stubs removed with
  // the excised account / address-book / group front-end (orphaned inert stubs).

  Future<void> sendUrlScheme({required String url, dynamic hint}) {
    throw UnimplementedError("sendUrlScheme");
  }

  bool isSupportMultiUiSession({required String version, dynamic hint}) {
    return versionToNumber(v: version) > versionToNumber(v: '1.2.4');
  }

  bool isSelinuxEnforcing({dynamic hint}) {
    return false;
  }

  String mainSupportedPrivacyModeImpls({dynamic hint}) {
    return '[]';
  }

  String mainSupportedInputSource({dynamic hint}) {
    return jsonEncode([
      ['Input source 1', 'input_source_1_tip'],
      ['Input source 2', 'input_source_2_tip']
    ]);
  }

  // R-X7: 2FA setup bridge stubs removed (the 2FA FFI is excised; 2FA pinned-off-dead).
  String mainGetHardOption({required String key, dynamic hint}) {
    return mainGetLocalOption(key: key, hint: hint);
  }

  Future<void> sessionRequestNewDisplayInitMsgs(
      {required UuidValue sessionId, required int display, dynamic hint}) {
    throw UnimplementedError("sessionRequestNewDisplayInitMsgs");
  }

  bool mainIsOptionFixed({required String key, dynamic hint}) {
    return false;
  }

  bool mainGetUseTextureRender({dynamic hint}) {
    throw UnimplementedError("mainGetUseTextureRender");
  }

  Future<String> getVoiceCallInputDevice({required bool isCm, dynamic hint}) {
    throw UnimplementedError("getVoiceCallInputDevice");
  }

  Future<void> setVoiceCallInputDevice(
      {required bool isCm, required String device, dynamic hint}) {
    throw UnimplementedError("setVoiceCallInputDevice");
  }

  String mainGetBuildinOption({required String key, dynamic hint}) {
    return mainGetLocalOption(key: key, hint: hint);
  }

  int mainMaxEncryptLen({dynamic hint}) {
    throw UnimplementedError("mainMaxEncryptLen");
  }

  bool mainAudioSupportLoopback({dynamic hint}) {
    return false;
  }

  Future<String> sessionReadLocalEmptyDirsRecursiveSync(
      {required UuidValue sessionId,
      required String path,
      required bool includeHidden,
      dynamic hint}) {
    throw UnimplementedError("sessionReadLocalEmptyDirsRecursiveSync");
  }

  Future<void> sessionReadRemoteEmptyDirsRecursiveSync(
      {required UuidValue sessionId,
      required String path,
      required bool includeHidden,
      dynamic hint}) {
    throw UnimplementedError("sessionReadRemoteEmptyDirsRecursiveSync");
  }

  Future<void> sessionRenameFile(
      {required UuidValue sessionId,
      required int actId,
      required String path,
      required String newName,
      required bool isRemote,
      dynamic hint}) {
    return _setByNameImmediately([
      'rename_file',
      jsonEncode({
        'id': actId,
        'path': path,
        'new_name': newName,
        'is_remote': isRemote
      })
    ]);
  }

  String? sessionGetConnToken({required UuidValue sessionId, dynamic hint}) {
    throw UnimplementedError("sessionGetConnToken");
  }

  Future<String> mainGetCommon({required String key, dynamic hint}) {
    throw UnimplementedError("mainGetCommon");
  }

  String mainGetCommonSync({required String key, dynamic hint}) {
    throw UnimplementedError("mainGetCommonSync");
  }

  int mainNextFileJobId({dynamic hint}) {
    throw UnsupportedError('Native file-job allocation is unavailable on web');
  }

  Future<void> mainSetCommon(
      {required String key, required String value, dynamic hint}) {
    throw UnimplementedError("mainSetCommon");
  }

  Future<String> sessionHandleScreenshot(
      {required UuidValue sessionId,
      required String screenshotId,
      required String action,
      dynamic hint}) {
    throw UnimplementedError("sessionHandleScreenshot");
  }

  String? sessionGetCommonSync(
      {required UuidValue sessionId,
      required String key,
      required String param,
      dynamic hint}) {
    throw UnimplementedError("sessionGetCommonSync");
  }

  Future<void> sessionTakeScreenshot(
      {required UuidValue sessionId, required int display, dynamic hint}) {
    throw UnimplementedError("sessionTakeScreenshot");
  }

  Future<void> sessionOpenTerminal(
      {required UuidValue sessionId,
      required int terminalId,
      required int rows,
      required int cols,
      dynamic hint}) {
    return Future(() => js.context.callMethod('setByName', [
          'open_terminal',
          jsonEncode({
            'terminal_id': terminalId,
            'rows': rows,
            'cols': cols,
          })
        ]));
  }

  Future<void> sessionTerminalOutputShown(
      {required UuidValue sessionId, required int cost, dynamic hint}) {
    return Future.value();
  }

  Future<void> sessionSendTerminalInput(
      {required UuidValue sessionId,
      required int terminalId,
      required String data,
      dynamic hint}) {
    return Future(() => js.context.callMethod('setByName', [
          'send_terminal_input',
          jsonEncode({
            'terminal_id': terminalId,
            'data': data,
          })
        ]));
  }

  Future<void> sessionResizeTerminal(
      {required UuidValue sessionId,
      required int terminalId,
      required int rows,
      required int cols,
      dynamic hint}) {
    return Future(() => js.context.callMethod('setByName', [
          'resize_terminal',
          jsonEncode({
            'terminal_id': terminalId,
            'rows': rows,
            'cols': cols,
          })
        ]));
  }

  Future<void> sessionCloseTerminal(
      {required UuidValue sessionId, required int terminalId, dynamic hint}) {
    return Future(() => js.context.callMethod('setByName', [
          'close_terminal',
          jsonEncode({
            'terminal_id': terminalId,
          })
        ]));
  }

  Future<int> sessionGetEdgeScrollEdgeThickness(
      {required UuidValue sessionId, dynamic hint}) async {
    final String? stored = js.context.callMethod(
        'getByName', ['option:session', 'edge-scroll-edge-thickness']);
    if (stored == null || stored.isEmpty) return 100;
    final value = int.tryParse(stored);
    if (value == null || value < 20 || value > 150) throw StateError('Invalid edge scroll thickness');
    return value;
  }

  Future<int> sessionSetEdgeScrollEdgeThickness(
      {required UuidValue sessionId, required int value, dynamic hint}) async {
    if (value < 20 || value > 150) throw StateError('Invalid edge scroll thickness');
    js.context.callMethod('setByName',
        ['option:session', 'edge-scroll-edge-thickness', value.toString()]);
    if (await sessionGetEdgeScrollEdgeThickness(sessionId: sessionId) != value) {
      throw StateError('Edge scroll thickness was not applied');
    }
    return value;
  }

  String sessionGetConnSessionId({required UuidValue sessionId, dynamic hint}) {
    return js.context.callMethod('getByName', ['conn_session_id']);
  }

  bool mainSetCursorPosition({required int x, required int y, dynamic hint}) {
    return false;
  }

  bool mainClipCursor(
      {required int left,
      required int top,
      required int right,
      required int bottom,
      required bool enable,
      dynamic hint}) {
    return false;
  }

  void dispose() {}
}
