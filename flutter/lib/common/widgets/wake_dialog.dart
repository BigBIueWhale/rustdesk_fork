import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/generated_bridge.dart';
import 'package:flutter_hbb/models/peer_model.dart';
import 'package:flutter_hbb/models/platform_model.dart';
import 'package:flutter_rust_bridge/flutter_rust_bridge.dart' show FfiException;
import 'package:get/get.dart';

/// What is known about waking a computer.
class WakeReadiness {
  const WakeReadiness(this.cards, this.isReady);

  /// How many network cards it has named while it was awake.
  final int cards;

  /// Whether one of them is set up to wake it, or null if nobody can say.
  final bool? isReady;

  static WakeReadiness decode(String encoded) {
    final value = jsonDecode(encoded);
    return WakeReadiness(value['cards'] as int, value['isReady'] as bool?);
  }
}

/// A computer that can send the packet. An empty id stands for this one.
typedef WakeHelper = ({String id, String name});

/// The saved computers, those first that are probably in the same network as the one to be woken.
class WakeHelpers {
  const WakeHelpers(this.near, this.others);

  final List<WakeHelper> near;
  final List<WakeHelper> others;

  static WakeHelpers decode(String encoded) {
    final value = jsonDecode(encoded);
    List<WakeHelper> named(String key) => [
          for (final other in value[key])
            if (Peer.fromJson(other) case final peer)
              (id: peer.id, name: wakeName(peer))
        ];
    return WakeHelpers(named('near'), named('others'));
  }
}

const _throughOption = 'wake-through';
const _connectOption = 'wake-connect';

/// An option that is empty does not exist, and nothing has been chosen then.
const _thisComputer = '.';

/// What tells computers apart: the name that the user gave, or that of the computer with its address.
String wakeName(Peer peer) => peer.alias.isNotEmpty
    ? peer.alias
    : peer.hostname.isEmpty
        ? peer.id
        : '${peer.hostname} (${peer.id})';

/// Wakes the computer of [peer], and calls [connect] when it answers, if the user wants that.
Future<void> showWakeDialog(
    Peer peer, WakeReadiness readiness, VoidCallback connect,
    {OverlayDialogManager? dialogManager}) async {
  final through =
      await bind.mainGetPeerOption(id: peer.id, key: _throughOption);
  final connects =
      await bind.mainGetPeerOption(id: peer.id, key: _connectOption) != 'N';
  // Not from the list of the window, which is empty until somebody has looked at it.
  final helpers = WakeHelpers.decode(await bind.mainWakeHelpers(id: peer.id));
  await (dialogManager ?? gFFI.dialogManager)
      .show<void>((_, close, __) => WakeDialog(
        computer: peer.id,
        name: wakeName(peer),
        readiness: readiness,
        helpers: [...helpers.near, ...helpers.others],
        suggested: helpers.near.firstOrNull?.id,
        chosen: through.isEmpty
            ? null
            : through == _thisComputer
                ? ''
                : through,
        connects: connects,
        wake: (helper, password, remember) => bind.mainWakeComputer(
            id: peer.id,
            helper: helper,
            password: password,
            remember: remember),
        answers: (byClick) =>
            bind.mainComputerAnswers(id: peer.id, byClick: byClick),
        save: (helper, connects) async {
          await mainSetPeerOption(peer.id, _throughOption,
              helper.isEmpty ? _thisComputer : helper);
          await mainSetPeerOption(
              peer.id, _connectOption, connects ? '' : 'N');
        },
        connect: connect,
        close: close,
        translate: translate,
      ));
}

class WakeDialog extends StatefulWidget {
  const WakeDialog(
      {super.key,
      required this.computer,
      required this.name,
      required this.readiness,
      required this.helpers,
      required this.suggested,
      required this.chosen,
      required this.connects,
      required this.wake,
      required this.answers,
      required this.save,
      required this.connect,
      required this.close,
      required this.translate});

  /// The address of the computer, and what the user calls it.
  final String computer;
  final String name;
  final WakeReadiness readiness;
  final List<WakeHelper> helpers;
  final String? suggested;

  /// Who sent the packet the last time. Then it goes out at once.
  final String? chosen;
  final bool connects;
  final Future<WakeAnswer> Function(
      String helper, String password, bool remember) wake;

  /// Fails if the user has to do something first, for example about a proxy
  /// that refuses the login. After a click it asks the proxy again.
  final Future<bool> Function(bool byClick) answers;
  final Future<void> Function(String helper, bool connects) save;
  final VoidCallback connect;
  final VoidCallback close;
  final String Function(String) translate;

