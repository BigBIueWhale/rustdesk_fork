import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_hbb/consts.dart';
import 'package:flutter_hbb/main.dart';
import 'package:flutter_hbb/mobile/pages/settings_page.dart';
import 'package:flutter_hbb/models/chat_model.dart';
import 'package:flutter_hbb/models/platform_model.dart';
import 'package:get/get.dart';
import 'package:window_manager/window_manager.dart';

import '../common.dart';
import '../desktop/pages/server_page.dart' as desktop;
import '../desktop/pages/desktop_home_page.dart' show setPasswordDialog;
import '../desktop/widgets/tabbar_widget.dart';
import '../mobile/pages/server_page.dart';
import 'android_service_ui_state.dart';
import 'model.dart';
import 'server_status_refresh_loop.dart';
import 'incoming_recording_status.dart';
import 'incoming_recording_setting.dart';
import 'package:flutter_hbb/generated_bridge.dart'
    if (dart.library.html) 'package:flutter_hbb/web/bridge.dart' as native;

const kLoginDialogTag = "LOGIN";

// R-X7/R-A6: the `use-temporary-password` token is excised (the OTP path is gone; the permanent
// password is the box's sole credential). Only the permanent/both methods survive.
const kUsePermanentPassword = "use-permanent-password";
const kUseBothPasswords = "use-both-passwords";

class CmClientStateReconciliation {
  const CmClientStateReconciliation({
    required this.clients,
    required this.changed,
    required this.rebuildTabs,
  });

  final List<Client> clients;
  final bool changed;
  final bool rebuildTabs;
}

CmClientStateReconciliation reconcileCmClientState(
    List<Client> current, String encodedSnapshot) {
  final decoded = jsonDecode(encodedSnapshot);
  if (decoded is! List<dynamic>) {
    throw const FormatException('CM client state is not a list');
  }

  final snapshot = <Client>[];
  final ids = <int>{};
  final generations = <int>{};
  for (final clientJson in decoded) {
    if (clientJson is! Map<String, dynamic>) {
      throw const FormatException('CM client entry is not an object');
    }
    final client = Client.fromJson(clientJson);
    if (client.id <= 0 ||
        client.registryGeneration <= 0 ||
        !ids.add(client.id) ||
        !generations.add(client.registryGeneration)) {
      throw const FormatException('invalid CM client owner');
    }
    snapshot.add(client);
  }
  snapshot.sort((left, right) =>
      left.registryGeneration.compareTo(right.registryGeneration));

  var ownersChanged = current.length != snapshot.length;
  if (!ownersChanged) {
    for (var index = 0; index < snapshot.length; index += 1) {
      if (!current[index].hasSameOwner(snapshot[index])) {
        ownersChanged = true;
        break;
      }
    }
  }

  final currentById = <int, Client>{
    for (final client in current) client.id: client,
  };
  final reconciled = <Client>[];
  var changed = ownersChanged;
  var rebuildTabs = ownersChanged;
  for (final candidate in snapshot) {
    final existing = currentById[candidate.id];
    if (existing == null || !existing.hasSameOwner(candidate)) {
      reconciled.add(candidate);
      continue;
    }
    if (!existing.hasSameNativeState(candidate)) {
      changed = true;
      if (!existing.hasSameTabIdentity(candidate)) {
        rebuildTabs = true;
      }
      existing.copyNativeStateFrom(candidate);
    } else {
      existing.elapsedSeconds.value = candidate.elapsedSeconds.value;
    }
    reconciled.add(existing);
  }

  return CmClientStateReconciliation(
    clients: reconciled,
    changed: changed,
    rebuildTabs: rebuildTabs,
  );
}

void retireDisconnectedCmPeerClients(
    List<Client> clients, String peerId, void Function(int) removeTab) {
  for (var index = clients.length - 1; index >= 0; index -= 1) {
    final current = clients[index];
    if (current.disconnected && current.peerId == peerId) {
      clients.removeAt(index);
      removeTab(index);
    }
  }
}

Future<void> requestCmClientClosures(List<Client> clients,
    Future<bool> Function(int, int) closeConnection) async {
  final owners = <int, int>{
    for (final client in clients)
      if (!client.disconnected) client.id: client.registryGeneration,
  };
  final admitted = await Future.wait(owners.entries.map(
      (owner) async => await closeConnection(owner.key, owner.value)));
  if (admitted.any((accepted) => !accepted)) {
    throw StateError('One or more connection close requests were refused');
  }
}

