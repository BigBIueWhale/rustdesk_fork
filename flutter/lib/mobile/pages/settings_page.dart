import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter/material.dart';
import 'package:flutter_hbb/common/widgets/setting_widgets.dart';
import 'package:flutter_hbb/common/widgets/incoming_recording_status.dart';
import 'package:flutter_hbb/common/widgets/incoming_recording_setting.dart';
import 'package:flutter_hbb/common/widgets/proxy_dialog.dart';
import 'package:flutter_hbb/desktop/pages/desktop_setting_page.dart';
import 'package:get/get.dart';
import 'package:provider/provider.dart';
import 'package:settings_ui/settings_ui.dart';
import 'package:url_launcher/url_launcher.dart';
import 'package:url_launcher/url_launcher_string.dart';

import '../../common.dart';
import '../../common/widgets/dialog.dart';
import '../../consts.dart';
import '../../models/model.dart';
import '../../models/platform_model.dart';
import '../widgets/default_option_switch.dart';
import '../widgets/dialog.dart';
import 'home_page.dart';
import 'recordings_page.dart';

class SettingsPage extends StatefulWidget implements PageShape {
  @override
  final title = translate("Settings");

  @override
  final icon = Icon(Icons.settings);

  // R-G1/R-G2/§19: the QR ScanButton is excised — its config-QR import backend is dead (R-X4/R-X6),
  // the fork generates no QR to scan (the ID-sharing QR generator is removed, R-G2), and the lone
  // surviving path (rustdesk://<addr> -> direct connect) is redundant with the connect box; the
  // scanner (camera + gallery-image + deep-link parser) is removed, not left as untrusted-input surface.
  @override
  final appBarActions = <Widget>[];

  @override
  State<SettingsPage> createState() => _SettingsState();
}

// R-G8 / §19 (de-brand): the rustdesk.com `url` const is removed with its (de-branded) uses.

// R-D7a: keep-screen-on is hard-pinned to "during controlled" — the screen stays on while a
// controlled session is active. The user-selectable never / service-on modes (the enum, the
// option mappers, and the settings radio) are excised; the behavior is fixed in server_model.

class _SettingsState extends State<SettingsPage> {
  var _showTerminalExtraKeys = false;
  var _enableAbr = false;
  var _autoRecordOutgoingSession = false;
  var _allowAutoDisconnect = false;
  var _buildDate = "";
  bool _buildDateFailed = false;
  var _autoDisconnectTimeout = "";
  var _preventSleepWhileConnected = true;
  bool _savingPreventSleep = false;
  bool _preventSleepSaveFailed = false;

  _SettingsState() {
    _enableAbr = option2bool(
        kOptionEnableAbr, bind.mainGetOptionSync(key: kOptionEnableAbr));
    _autoRecordOutgoingSession = option2bool(kOptionAllowAutoRecordOutgoing,
        bind.mainGetLocalOption(key: kOptionAllowAutoRecordOutgoing));
    _allowAutoDisconnect = option2bool(kOptionAllowAutoDisconnect,
        bind.mainGetOptionSync(key: kOptionAllowAutoDisconnect));
    _autoDisconnectTimeout =
        bind.mainGetOptionSync(key: kOptionAutoDisconnectTimeout);
    _preventSleepWhileConnected =
        mainGetLocalBoolOptionSync(kOptionKeepAwakeDuringOutgoingSessions);
    _showTerminalExtraKeys =
        mainGetLocalBoolOptionSync(kOptionEnableShowTerminalExtraKeys);
  }

  @override
  void initState() {
    super.initState();

    WidgetsBinding.instance.addPostFrameCallback((_) async {
      if (!mounted) return;
      try {
        final buildDate = await bind.mainGetBuildDate();
        if (!mounted) return;
        if (_buildDate != buildDate) {
          setState(() {
            _buildDate = buildDate;
          });
        }
      } catch (error) {
        debugPrint('Failed to read build date: $error');
        if (!mounted) return;
        setState(() {
          _buildDateFailed = true;
        });
      }
    });
  }

