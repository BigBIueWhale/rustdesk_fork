import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_hbb/generated_bridge.dart';

/// The public ports of this computer.
class PublicPort {
  const PublicPort(this.chosen,
      {this.former, this.open, this.missing = const []});

  /// The number that an administrator has chosen.
  final int chosen;

  /// The one before it. It stays until somebody has logged in on the chosen one from the internet,
  /// because a firewall may block that.
  final int? former;

  /// Null if nobody has said it.
  final List<int>? open;

  /// While there is a former port: IPv4, IPv6 or both, with which nobody has reached the chosen one from
  /// the internet yet.
  final List<String> missing;

  bool get isOpen => open?.contains(chosen) ?? true;

  /// Null if nobody has said it.
  static PublicPort? decode(String encoded) {
    if (encoded.isEmpty) return null;
    final value = jsonDecode(encoded);
    final ports = List<int>.from(value['ports']);
    final open = value['open'];
    return PublicPort(ports.first,
        former: ports.length > 1 ? ports[1] : null,
        open: open == null ? null : List<int>.from(open),
        missing: List<String>.from(value['missing'] ?? const []));
  }

  /// Why the former port is still open. Empty if there is none.
  String explain(String Function(String) translate) => former == null
      ? ''
      : [
          aboutPort(
              translate,
              'Port {} stays open too until somebody has logged in on the new one from the internet, because a firewall may block that.',
              former),
          if (missing.isNotEmpty)
            aboutPort(translate, 'Still missing is a login over {}.',
                missing.join(', ')),
        ].join(' ');
}

/// Puts `value` into the braces of `text`. The translation takes it from there: it looks for the text with
/// empty braces, and would leave nothing of braces that are empty already.
String aboutPort(String Function(String) translate, String text, Object? value) =>
    translate(text.replaceFirst('{}', '{${value ?? ''}}'));

int? parsePort(String text) {
  final port = int.tryParse(text);
  return port != null && port >= 1 && port <= 65535 ? port : null;
}

/// Shows the public port, and changes it. The system asks for an administrator.
class PublicPortSetting extends StatefulWidget {
  const PublicPortSetting(
      {super.key,
      required this.load,
      required this.save,
      required this.translate,
      this.howToBecomeAdministrator = ''});

  final Future<PublicPort?> Function() load;

  /// Null if it is changed elsewhere, in the window for administrators.
  final Future<PublicPortChange?> Function(int port) save;
  final String Function(String) translate;

  /// Where the system does not ask by itself.
  final String howToBecomeAdministrator;

  @override
  State<PublicPortSetting> createState() => _PublicPortSettingState();
}

class _PublicPortSettingState extends State<PublicPortSetting> {
  final _controller = TextEditingController();
  PublicPort? _port;
  bool _busy = true;
  String _message = '';
  bool _failed = false;
  bool _isDenied = false;

  @override
  void initState() {
    super.initState();
    _controller.addListener(() => setState(() {}));
    _load();
  }

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    PublicPort? port;
    try {
      port = await widget.load();
    } catch (error) {
      debugPrint('The public port is not known: $error');
    }
    if (!mounted) return;
    if (port != null) _controller.text = port.chosen.toString();
    setState(() {
      _port = port;
      _busy = false;
    });
  }

  Future<void> _save(int port) async {
    setState(() {
      _busy = true;
      _message = '';
    });
    PublicPortChange? outcome = PublicPortChange.Failed;
    try {
      outcome = await widget.save(port);
    } catch (error) {
      debugPrint('The public port was not changed: $error');
    }
    if (!mounted) return;
    if (outcome == null) {
      setState(() => _busy = false);
      return;
    }
    final isSaved = switch (outcome) {
      PublicPortChange.Open ||
      PublicPortChange.Saved ||
      PublicPortChange.NoPassword =>
        true,
      _ => false,
    };
    // After a failure, the service may be gone.
    if (isSaved || outcome == PublicPortChange.Failed) await _load();
    if (!mounted) return;
    setState(() {
      _busy = false;
      _failed = !isSaved;
      _isDenied = outcome == PublicPortChange.Denied;
      _message = _about(_messageOf(outcome!), port);
    });
  }

  String _about(String text, int port) =>
      aboutPort(widget.translate, text, port);

  String _messageOf(PublicPortChange outcome) => switch (outcome) {
        PublicPortChange.Open =>
          'Port {} is open. Viewers have to add it to the address, unless it is 21118.',
        PublicPortChange.Saved => 'Port {} opens within a few seconds.',
        PublicPortChange.NoPassword =>
          'Saved. Port {} opens as soon as a password is set.',
        PublicPortChange.Taken =>
          'Not changed: another program uses port {}.',
        PublicPortChange.Refused =>
          'Not changed: the system does not open port {}.',
        PublicPortChange.Denied => 'Only an administrator can change the port.',
        PublicPortChange.Failed => 'The port could not be changed.',
      };

  @override
  Widget build(BuildContext context) {
    final port = parsePort(_controller.text);
    final current = _port;
    final former = current?.former;
    // The same number once more closes the former port.
    final canSave = !_busy &&
        current != null &&
        port != null &&
        (port != current.chosen || former != null);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(children: [
          Flexible(
              child: Text(widget.translate('Port for incoming connections'))),
          const SizedBox(width: 12),
          SizedBox(
            width: 80,
            child: TextField(
              controller: _controller,
              enabled: !_busy && _port != null,
              keyboardType: TextInputType.number,
              inputFormatters: [
                FilteringTextInputFormatter.digitsOnly,
                LengthLimitingTextInputFormatter(5),
              ],
              onSubmitted: (_) {
                if (canSave) _save(port);
              },
              decoration: const InputDecoration(isDense: true),
            ),
          ),
          const SizedBox(width: 12),
          ElevatedButton(
            onPressed: canSave ? () => _save(port) : null,
            child: Text(widget.translate('Apply')),
          ),
        ]),
        if (_busy) const LinearProgressIndicator(minHeight: 2),
        if (!_busy && _port == null)
          Text(widget.translate(
              'The service does not answer. If RustDesk was updated, close this window and open it again.')),
        if (former != null)
          Text(
              '${current!.explain(widget.translate)} '
              '${_about('To close port {} now, apply the new one once more.', former)}'),
        if (_message.isNotEmpty)
          Text(
              [
                _message,
                if (_isDenied) widget.howToBecomeAdministrator,
              ].join(' ').trim(),
              style: _failed
                  ? TextStyle(color: Theme.of(context).colorScheme.error)
                  : null),
      ],
    );
  }
}