class ServerModel with ChangeNotifier {
  final _androidServiceUiState = AndroidServiceUiState();
  IncomingRecordingStatus? incomingRecordingStatus;
  String? _incomingRecordingJson;
  final incomingRecordingSetting = IncomingRecordingSettingModel((enabled) async {
    final result = await bind.mainSetIncomingRecording(enabled: enabled);
    return IncomingRecordingChange(switch (result.outcome) {
      native.RecordingSettingOutcome.Applied => IncomingRecordingChangeOutcome.applied,
      native.RecordingSettingOutcome.Denied => IncomingRecordingChangeOutcome.denied,
      native.RecordingSettingOutcome.Failed => IncomingRecordingChangeOutcome.failed,
      native.RecordingSettingOutcome.Uncertain => IncomingRecordingChangeOutcome.uncertain,
    }, result.enabled);
  });
  bool _mediaOk = false;
  bool _inputOk = false;
  bool _audioOk = false;
  bool _fileOk = false;
  bool _backgroundOk = false;
  bool _unusedOk = false;
  // M1/R-G1: the clipboard capability has NO Android runtime permission (no OS "half"). Under the
  // pinned policy (enable-clipboard=Y, R-S16) it is always granted, so it carries no toggle/flag
  // here — it is shown READ-ONLY ("Set by policy") from the funnel, not driven by a model bool.
  bool hideCm = false;
  String _verificationMethod = "";
  // R-X7/R-G4: the rotating OTP credential is excised (no temporary-password backend) — its
  // length / numeric-mode state and the OTP-refresh sync are removed from this model; the
  // permanent password is the box's sole credential.
  String _approveMode = "";

  final _serverPasswd =
      TextEditingController(text: translate("Generating ..."));

  final tabController = DesktopTabController(tabType: DesktopTabType.cm);

  final List<Client> _clients = [];
  int _clientStateRevision = 0;

  Timer? cmHiddenTimer;

  late final ServerStatusRefreshLoop _statusRefreshLoop;

  final _wakelockKey = UniqueKey();

  /// Android: whether Stop has something to end. A listener can outlive its service.
  bool get canStopService => !_androidServiceUiState.ended || _mediaOk;

  bool get portOpen => _androidServiceUiState.portOpen;

  bool get serviceNeedsAttention => _androidServiceUiState.needsAttention;

  String portStatus({required bool passwordSet}) {
    final status = translate(
        _androidServiceUiState.portStatus(passwordSet: passwordSet));
    final error = _androidServiceUiState.portError;
    return error.isEmpty ? status : '$status ($error)';
  }

  bool get mediaOk => _mediaOk;

  bool get inputOk => _inputOk;

  bool get audioOk => _audioOk;

  bool get fileOk => _fileOk;

  /// Whether Android lets the service start again from the background.
  bool get backgroundOk => _backgroundOk;

  /// Whether Android leaves the app alone when nobody has opened it for months.
  bool get unusedOk => _unusedOk;

  String get verificationMethod {
    final index = [
      kUsePermanentPassword,
      kUseBothPasswords
    ].indexOf(_verificationMethod);
    if (index < 0) {
      return kUseBothPasswords;
    }
    return _verificationMethod;
  }

  String get approveMode => _approveMode;

  TextEditingController get serverPasswd => _serverPasswd;

  List<Client> get clients => _clients;

  final controller = ScrollController();

  WeakReference<FFI> parent;

  ServerModel(this.parent) {
    /*
    // initital _hideCm at startup
    final verificationMethod =
        bind.mainGetOptionSync(key: kOptionVerificationMethod);
    final approveMode = bind.mainGetOptionSync(key: kOptionApproveMode);
    _hideCm = option2bool(
        'allow-hide-cm', bind.mainGetOptionSync(key: 'allow-hide-cm'));
    if (!(approveMode == 'password' &&
        verificationMethod == kUsePermanentPassword)) {
      _hideCm = false;
    }
    */

    _statusRefreshLoop = ServerStatusRefreshLoop(
      interval: const Duration(milliseconds: 500),
      refresh: _refreshStatus,
      onError: (error, stackTrace) => debugPrintStack(
        label: 'Server status refresh failed: $error',
        stackTrace: stackTrace,
      ),
    );
    if (!isTest) {
      _statusRefreshLoop.start(initialReady: () => bind.optionSynced());
    }

    // M2 / R-S16: the inherited "initial keyboard status off on mobile" write
    // (mainSetOption(enable-keyboard, 'N')) is REMOVED — enable-keyboard is policy-pinned Y
    // (config.rs PINNED_SETTINGS), so is_option_can_save rejected it: a dead no-op fired at every
    // mobile startup. Remote input is gated by the on-device AccessibilityService grant (inputOk),
    // not by this option, so nothing depends on the write.
  }

  Future<void> _refreshStatus() async {
    _refreshIncomingRecordingStatus();
    try {
      incomingRecordingSetting.update(IncomingRecordingSetting.decode(
          bind.mainGetIncomingRecordingSetting()));
    } catch (error) {
      incomingRecordingSetting.update(const IncomingRecordingSetting(null, false));
      debugPrint('Incoming recording setting unavailable: $error');
    }
    if (isAndroid &&
        _androidServiceUiState.observeListener(
            bind.mainGetCommonSync(key: 'direct-listener-state'))) {
      notifyListeners();
    }
    if (desktopType == DesktopType.cm || isMobile) {
      // Incremental events are the low-latency path. This complete snapshot is the repair path:
      // list length cannot detect replacement or state changes that preserve cardinality.
      final clientStateRevision = _clientStateRevision;
      final snapshot = await bind.cmGetClientsState();
      await updateClientState(snapshot, clientStateRevision);
    }

    await updatePasswordModel();
  }