  Future<void> _setPreventSleepWhileConnected(bool value) async {
    if (!mounted || _savingPreventSleep || value == _preventSleepWhileConnected) {
      return;
    }
    setState(() {
      _savingPreventSleep = true;
      _preventSleepSaveFailed = false;
    });
    bool? effective;
    try {
      await bind.mainSetLocalOption(
          key: kOptionKeepAwakeDuringOutgoingSessions,
          value: bool2option(kOptionKeepAwakeDuringOutgoingSessions, value));
      if (!mounted) return;
      effective =
          mainGetLocalBoolOptionSync(kOptionKeepAwakeDuringOutgoingSessions);
    } catch (error) {
      debugPrint('Failed to save keep-awake setting: $error');
    }
    if (!mounted) return;
    final acknowledged = effective;
    setState(() {
      _savingPreventSleep = false;
      _preventSleepSaveFailed = acknowledged != value;
      if (acknowledged != null) _preventSleepWhileConnected = acknowledged;
    });
  }

  /// A refused value leaves the old one, which the dialog reports as a failure.
  Future<void> _writeAutoDisconnectTimeout(String value) async {
    // As the server reads it: 10 minutes for no value and for 0.
    int minutes(String value) {
      final parsed = int.tryParse(value) ?? 0;
      return parsed == 0 ? 10 : parsed;
    }

    if (minutes(value) > minutes(_autoDisconnectTimeout) &&
        !await mayGrantAfterTouch()) {
      return;
    }
    await bind.mainSetOption(key: kOptionAutoDisconnectTimeout, value: value);
  }