  /// How long the dialog waits. A computer that was off needs a minute or more.
  static const patience = Duration(minutes: 2);

  @override
  State<WakeDialog> createState() => _WakeDialogState();
}

enum _Step { choose, send, wait, awake, silent }

class _WakeDialogState extends State<WakeDialog> {
  final _password = TextEditingController();
  late String _helper;
  late bool _connects;
  var _step = _Step.choose;
  Timer? _patience;
  var _asksPassword = false;
  var _remember = true;
  var _calls = 0;
  String _problem = '';

  @override
  void initState() {
    super.initState();
    final known = widget.helpers.map((helper) => helper.id);
    final wanted = widget.chosen ?? widget.suggested ?? '';
    final isKnown = wanted.isEmpty || known.contains(wanted);
    _helper = isKnown ? wanted : '';
    _connects = widget.connects;
    if (widget.chosen != null && isKnown) _wake();
  }

  @override
  void dispose() {
    _patience?.cancel();
    _password.dispose();
    super.dispose();
  }

  /// The translation takes the value from between the braces.
  String _about(String text, String value) =>
      widget.translate(text.replaceFirst('{}', '{$value}'));

  String get _helperName => widget.helpers
      .firstWhere((helper) => helper.id == _helper,
          orElse: () => (id: '', name: widget.translate('This computer')))
      .name;

  Future<void> _wake() async {
    if (_step == _Step.send || _step == _Step.wait) return;
    setState(() {
      _step = _Step.send;
      _problem = '';
      _calls = 0;
    });
    // Perhaps somebody has switched it on already.
    if (await _call(byClick: true)) return;
    var answer = const WakeAnswer(outcome: WakeOutcome.Failed, reason: '');
    try {
      answer = await widget.wake(_helper, _password.text, _remember);
    } catch (error) {
      debugPrint('The computer was not woken: $error');
    }
    if (!mounted) return;
    if (answer.outcome != WakeOutcome.Sent) {
      setState(() {
        _step = _Step.choose;
        _asksPassword = answer.outcome == WakeOutcome.PasswordNeeded;
        _problem = _problemOf(answer);
      });
      return;
    }
    await widget.save(_helper, _connects);
    if (!mounted) return;
    setState(() => _step = _Step.wait);
    _patience = Timer(
        WakeDialog.patience, () => setState(() => _step = _Step.silent));
    while (true) {
      await Future.delayed(const Duration(seconds: 2));
      if (!mounted || _step != _Step.wait || await _call()) return;
    }
  }

  /// Returns whether there is nothing left to wait for.
  Future<bool> _call({bool byClick = false}) async {
    var answers = false;
    try {
      answers = await widget.answers(byClick);
    } on FfiException catch (error) {
      _patience?.cancel();
      if (mounted) {
        setState(() {
          _step = _Step.choose;
          _problem = widget.translate(error.message.split('\n').first);
        });
      }
      return true;
    } catch (error) {
      debugPrint('The computer cannot be called: $error');
    }
    if (!mounted) return true;
    _calls++;
    if (!answers) return false;
    _patience?.cancel();
    if (_connects) {
      widget.close();
      widget.connect();
    } else {
      setState(() => _step = _Step.awake);
    }
    return true;
  }

  String _problemOf(WakeAnswer answer) => switch (answer.outcome) {
        WakeOutcome.Sent => '',
        _ when answer.reason.isNotEmpty =>
          '${widget.translate('The packet was not sent.')} ${widget.translate(answer.reason)}',
        WakeOutcome.NoCards => widget.translate(
            'It has not named its network card yet. Connect to it once while it is awake.'),
        WakeOutcome.NoNetwork =>
          _about('{} has no network that takes the packet.', _helperName),
        WakeOutcome.PasswordNeeded => _password.text.isEmpty
            ? _about('Enter the password of {}.', _helperName)
            : _about('This is not the password of {}.', _helperName),
        WakeOutcome.HelperNotReached =>
          _about('{} cannot be reached. Is it awake?', _helperName),
        WakeOutcome.HelperTooOld =>
          _about('{} needs a newer RustDesk for this.', _helperName),
        WakeOutcome.Failed => _about(
            'The packet was not sent. The log of {} may say why.', _helperName),
      };