  void _refreshIncomingRecordingStatus() {
    try {
      final encoded = bind.mainGetIncomingRecordingStatus();
      if (encoded == _incomingRecordingJson) return;
      final status = IncomingRecordingStatus.decode(encoded);
      _incomingRecordingJson = encoded;
      incomingRecordingStatus = status;
      notifyListeners();
    } catch (error) {
      _incomingRecordingJson = null;
      if (incomingRecordingStatus != null) {
        incomingRecordingStatus = null;
        notifyListeners();
      }
      debugPrint('Incoming recording status unavailable: $error');
    }
  }

  /// M1: reflect the on-device OS runtime-permission state into the capability flags.
  /// The peer capabilities themselves are policy-pinned Y (R-S16), so the inherited enable-*
  /// writes here (enable-audio/enable-file-transfer = N) were rejected no-ops (is_option_can_save)
  /// that only desynced the local flag — the R-G1 snap-back footgun — and are EXCISED. What remains
  /// is the honest device-permission state each capability needs to actually function on Android:
  ///   audio = RECORD_AUDIO held;
  ///   file  = MANAGE_EXTERNAL_STORAGE held.
  /// Clipboard has NO device permission (policy-only), so it carries no flag — it is shown read-only.
  checkAndroidPermission() async {
    _audioOk = await AndroidPermissionManager.check(kRecordAudio);

    _fileOk = await AndroidPermissionManager.check(kManageExternalStorage);

    _backgroundOk = await AndroidPermissionManager.check(
        kRequestIgnoreBatteryOptimizations);

    _unusedOk = await AndroidPermissionManager.check(kKeepWhenUnused);

    notifyListeners();
  }

  /// The state is read again afterwards, whatever the person chose.
  Future<void> requestSystemSetting(String type) async {
    await AndroidPermissionManager.request(type);
    await checkAndroidPermission();
  }

  Future<void> updatePasswordModel() async {
    var update = false;
    final verificationMethod =
        await bind.mainGetOption(key: kOptionVerificationMethod);
    final approveMode = await bind.mainGetOption(key: kOptionApproveMode);
    /*
    var hideCm = option2bool(
        'allow-hide-cm', await bind.mainGetOption(key: 'allow-hide-cm'));
    if (!(approveMode == 'password' &&
        verificationMethod == kUsePermanentPassword)) {
      hideCm = false;
    }
    */
    if (_approveMode != approveMode) {
      _approveMode = approveMode;
      update = true;
    }
    final oldPwdText = _serverPasswd.text;
    // R-X7/R-G3: the permanent password is never shown here (it is set via the menu / Safety
    // settings) — under the pinned use-permanent-password policy (R-S16) this field is always the
    // hidden "-" placeholder; the temporary-password display path (and the stop-service gate it
    // shared) is excised.
    _serverPasswd.text = '-';
    if (oldPwdText != _serverPasswd.text) {
      update = true;
    }
    if (_verificationMethod != verificationMethod) {
      _verificationMethod = verificationMethod;
      update = true;
    }
    /*
    if (_hideCm != hideCm) {
      _hideCm = hideCm;
      if (desktopType == DesktopType.cm) {
        if (hideCm) {
          await hideCmWindow();
        } else {
          await showCmWindow();
        }
      }
      update = true;
    }
    */
    if (update) {
      notifyListeners();
    }
  }

  /// M1 / R-G7 / R-S16: request the Android RECORD_AUDIO runtime permission. This is
  /// an on-device OS-permission ONBOARDING affordance, NOT a policy toggle: enable-audio is
  /// policy-pinned Y (R-S16) and shown READ-ONLY in the UI. There is NO enable-audio config write —
  /// the pin rejects it (is_option_can_save), so the inherited write only made the switch snap back
  /// (the R-G1 misleading-control footgun). The OS grant is one-way from the app (revoke is a
  /// system-settings action), so once it is held there is nothing to toggle off.
  requestAudioPermission() async {
    if (_audioOk) return;
    if (clients.any((c) => !c.disconnected)) {
      await showClientsMayNotBeChangedAlert(parent.target);
    }
    if (!await AndroidPermissionManager.check(kRecordAudio)) {
      final res = await AndroidPermissionManager.request(kRecordAudio);
      if (!res) {
        showToast(translate('Failed'));
        return;
      }
    }
    _audioOk = await AndroidPermissionManager.check(kRecordAudio);
    notifyListeners();
  }

  /// M1 / R-G7 / R-S16: request the Android MANAGE_EXTERNAL_STORAGE runtime permission. On-device
  /// OS-permission onboarding, decoupled from the pinned policy — enable-file-transfer is
  /// policy-pinned Y (R-S16), shown READ-ONLY in the UI. No enable-file-transfer write (the pin
  /// rejects it — the snap-back footgun, R-G1). One-way from the app; read-only once granted.
  requestFilePermission() async {
    if (_fileOk) return;
    if (clients.any((c) => !c.disconnected)) {
      await showClientsMayNotBeChangedAlert(parent.target);
    }
    if (!await AndroidPermissionManager.check(kManageExternalStorage)) {
      final res =
          await AndroidPermissionManager.request(kManageExternalStorage);
      if (!res) {
        showToast(translate(
            'File transfer needs access to all files on this phone.'));
        return;
      }
    }
    _fileOk = await AndroidPermissionManager.check(kManageExternalStorage);
    notifyListeners();
  }