  @override
  Widget build(BuildContext context) {
    Provider.of<FfiModel>(context);
    final outgoingOnly = bind.isOutgoingOnly();
    final incomingOnly = bind.isIncomingOnly();
    final customClientSection = CustomSettingsSection(
        child: Column(
      children: [
        if (bind.isCustomClient())
          Align(
            alignment: Alignment.center,
            child: loadPowered(context),
          ),
        Align(
          alignment: Alignment.center,
          child: loadLogo(),
        )
      ],
    ));
    final List<AbstractSettingsTile> enhancementsTiles = [];
    final List<AbstractSettingsTile> shareScreenTiles = [
      SettingsTile.switchTile(
        title: Text(translate('Adaptive bitrate')),
        initialValue: _enableAbr,
        onToggle: isOptionFixed(kOptionEnableAbr)
            ? null
            : (v) async {
                await mainSetBoolOption(kOptionEnableAbr, v);
                final newValue = await mainGetBoolOption(kOptionEnableAbr);
                if (!mounted) return;
                setState(() {
                  _enableAbr = newValue;
                });
              },
      ),
      // M3 / R-G1 (§19): the "Enable recording session" toggle is REMOVED, not greyed. Its key
      // enable-record-session is policy-pinned Y (config.rs PINNED_SETTINGS), so is_option_can_save
      // rejected the write and the tile was merely disabled via isOptionFixed — the R-S12
      // "editable-but-inert" trap R-G1 forbids. The controlled side always grants it (full control,
      // R-S16), and its pinned value is shown READ-ONLY on the desktop Permissions card
      // (_PinnedPolicyToggle 'Enable recording session'), so the mobile surface is deleted here.
      SettingsTile.switchTile(
        title: Row(
            mainAxisAlignment: MainAxisAlignment.spaceBetween,
            crossAxisAlignment: CrossAxisAlignment.center,
            children: [
              Expanded(
                  child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                    Text(translate("auto_disconnect_option_tip")),
                    Offstage(
                        offstage: !_allowAutoDisconnect,
                        child: Text(
                          '${_autoDisconnectTimeout.isEmpty ? '10' : _autoDisconnectTimeout} min',
                          style: Theme.of(context).textTheme.bodySmall,
                        )),
                  ])),
              Offstage(
                  offstage: !_allowAutoDisconnect,
                  child: IconButton(
                      padding: EdgeInsets.zero,
                      icon: Icon(
                        Icons.edit,
                        size: 20,
                      ),
                      onPressed: isOptionFixed(kOptionAutoDisconnectTimeout)
                          ? null
                          : () async {
                              final timeout = await changeAutoDisconnectTimeout(
                                  _autoDisconnectTimeout,
                                  writeTimeout: _writeAutoDisconnectTimeout);
                              if (!mounted) return;
                              setState(() {
                                _autoDisconnectTimeout = timeout;
                              });
                            }))
            ]),
        initialValue: _allowAutoDisconnect,
        onToggle: isOptionFixed(kOptionAllowAutoDisconnect)
            ? null
            : (_) async {
                // Without it an idle peer stays connected.
                if (_allowAutoDisconnect && !await mayGrantAfterTouch()) return;
                String value = bool2option(
                    kOptionAllowAutoDisconnect, !_allowAutoDisconnect);
                await mainSetOption(kOptionAllowAutoDisconnect, value);
                final effective =
                    await mainGetBoolOption(kOptionAllowAutoDisconnect);
                if (!mounted) return;
                setState(() {
                  _allowAutoDisconnect = effective;
                });
              },
      )
    ];
    // R-G7 (§19): the user-settable "Start on boot" toggle is removed — the hardened
    // controlled box has no runtime knobs (R-D2). Boot-start is re-homed unconditionally in
    // the native BootReceiver (RECEIVE_BOOT_COMPLETED alone, gated only on the battery-opt
    // exemption requested at service-start, server_model.toggleService), so the kept
    // auto-start capability is not left silently broken.

    enhancementsTiles.add(
      SettingsTile.switchTile(
        initialValue: _showTerminalExtraKeys,
        title: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
          Text(translate('Show terminal extra keys')),
        ]),
        onToggle: (bool v) async {
          if (!await mainSetLocalBoolOption(kOptionEnableShowTerminalExtraKeys, v) ||
              !mounted) return;
          final newValue =
              mainGetLocalBoolOptionSync(kOptionEnableShowTerminalExtraKeys);
          setState(() {
            _showTerminalExtraKeys = newValue;
          });
        },
      ),
    );

    // R-X6: the "Floating window" switch is removed (the native FloatingWindowService /
    // SYSTEM_ALERT_WINDOW is excised). R-D7a: the "Keep screen on" radio is removed too — it is
    // hard-pinned to "during controlled" (the screen stays on while a controlled session is
    // active), so there is no enhancement toggle to show; the behavior lives in server_model.

    final disabledSettings = bind.isDisableSettings();
    final hideSecuritySettings =
        bind.mainGetBuildinOption(key: kOptionHideSecuritySetting) == 'Y';
    final settings = SettingsList(
      sections: [
        customClientSection,
        SettingsSection(title: Text(translate("Settings")), tiles: [
          // R-G4 / R-SV6a / §18: the account-bound "Deploy" tile and bridge ABI are excised.
          // R-D5: the "Disable UDP" toggle is removed — the KCP-UDP transport is excised, so
          // there is no UDP to disable (this fork is direct TCP only).
          if (!incomingOnly)
            SettingsTile(
                title: Text(translate('Proxy')),
                description: const ProxySetting(),
                leading: const Icon(Icons.alt_route)),
          SettingsTile(
              title: Text(translate('Language')),
              leading: Icon(Icons.translate),
              onPressed: (context) {
                showLanguageSettings(gFFI.dialogManager);
              }),
          SettingsTile(
            title: Text(translate(
                Theme.of(context).brightness == Brightness.light
                    ? 'Light Theme'
                    : 'Dark Theme')),
            leading: Icon(Theme.of(context).brightness == Brightness.light
                ? Icons.dark_mode
                : Icons.light_mode),
            onPressed: (context) {
              showThemeSettings(gFFI.dialogManager);
            },
          ),
          if (!incomingOnly)
            SettingsTile.switchTile(
              title: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                mainAxisSize: MainAxisSize.min,
                children: [
                  Text(translate('keep-awake-during-outgoing-sessions-label')),
                  if (_savingPreventSleep)
                    const LinearProgressIndicator(minHeight: 2),
                  if (_preventSleepSaveFailed) Text(translate('Failed')),
                ],
              ),
              initialValue: _preventSleepWhileConnected,
              enabled: !_savingPreventSleep,
              onToggle:
                  _savingPreventSleep ? null : _setPreventSleepWhileConnected,
            ),
        ]),
        // R-R2b / R-G1 (§19): no "Hardware Codec" section — hwcodec/vram AND mediacodec (Android's
        // hardware codec) are compiled out of every build, and AV1/libaom is runtime-quarantined, so the toggle was
        // a dead/editable-but-inert control (R-G1).
        if (isAndroid)
          SettingsSection(
            title: Text(translate("Recording")),
            tiles: [
              if (!outgoingOnly)
                SettingsTile(
                  title: AnimatedBuilder(
                    animation: gFFI.serverModel,
                    builder: (context, _) => IncomingRecordingStatusView(
                      status: gFFI.serverModel.incomingRecordingStatus,
                      translate: translate,
                    ),
                  ),
                ),
              if (!outgoingOnly)
                SettingsTile(
                  title: IncomingRecordingSettingView(
                    model: gFFI.serverModel.incomingRecordingSetting,
                    translate: translate,
                    fixed: isOptionFixed(kOptionAllowAutoRecordIncoming),
                  ),
                  description: Text(translate(
                      'After a restart, sessions are recorded only once somebody has unlocked this device.')),
                ),
              if (!incomingOnly)
                SettingsTile.switchTile(
                  title:
                      Text(translate('Automatically record outgoing sessions')),
                  initialValue: _autoRecordOutgoingSession,
                  onToggle: isOptionFixed(kOptionAllowAutoRecordOutgoing)
                      ? null
                      : (v) async {
                          if (!await mainSetLocalBoolOption(
                                  kOptionAllowAutoRecordOutgoing, v) ||
                              !mounted) return;
                          final newValue = option2bool(
                              kOptionAllowAutoRecordOutgoing,
                              bind.mainGetLocalOption(
                                  key: kOptionAllowAutoRecordOutgoing));
                          setState(() {
                            _autoRecordOutgoingSession = newValue;
                          });
                        },
                ),
              SettingsTile(
                title: Text(translate('Recordings')),
                description: Text(translate(
                    'Save a copy of a recording, or delete it. Android deletes all of them together with RustDesk.')),
                onPressed: (context) => Navigator.push(
                    context,
                    MaterialPageRoute(
                        builder: (_) => const RecordingsPage())),
              ),
            ],
          ),
        // R-X7 / §18: the '2FA' settings section is removed — 2FA is excised (pinned-off-dead).
        if (isAndroid &&
            !disabledSettings &&
            !outgoingOnly &&
            !hideSecuritySettings)
          SettingsSection(
            title: Text(translate("Share screen")),
            tiles: shareScreenTiles,
          ),
        if (!bind.isIncomingOnly()) defaultDisplaySection(),
        if (isAndroid &&
            !disabledSettings &&
            !outgoingOnly &&
            !hideSecuritySettings)
          SettingsSection(
            title: Text(translate("Enhancements")),
            tiles: enhancementsTiles,
          ),
        SettingsSection(
          title: Text(translate("About")),
          tiles: [
            // R-G8 / §19 (de-brand): the version row no longer links to / shows rustdesk.com.
            SettingsTile(
                title: Text('${translate('Version')}: $version'),
                leading: Icon(Icons.info)),
            SettingsTile(
                title: Text(translate("Build Date")),
                value: Padding(
                  padding: EdgeInsets.symmetric(vertical: 8),
                  child: Text(_buildDateFailed ? translate('Failed') : _buildDate),
                ),
                leading: Icon(Icons.query_builder)),
            // R-G8 / §19 (de-brand): no "Privacy Statement" link to rustdesk.com — a sovereign
            // fork advertises no upstream privacy policy.
            SettingsTile(
                title: const Text('RustDesk Hardened Fork'),
                description: const SelectableText(kLicenseAndSource),
                leading: const Icon(Icons.gavel)),
            SettingsTile(
                title: Text(MaterialLocalizations.of(context)
                    .viewLicensesButtonLabel),
                leading: const Icon(Icons.description_outlined),
                trailing: const Icon(Icons.arrow_forward_ios),
                onPressed: (context) => showLicensePage(
                    context: context,
                    applicationName: 'RustDesk Hardened Fork',
                    applicationVersion: version)),
          ],
        ),
      ],
    );
    return settings;
  }

  defaultDisplaySection() {
    return SettingsSection(
      title: Text(translate("Display Settings")),
      tiles: [
        SettingsTile(
            title: Text(translate('Display Settings')),
            leading: Icon(Icons.desktop_windows_outlined),
            trailing: Icon(Icons.arrow_forward_ios),
            onPressed: (context) {
              Navigator.push(context, MaterialPageRoute(builder: (context) {
                return _DisplayPage();
              }));
            })
      ],
    );
  }
}