  List<Widget> _choice() => [
        Text(widget.translate(
            'Which computer sends the packet? It has to be awake and in the same network.')),
        DropdownButton<String>(
          value: _helper,
          isExpanded: true,
          items: [
            DropdownMenuItem(
                value: '', child: Text(widget.translate('This computer'))),
            for (final helper in widget.helpers)
              DropdownMenuItem(
                  value: helper.id,
                  child: Text(helper.name, overflow: TextOverflow.ellipsis)),
          ],
          onChanged: (helper) => setState(() {
            _helper = helper ?? '';
            _asksPassword = false;
            _password.clear();
            _problem = '';
          }),
        ),
        if (_asksPassword) ...[
          TextField(
            controller: _password,
            obscureText: true,
            autofocus: true,
            decoration:
                InputDecoration(labelText: widget.translate('Password')),
            onSubmitted: (_) => _wake(),
          ),
          _checkbox('Remember password', _remember,
              (value) => setState(() => _remember = value)),
        ],
        _checkbox('Connect as soon as it answers', _connects,
            (value) => setState(() => _connects = value)),
        if (_problem.isNotEmpty)
          Text(_problem,
              style: TextStyle(color: Theme.of(context).colorScheme.error)),
      ];

  Widget _checkbox(String text, bool value, ValueChanged<bool> onChanged) =>
      CheckboxListTile(
        contentPadding: EdgeInsets.zero,
        controlAffinity: ListTileControlAffinity.leading,
        title: Text(widget.translate(text)),
        value: value,
        onChanged: (value) => onChanged(value ?? false),
      );

  List<Widget> _whatWasTried() => [
        Text(_about('{} did not answer for two minutes.', widget.name)),
        const SizedBox(height: 8),
        Text(_about('The packet was sent by: {}', _helperName)),
        Text(_about('Network cards named in it: {}',
            widget.readiness.cards.toString())),
        Text(_about('Address that was called: {}', widget.computer)),
        Text(_about('Calls: {}', _calls.toString())),
        const SizedBox(height: 8),
        Text(widget.translate(
            'Perhaps it is awake and has another address now. Or its network card is not allowed to wake it; the guide says how to change that.')),
      ];

  @override
  Widget build(BuildContext context) {
    final isBusy = _step == _Step.send || _step == _Step.wait;
    return CustomAlertDialog(
      title: Text(_about('Wake up {}', widget.name)),
      content: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        mainAxisSize: MainAxisSize.min,
        children: [
          ...switch (_step) {
            _Step.choose => _choice(),
            _Step.send => [
                Text(_about('Asking {} to send the packet…', _helperName))
              ],
            _Step.wait => [
                Text(_about('The packet was sent by: {}', _helperName)),
                Text(_about('Waiting for {}…', widget.name)),
              ],
            _Step.awake => [Text(_about('{} is awake.', widget.name))],
            _Step.silent => _whatWasTried(),
          },
          if (isBusy)
            const LinearProgressIndicator().paddingOnly(top: 8, bottom: 8),
          if (widget.readiness.isReady == false && _step != _Step.awake)
            Text(widget.translate(
                    'When it was last connected, its network card was not allowed to wake it.'))
                .paddingOnly(top: 8),
        ],
      ),
      actions: [
        dialogButton(_step == _Step.awake ? 'Close' : 'Cancel',
            onPressed: widget.close,
            isOutline: true,
            translateText: widget.translate),
        if (_step == _Step.silent)
          dialogButton('Change',
              onPressed: () => setState(() => _step = _Step.choose),
              isOutline: true,
              translateText: widget.translate),
        if (_step == _Step.choose || _step == _Step.silent)
          dialogButton(_step == _Step.silent ? 'Try again' : 'Wake up',
              onPressed: _wake, translateText: widget.translate),
      ],
      onCancel: widget.close,
    );
  }
}

/// Says on the settings page whether this computer can be woken, if its system tells that.
class WakeReadinessText extends StatefulWidget {
  const WakeReadinessText({super.key, required this.card});

  final Widget Function(String text) card;

  @override
  State<WakeReadinessText> createState() => _WakeReadinessTextState();
}

class _WakeReadinessTextState extends State<WakeReadinessText> {
  late final _readiness = bind.mainWakeReadiness(id: '');

  @override
  Widget build(BuildContext context) => FutureBuilder<String>(
        future: _readiness,
        builder: (context, data) {
          final encoded = data.data;
          final isReady =
              encoded == null ? null : WakeReadiness.decode(encoded).isReady;
          return isReady == null
              ? const Offstage()
              : widget.card(translate(isReady
                  ? 'The network card is allowed to wake this computer. Whether it does also depends on the BIOS.'
                  : 'This computer cannot be woken through the network: its network card is not allowed to. The guide says how to change that.'));
        },
      );
}