  /// M1 / M2 / R-G7 / R-S16: grant or revoke the Android AccessibilityService that injects remote
  /// input — an on-device OS-permission control, NOT a policy toggle. enable-keyboard is policy-pinned
  /// Y (R-S16) and shown READ-ONLY in the UI; the inherited enable-keyboard write here (the sibling of
  /// the dead startup write and the changeStatue write, all excised by M2) is REMOVED — it was rejected
  /// by the pin and only desynced the state. Grant -> open Accessibility settings (showInputWarnAlert);
  /// revoke -> InputService.disableSelf via the native "stop_input". _inputOk is driven by the native
  /// on_state_changed -> changeStatue("input"), so the row reflects the REAL service state — that native
  /// feedback is the re-sync the M2 note asks for, so no config re-read (the sibling asymmetry) is needed.
  toggleInput() async {
    if (clients.any((c) => !c.disconnected)) {
      await showClientsMayNotBeChangedAlert(parent.target);
    }
    if (_inputOk) {
      parent.target?.invokeMethod("stop_input");
    } else {
      if (parent.target != null) {
        /// the result of toggle-on depends on user actions in the settings page.
        /// handle result, see [ServerModel.changeStatue]
        showInputWarnAlert(parent.target!);
      }
    }
  }

  Future<bool> checkRequestNotificationPermission() async {
    debugPrint("androidVersion $androidVersion");
    if (androidVersion < 33) {
      return true;
    }
    if (await AndroidPermissionManager.check(kAndroid13Notification)) {
      debugPrint("notification permission already granted");
      return true;
    }
    var res = await AndroidPermissionManager.request(kAndroid13Notification);
    debugPrint("notification permission request result: $res");
    return res;
  }

  Future<void> _runAndroidServiceUiCommand(
    String description,
    Future<void> Function() command,
  ) async {
    try {
      await command();
    } catch (error, stackTrace) {
      debugPrintStack(
        label: '$description failed: $error',
        stackTrace: stackTrace,
      );
      showToast(translate('Failed'));
    }
  }

  /// Toggle screen sharing while keeping service and capture lifetimes distinct.
  Future<void> toggleService() =>
      _androidServiceUiState.screenSharingCommand(
                  mediaProjectionReady: mediaOk) ==
              AndroidScreenSharingCommand.stopMainService
          ? confirmStopService()
          : _startService();

  static const _startServiceDialogTag = 'start-service';

  Future<bool> _confirmServiceCommand(String text, String tag,
      {String more = ''}) async {
    final confirmed = await parent.target?.dialogManager
        .show<bool>((setState, close, context) {
      submit() => close(true);
      return CustomAlertDialog(
        title: Row(children: [
          const Icon(Icons.warning_amber_sharp,
              color: Colors.redAccent, size: 28),
          const SizedBox(width: 10),
          Text(translate("Warning")),
        ]),
        content: Text([translate(text), if (more.isNotEmpty) translate(more)]
            .join('\n\n')),
        actions: [
          dialogButton("Cancel", onPressed: close.call, isOutline: true),
          dialogButton("OK", onPressed: submit),
        ],
        onSubmit: submit,
        onCancel: close.call,
      );
    }, tag: tag);
    return confirmed == true;
  }

  /// Stops the service, and with it the listener, the capture and every incoming session.
  Future<void> confirmStopService() =>
      _runAndroidServiceUiCommand('MainService stop request', () async {
        if (await _confirmServiceCommand(
            "android_stop_service_tip", 'stop-service',
            more:
                'Nobody can connect again until somebody starts it on this device, also after a restart.')) {
          await stopService();
        }
      });

  /// One start owns its permission checks, confirmation, credential mutation and native request. A
  /// second tap cannot create a parallel dialog or permission transaction while any of those phases
  /// runs. Only a Stop ends it early.
  Future<void> _startService() => _runAndroidServiceUiCommand(
        'Screen-sharing start',
        () => _androidServiceUiState.runStart(_startScreenSharing),
      );

  Future<void> _startScreenSharing(AndroidStartAttempt attempt) async {
    await checkRequestNotificationPermission();
    if (attempt.isCancelled) return;
    // R-X6: the floating-window overlay permission request is removed — the native
    // floating window is excised, so service start no longer asks for SYSTEM_ALERT_WINDOW.
    // R-G7 (§19): the user-settable "Start on boot" toggle is removed — the controlled
    // box auto-starts on boot unconditionally (BootReceiver, re-homed on
    // RECEIVE_BOOT_COMPLETED alone, gated only on the battery-optimization exemption).
    // The battery-optimization onboarding the spec requires kept is relocated here, to the
    // service-start moment: granting it both keeps the foreground service alive under Doze
    // and lets the re-homed BootReceiver actually start the service on the next boot
    // (so the kept capability is not "left silently broken", R-G7).
    if (!await AndroidPermissionManager.check(
        kRequestIgnoreBatteryOptimizations)) {
      if (attempt.isCancelled) return;
      await AndroidPermissionManager.request(kRequestIgnoreBatteryOptimizations);
    }
    if (attempt.isCancelled) return;
    if (!await _confirmServiceCommand(
            "android_service_will_start_tip", _startServiceDialogTag) ||
        attempt.isCancelled) {
      return;
    }

    // R-S9: the same typed credential availability consumed by the native park path gates
    // the only mobile start command. The UI never fabricates a credential or service state.
    if ((isAndroid || isIOS) &&
        (await bind.mainGetCommon(key: 'permanent-password-set')) != 'true') {
      showToast(translate(
          'Please set a permanent password before starting the service.'));
      await setPasswordDialog();
      // The dialog is part of this exact UI command. Cancellation, replacement,
      // removal, or a failed/empty mutation cannot authorize a later native start.
      if ((await bind.mainGetCommon(key: 'permanent-password-set')) != 'true') {
        return;
      }
    }
    if (attempt.isCancelled) return;

    final target = parent.target;
    if (target == null) {
      throw StateError('The Android service command owner is unavailable');
    }
    target.ffiModel.updateEventListener(target.sessionId, "");
    // R-D7a/R-S11hr: this UI action only asks for fresh capture consent; the
    // granted consent starts the Service. MainService.onStartCommand remains the
    // exact JNI startup/recovery owner; Dart does not change observed running state.
    await target.invokeMethod("start_screen_sharing");

    try {
      await updateClientState();
    } catch (error, stackTrace) {
      // Client-list observation is independent from the native service lifecycle.
      debugPrintStack(
        label: 'Initial client-state refresh failed: $error',
        stackTrace: stackTrace,
      );
    }
    if (isAndroid) {
      androidUpdatekeepScreenOn();
    }
  }