void showLanguageSettings(OverlayDialogManager dialogManager) async {
  try {
    final langs = json.decode(await bind.mainGetLangs()) as List<dynamic>;
    var lang = bind.mainGetLocalOption(key: kCommConfKeyLang);
    dialogManager.show((setState, close, context) {
      setLang(v) async {
        if (lang != v) {
          if (!await mainSetLocalOption(kCommConfKeyLang, v) ||
              !context.mounted) return;
          setState(() {
            lang = bind.mainGetLocalOption(key: kCommConfKeyLang);
          });
          HomePage.homeKey.currentState?.refreshPages();
          Future.delayed(Duration(milliseconds: 200), close);
        }
      }

      final isOptFixed = isOptionFixed(kCommConfKeyLang);
      return CustomAlertDialog(
        content: Column(
          children: [
                getRadio(Text(translate('Default')), defaultOptionLang, lang,
                    isOptFixed ? null : setLang),
                Divider(color: MyTheme.border),
              ] +
              langs.map((e) {
                final key = e[0] as String;
                final name = e[1] as String;
                return getRadio(Text(translate(name)), key, lang,
                    isOptFixed ? null : setLang);
              }).toList(),
        ),
      );
    }, backDismiss: true, clickMaskDismiss: true);
  } catch (e) {
    //
  }
}