  /// Stops the service without asking. A start that still waits ends with it.
  Future<void> stopService() =>
      _runAndroidServiceUiCommand('MainService stop request', () async {
        parent.target?.dialogManager.dismissByTag(_startServiceDialogTag);
        final stop = _androidServiceUiState.runStop(_stopService);
        notifyListeners();
        try {
          await stop;
        } finally {
          notifyListeners();
        }
      });

  Future<void> _stopService() async {
    unawaited(closeAll().catchError((Object error, StackTrace stackTrace) {
      debugPrintStack(
        label: 'Controlled-client close failed during MainService Stop: $error',
        stackTrace: stackTrace,
      );
    }));
    final target = parent.target;
    if (target == null) {
      throw StateError('The Android service command owner is unavailable');
    }
    // R-D7a/R-S11en: Kotlin requests Context.stopService. MainService.onDestroy owns the exact
    // listener/resource teardown.
    // Without a running service this repeats the cleanup of the last one.
    await target.invokeMethod("stop_service");
    WakelockManager.disable(_wakelockKey);
    // The page then says what is left. A slow end can still complete later.
    await _androidServiceUiState.whenEnded
        .timeout(const Duration(seconds: 10), onTimeout: () {});
  }

  changeStatue(String name, bool value) {
    debugPrint("changeStatue value $value");
    var changed = false;
    switch (name) {
      case "media":
        changed = _mediaOk != value;
        _mediaOk = value;
        break;
      case "service":
        changed = _androidServiceUiState.observeRunning(value);
        break;
      case "input":
        // M2 / R-S16: no enable-keyboard write — the key is policy-pinned Y (R-S16), so the write was
        // rejected; _inputOk simply mirrors the native AccessibilityService state (InputService.isOpen),
        // the honest single source of truth for whether remote input can actually be injected.
        changed = _inputOk != value;
        _inputOk = value;
        break;
      default:
        return;
    }
    if (changed) {
      notifyListeners();
    }
  }

  // force
  Future<void> updateClientState(
      [String? json, int? expectedClientStateRevision]) async {
    if (isTest) return;
    final requestRevision =
        expectedClientStateRevision ?? _clientStateRevision;
    final res = json ?? await bind.cmGetClientsState();
    if (_clientStateRevision != requestRevision) {
      return;
    }
    CmClientStateReconciliation reconciliation;
    try {
      reconciliation = reconcileCmClientState(_clients, res);
    } catch (e) {
      debugPrint("Rejected malformed clients state: $e");
      return;
    }

    if (reconciliation.changed) {
      _clients
        ..clear()
        ..addAll(reconciliation.clients);
      if (reconciliation.rebuildTabs) {
        tabController.state.value.tabs.clear();
        for (final client in _clients) {
          try {
            _addTab(client);
          } catch (e) {
            debugPrint("Failed to add CM client tab: $e");
          }
        }
      }
      _commitClientStateMutation();
    }
    if (desktopType == DesktopType.cm) {
      if (_clients.isEmpty) {
        // R-S11gic: the server owns this CM generation across sessions. Keep its UI hidden while
        // idle; closing the window here exits the process and defeats exact reuse.
        await hideCmWindow();
      } else if (!hideCm) {
        await showCmWindow();
      }
    }
    if (reconciliation.changed) {
      notifyListeners();
      if (isAndroid) androidUpdatekeepScreenOn();
    }
  }

  void addConnection(Map<String, dynamic> evt) {
    try {
      final client = Client.fromJson(jsonDecode(evt["client"]));
      if (client.id <= 0 || client.registryGeneration <= 0) {
        debugPrint('Rejected invalid CM client owner');
        return;
      }
      // R-A2/R-G7: approve-mode is pinned "password", so every incoming client arrives already
      // authorized (post-PAKE). There is no unauthorized / click-to-accept state to render.
      final index = _clients.indexWhere((c) => c.id == client.id);
      if (index >= 0 &&
          client.registryGeneration < _clients[index].registryGeneration) {
        return;
      }
      parent.target?.dialogManager.dismissByTag(getLoginDialogTag(client.id));
      if (index < 0) {
        _clients.add(client);
      } else {
        final current = _clients[index];
        if (client.registryGeneration == current.registryGeneration &&
            current.authorized) {
          current.privacyMode = client.privacyMode;
          _commitClientStateMutation();
          notifyListeners();
          return;
        }
        if (client.registryGeneration == current.registryGeneration) {
          current.authorized = true;
          current.privacyMode = client.privacyMode;
        } else {
          _clients.removeAt(index);
          tabController.remove(index);
          _clients.add(client);
        }
      }
      _addTab(client);
      // Mirror the native registry's retirement of every disconnected owner
      // for this peer while retaining other peers and live connections.
      retireDisconnectedCmPeerClients(
          _clients, client.peerId, tabController.remove);
      _commitClientStateMutation();
      if (desktopType == DesktopType.cm && !hideCm) {
        showCmWindow();
      }
      scrollToBottom();
      notifyListeners();
      if (isAndroid) androidUpdatekeepScreenOn();
    } catch (e) {
      debugPrint("Failed to call loginRequest,error:$e");
    }
  }

  void _addTab(Client client) {
    tabController.add(TabInfo(
        key: client.id.toString(),
        label: client.name,
        closable: false,
        onTap: () {},
        page: desktop.buildConnectionCard(client)));
    Future.delayed(Duration.zero, () async {
      if (!hideCm) windowOnTop(null);
    });
    // Only do the hidden task when on Desktop.
    if (client.authorized && isDesktop) {
      cmHiddenTimer = Timer(const Duration(seconds: 3), () {
        if (!hideCm) windowManager.minimize();
        cmHiddenTimer = null;
      });
    }
    parent.target?.chatModel
        .updateConnIdOfKey(MessageKey(client.peerId, client.id));
  }

  Future<void> handleVoiceCall(CmVoiceCallOwner owner, bool accept) async {
    try {
      if (!await bind.cmHandleIncomingVoiceCall(
          id: owner.id,
          registryGeneration: owner.registryGeneration,
          callId: owner.callId,
          accept: accept)) {
        showToast(translate('Failed'));
      }
    } catch (error) {
      debugPrint('CM voice response request failed: ${error.runtimeType}');
      showToast(translate('Failed'));
    }
  }

  showVoiceCallDialog(Client client) {
    final owner = CmVoiceCallOwner(client);
    showClientDialog(
      client,
      'Voice call',
      'Do you accept?',
      'android_new_voice_call_tip',
      () => handleVoiceCall(owner, false),
      () => handleVoiceCall(owner, true),
    );
  }