void showThemeSettings(OverlayDialogManager dialogManager) async {
  var themeMode = MyTheme.getThemeModePreference();
  var saving = false;
  var failed = false;

  dialogManager.show((setState, close, context) {
    setTheme(ThemeMode? value) async {
      if (value == null ||
          saving ||
          !close.isCurrent ||
          !context.mounted ||
          isOptionFixed(kCommConfKeyTheme) ||
          (!failed && themeMode == value)) {
        return;
      }
      setState(() {
        saving = true;
        failed = false;
      });
      try {
        final saved = await MyTheme.changeDarkMode(value);
        if (!close.isCurrent || !context.mounted) return;
        if (!saved) {
          setState(() => failed = true);
          return;
        }
        setState(() {
          themeMode = MyTheme.getThemeModePreference();
        });
        await Future<void>.delayed(const Duration(milliseconds: 200));
        if (context.mounted) close();
      } catch (error) {
        debugPrint('Failed to change theme: $error');
        if (close.isCurrent && context.mounted) setState(() => failed = true);
      } finally {
        saving = false;
        if (close.isCurrent && context.mounted) setState(() {});
      }
    }

    final enabled = !saving && !isOptionFixed(kCommConfKeyTheme);
    return CustomAlertDialog(
      content: Column(children: [
        getRadio(Text(translate('Light')), ThemeMode.light, themeMode,
            enabled ? setTheme : null),
        getRadio(Text(translate('Dark')), ThemeMode.dark, themeMode,
            enabled ? setTheme : null),
        getRadio(Text(translate('Follow System')), ThemeMode.system, themeMode,
            enabled ? setTheme : null),
        if (failed)
          Text(translate('Failed'),
              style: TextStyle(color: Theme.of(context).colorScheme.error)),
      ]),
    );
  }, backDismiss: true, clickMaskDismiss: true);
}

class _DisplayPage extends StatefulWidget {
  const _DisplayPage();

  @override
  State<_DisplayPage> createState() => __DisplayPageState();
}

class __DisplayPageState extends State<_DisplayPage> {
  Future<String?> _saveDefaultOption(String key, String value) async {
    if (!mounted) return null;
    final effective = await saveUserDefaultOption(key, value);
    if (mounted) setState(() {});
    return effective;
  }