  showClientDialog(Client client, String title, String contentTitle,
      String content, VoidCallback onCancel, VoidCallback? onSubmit) {
    parent.target?.dialogManager.show((setState, close, context) {
      cancel() {
        onCancel();
        close();
      }

      submit() async {
        if (await mayGrantAfterTouch() && close()) {
          onSubmit?.call();
        }
      }

      return CustomAlertDialog(
        title:
            Row(mainAxisAlignment: MainAxisAlignment.spaceBetween, children: [
          Text(translate(title)),
          IconButton(onPressed: close, icon: const Icon(Icons.close))
        ]),
        content: Column(
          mainAxisSize: MainAxisSize.min,
          mainAxisAlignment: MainAxisAlignment.center,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(translate(contentTitle)),
            ClientInfo(client),
            Text(
              translate(content),
              style: Theme.of(globalKey.currentContext!).textTheme.bodyMedium,
            ),
          ],
        ),
        actions: [
          dialogButton("Dismiss", onPressed: cancel, isOutline: true),
          // R-G7 / R-S9 (§19): for the incoming-connection login dialog the accept
          // callback is null, so NO "Accept" button is shown — approve-mode is pinned
          // 'password', acceptance is automatic, only "Dismiss" (reject) survives.
          // A non-null onSubmit (the post-auth in-session voice-call request, a kept
          // audio capability) still renders its Accept action.
          if (onSubmit != null) dialogButton("Accept", onPressed: submit),
        ],
        // Enter binds to accept ONLY when there is an accept action — so the
        // reject-only login dialog has no Enter→accept path either (R-G7).
        onSubmit: onSubmit == null ? null : submit,
        onCancel: cancel,
      );
    }, tag: getLoginDialogTag(client.id));
  }

  scrollToBottom() {
    if (isDesktop) return;
    Future.delayed(Duration(milliseconds: 200), () {
      controller.animateTo(controller.position.maxScrollExtent,
          duration: Duration(milliseconds: 200),
          curve: Curves.fastLinearToSlowEaseIn);
    });
  }

  void onClientRemove(Map<String, dynamic> evt) {
    try {
      final id = int.parse(evt['id'] as String);
      final registryGeneration =
          int.parse(evt['registry_generation'] as String);
      final close = (evt['close'] as String) == 'true';
      final index = _clients.indexWhere((client) =>
          client.id == id &&
          client.registryGeneration == registryGeneration);
      if (index < 0) {
        return;
      }
      if (close) {
        _clients.removeAt(index);
        tabController.remove(index);
      } else {
        _clients[index].disconnected = true;
      }
      _commitClientStateMutation();
      parent.target?.dialogManager.dismissByTag(getLoginDialogTag(id));
      parent.target?.invokeMethod("cancel_notification", id);
      if (desktopType == DesktopType.cm && _clients.isEmpty) {
        hideCmWindow();
      }
      if (isAndroid) androidUpdatekeepScreenOn();
      notifyListeners();
    } catch (e) {
      debugPrint("onClientRemove failed,error:$e");
    }
  }

  Future<void> closeAll() => requestCmClientClosures(
        _clients,
        (id, generation) => bind.cmCloseConnection(
            connId: id, registryGeneration: generation));

  void _commitClientStateMutation() {
    _clientStateRevision += 1;
    parent.target?.cmFileModel.reconcileClients(_clients);
  }

  void jumpTo(int id) {
    final index = _clients.indexWhere((client) => client.id == id);
    tabController.jumpTo(index);
  }

  void updateVoiceCallState(Map<String, dynamic> evt) {
    try {
      final client = Client.fromJson(jsonDecode(evt["client"]));
      final index = _clients.indexWhere((element) =>
          element.id == client.id &&
          element.registryGeneration == client.registryGeneration);
      if (index != -1) {
        final current = _clients[index];
        final wasIncoming = current.incomingVoiceCall;
        final previousCallId = current.voiceCallId;
        if (current.inVoiceCall == client.inVoiceCall &&
            current.incomingVoiceCall == client.incomingVoiceCall &&
            current.voiceCallId == client.voiceCallId) {
          return;
        }
        current.voiceCallId = client.voiceCallId;
        current.inVoiceCall = client.inVoiceCall;
        current.incomingVoiceCall = client.incomingVoiceCall;
        _commitClientStateMutation();
        if (current.incomingVoiceCall &&
            (!wasIncoming || previousCallId != current.voiceCallId)) {
          if (isAndroid) {
            showVoiceCallDialog(current);
          } else {
            // Has incoming phone call, let's set the window on top.
            Future.delayed(Duration.zero, () {
              windowOnTop(null);
            });
          }
        }
        notifyListeners();
      }
    } catch (e) {
      debugPrint("updateVoiceCallState failed: $e");
    }
  }

  bool ownsClientGeneration(int id, int registryGeneration) => _clients.any(
      (client) =>
          client.id == id && client.registryGeneration == registryGeneration);

  void androidUpdatekeepScreenOn() async {
    if (!isAndroid) return;
    // R-D7a: keep-screen-on is hard-pinned to "during controlled" — the never / service-on modes
    // are excised, so the screen stays on exactly while a controlled session is active. (R-X6 had
    // already decoupled this from the excised floating-window gate.)
    // Bugfix: the intended predicate is "any live (non-disconnected) client". The old
    // `_clients.map((e) => !e.disconnected).isNotEmpty` discarded the filter — `.map(...).isNotEmpty`
    // is true whenever `_clients` is non-empty — so the wakelock stayed held while a
    // disconnected-but-not-yet-removed client lingered. `.any(...)` applies the predicate. This
    // matches the same `clients.any((c) => !c.disconnected)` idiom used elsewhere in this model.
    final on = _clients.any((e) => !e.disconnected);
    if (on) {
      WakelockManager.enable(_wakelockKey, isServer: true);
    } else {
      WakelockManager.disable(_wakelockKey);
    }
  }
}

enum ClientType {
  remote,
  file,
  camera,
  portForward,
  terminal,
}

class CmVoiceCallOwner {
  final int id;
  final int registryGeneration;
  final int callId;

  CmVoiceCallOwner(Client client)
      : id = client.id,
        registryGeneration = client.registryGeneration,
        callId = client.voiceCallId;
}

class Client {
  int id = 0; // client connections inner count id
  int registryGeneration = 0;
  bool authorized = false;
  bool isFileTransfer = false;
  bool isViewCamera = false;
  bool isTerminal = false;
  String portForward = "";
  String name = "";
  String peerId = ""; // peer user's id,show at app
  bool keyboard = false;
  bool clipboard = false;
  bool audio = false;
  bool file = false;
  bool privacyMode = false;
  bool disconnected = false;
  bool inVoiceCall = false;
  bool incomingVoiceCall = false;
  int voiceCallId = 0;

  RxInt unreadChatMessageCount = 0.obs;
  final RxnInt elapsedSeconds = RxnInt(0);

  Client(this.id, this.authorized, this.isFileTransfer, this.isViewCamera,
      this.name, this.peerId, this.keyboard, this.clipboard, this.audio);

  Client.fromJson(Map<String, dynamic> json) {
    id = json['id'];
    registryGeneration = json['registry_generation'];
    authorized = json['authorized'];
    final elapsed = json['elapsed_seconds'];
    if (!json.containsKey('elapsed_seconds') ||
        (elapsed != null && (elapsed is! int || elapsed < 0))) {
      throw const FormatException('invalid CM connection duration');
    }
    elapsedSeconds.value = elapsed;
    isFileTransfer = json['is_file_transfer'];
    // TODO: no entry then default.
    isViewCamera = json['is_view_camera'];
    isTerminal = json['is_terminal'] ?? false;
    portForward = json['port_forward'];
    name = json['name'];
    peerId = json['peer_id'];
    keyboard = json['keyboard'];
    clipboard = json['clipboard'];
    audio = json['audio'];
    file = json['file'];
    privacyMode = json['privacy_mode'] ?? privacyMode;
    disconnected = json['disconnected'];
    inVoiceCall = json['in_voice_call'];
    incomingVoiceCall = json['incoming_voice_call'];
    voiceCallId = json['voice_call_id'];
  }

  Map<String, dynamic> toJson() {
    final Map<String, dynamic> data = <String, dynamic>{};
    data['id'] = id;
    data['registry_generation'] = registryGeneration;
    data['authorized'] = authorized;
    data['elapsed_seconds'] = elapsedSeconds.value;
    data['is_file_transfer'] = isFileTransfer;
    data['is_view_camera'] = isViewCamera;
    data['is_terminal'] = isTerminal;
    data['port_forward'] = portForward;
    data['name'] = name;
    data['peer_id'] = peerId;
    data['keyboard'] = keyboard;
    data['clipboard'] = clipboard;
    data['audio'] = audio;
    data['file'] = file;
    data['privacy_mode'] = privacyMode;
    data['disconnected'] = disconnected;
    data['in_voice_call'] = inVoiceCall;
    data['incoming_voice_call'] = incomingVoiceCall;
    data['voice_call_id'] = voiceCallId;
    return data;
  }

  bool hasSameOwner(Client other) =>
      id == other.id && registryGeneration == other.registryGeneration;

  bool hasSameNativeState(Client other) =>
      hasSameOwner(other) &&
      authorized == other.authorized &&
      isFileTransfer == other.isFileTransfer &&
      isViewCamera == other.isViewCamera &&
      isTerminal == other.isTerminal &&
      portForward == other.portForward &&
      name == other.name &&
      peerId == other.peerId &&
      keyboard == other.keyboard &&
      clipboard == other.clipboard &&
      audio == other.audio &&
      file == other.file &&
      privacyMode == other.privacyMode &&
      disconnected == other.disconnected &&
      inVoiceCall == other.inVoiceCall &&
      incomingVoiceCall == other.incomingVoiceCall &&
      voiceCallId == other.voiceCallId;

  bool hasSameTabIdentity(Client other) =>
      hasSameOwner(other) && name == other.name && peerId == other.peerId;

  void copyNativeStateFrom(Client other) {
    id = other.id;
    registryGeneration = other.registryGeneration;
    elapsedSeconds.value = other.elapsedSeconds.value;
    authorized = other.authorized;
    isFileTransfer = other.isFileTransfer;
    isViewCamera = other.isViewCamera;
    isTerminal = other.isTerminal;
    portForward = other.portForward;
    name = other.name;
    peerId = other.peerId;
    keyboard = other.keyboard;
    clipboard = other.clipboard;
    audio = other.audio;
    file = other.file;
    privacyMode = other.privacyMode;
    disconnected = other.disconnected;
    inVoiceCall = other.inVoiceCall;
    incomingVoiceCall = other.incomingVoiceCall;
    voiceCallId = other.voiceCallId;
  }

  ClientType type_() {
    if (isFileTransfer) {
      return ClientType.file;
    } else if (isViewCamera) {
      return ClientType.camera;
    } else if (isTerminal) {
      return ClientType.terminal;
    } else if (portForward.isNotEmpty) {
      return ClientType.portForward;
    } else {
      return ClientType.remote;
    }
  }
}

String getLoginDialogTag(int id) {
  return kLoginDialogTag + id.toString();
}

showInputWarnAlert(FFI ffi) {
  ffi.dialogManager.show((setState, close, context) {
    submit() {
      AndroidPermissionManager.startAction(kActionAccessibilitySettings);
      close();
    }

    return CustomAlertDialog(
      title: Text(translate("How to get Android input permission?")),
      content: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(translate("android_input_permission_tip1")),
          const SizedBox(height: 10),
          Text(translate("android_input_permission_tip2")),
          // Android 13+ (API 33) greys out the Accessibility toggle for sideloaded apps as a
          // "Restricted setting" until the user explicitly unblocks it via App info -> (kebab)
          // menu -> "Allow restricted settings" (which requires a lock-screen credential to
          // authenticate). Without this step the [RustDesk Input] toggle simply cannot be turned
          // on, so spell it out — only on the affected platform versions.
          if (androidVersion >= 33) ...[
            const SizedBox(height: 10),
            Text(translate("android_input_permission_tip3_restricted")),
          ],
        ],
      ),
      actions: [
        dialogButton("Cancel", onPressed: close, isOutline: true),
        dialogButton("Open System Setting", onPressed: submit),
      ],
      onSubmit: submit,
      onCancel: close,
    );
  });
}

Future<void> showClientsMayNotBeChangedAlert(FFI? ffi) async {
  await ffi?.dialogManager.show((setState, close, context) {
    return CustomAlertDialog(
      title: Text(translate("Permissions")),
      content: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Text(translate("android_permission_may_not_change_tip")),
        ],
      ),
      actions: [
        dialogButton("OK", onPressed: close),
      ],
      onSubmit: close,
      onCancel: close,
    );
  });
}