  @override
  Widget build(BuildContext context) {
    // R-R2b / R-G1 (§19): the H264/H265 hardware-decode radios are removed, not hidden. They only
    // rendered when mainSupportedHwdecodings() reported h264/h265 support, but hwcodec/vram/ffmpeg-HW
    // and Android mediacodec are compiled out of every build, and AV1 is source-quarantined by
    // policy, so scrap's
    // supported_decodings() leaves ability_h264/ability_h265 at 0 and the map was always
    // {"h264":false,"h265":false} — the radios only ever rendered nothing (hidden ≠ removed, the R-G1
    // trap the desktop Default-Codec card excised symmetrically at 15778fc). Only the supported
    // software vpx codecs remain.
    var codecList = [
      _RadioEntry('Auto', 'auto'),
      _RadioEntry('VP8', 'vp8'),
      _RadioEntry('VP9', 'vp9'),
    ];
    RxBool showCustomImageQuality = false.obs;
    return Scaffold(
      appBar: AppBar(
        leading: IconButton(
            onPressed: () => Navigator.pop(context),
            icon: Icon(Icons.arrow_back_ios)),
        title: Text(translate('Display Settings')),
        centerTitle: true,
      ),
      body: SettingsList(sections: [
        SettingsSection(
          tiles: [
            _getPopupDialogRadioEntry(
              title: 'Default View Style',
              list: [
                _RadioEntry('Scale original', kRemoteViewStyleOriginal),
                _RadioEntry('Scale adaptive', kRemoteViewStyleAdaptive)
              ],
              getter: () =>
                  bind.mainGetUserDefaultOption(key: kOptionViewStyle),
              asyncSetter: isOptionFixed(kOptionViewStyle)
                  ? null
                  : (value) async {
                      return _saveDefaultOption(kOptionViewStyle, value);
                    },
            ),
            _getPopupDialogRadioEntry(
              title: 'Default Image Quality',
              list: [
                _RadioEntry('Good image quality', kRemoteImageQualityBest),
                _RadioEntry('Balanced', kRemoteImageQualityBalanced),
                _RadioEntry('Optimize reaction time', kRemoteImageQualityLow),
                _RadioEntry('Custom', kRemoteImageQualityCustom),
              ],
              getter: () {
                final v =
                    bind.mainGetUserDefaultOption(key: kOptionImageQuality);
                showCustomImageQuality.value = v == kRemoteImageQualityCustom;
                return v;
              },
              asyncSetter: isOptionFixed(kOptionImageQuality)
                  ? null
                  : (value) async {
                      final effective =
                          await _saveDefaultOption(kOptionImageQuality, value);
                      if (mounted && effective != null) {
                        showCustomImageQuality.value =
                            effective == kRemoteImageQualityCustom;
                      }
                      return effective;
                    },
              tail: customImageQualitySetting(saveOption: _saveDefaultOption),
              showTail: showCustomImageQuality,
              notCloseValue: kRemoteImageQualityCustom,
            ),
            _getPopupDialogRadioEntry(
              title: 'Default Codec',
              list: codecList,
              getter: () =>
                  bind.mainGetUserDefaultOption(key: kOptionCodecPreference),
              asyncSetter: isOptionFixed(kOptionCodecPreference)
                  ? null
                  : (value) async {
                      return _saveDefaultOption(kOptionCodecPreference, value);
                    },
            ),
          ],
        ),
        SettingsSection(
          title: Text(translate('Other Default Options')),
          tiles:
              otherDefaultSettings().map((e) => otherRow(e.$1, e.$2)).toList(),
        ),
      ]),
    );
  }

  AbstractSettingsTile otherRow(String label, String key) {
    return CustomSettingsTile(child: DefaultOptionSwitch(
      optionKey: key,
      label: translate(label),
      value: bind.mainGetUserDefaultOption(key: key),
      falseValue: key == kOptionEnableFileCopyPaste ? 'N' : defaultOptionNo,
      enabled: !isOptionFixed(key),
      saveOption: _saveDefaultOption,
      failureText: translate('Failed'),
    ));
  }
}

class _RadioEntry {
  final String label;
  final String value;
  _RadioEntry(this.label, this.value);
}

typedef _RadioEntryGetter = String Function();
typedef _RadioEntrySetter = Future<String?> Function(String);

SettingsTile _getPopupDialogRadioEntry({
  required String title,
  required List<_RadioEntry> list,
  required _RadioEntryGetter getter,
  required _RadioEntrySetter? asyncSetter,
  Widget? tail,
  RxBool? showTail,
  String? notCloseValue,
}) {
  RxString groupValue = ''.obs;
  RxString valueText = ''.obs;

  init() {
    groupValue.value = getter();
    final e = list.firstWhereOrNull((e) => e.value == groupValue.value);
    if (e != null) {
      valueText.value = e.label;
    }
  }

  init();

  void showDialog() async {
    bool pending = false;
    gFFI.dialogManager.show((setState, close, context) {
      final onChanged = asyncSetter == null
          ? null
          : (String? value) async {
              if (value == null || !context.mounted || pending) return;
              pending = true;
              try {
                final effective = await asyncSetter(value);
                if (!context.mounted || effective == null) return;
                init();
                if (effective != notCloseValue) {
                  close();
                }
              } finally {
                pending = false;
              }
            };

      return CustomAlertDialog(
          content: Obx(
        () => Column(children: [
          ...list
              .map((e) => getRadio(Text(translate(e.label)), e.value,
                  groupValue.value, onChanged))
              .toList(),
          Offstage(
            offstage:
                !(tail != null && showTail != null && showTail.value == true),
            child: tail,
          ),
        ]),
      ));
    }, backDismiss: true, clickMaskDismiss: true);
  }

  return SettingsTile(
    title: Text(translate(title)),
    onPressed: asyncSetter == null ? null : (context) => showDialog(),
    value: Padding(
      padding: EdgeInsets.symmetric(vertical: 8),
      child: Obx(() => Text(translate(valueText.value))),
    ),
  );
}
