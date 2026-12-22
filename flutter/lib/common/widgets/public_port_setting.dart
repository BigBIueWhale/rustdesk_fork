import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_hbb/generated_bridge.dart';

/// The number that an administrator has chosen, and the port that is open. The two differ while
/// another program has the chosen one.
class PublicPort {
  const PublicPort(this.wanted, this.open);
  final int wanted;
  final int? open;

  /// Null if nobody has said it.
  static PublicPort? decode(String encoded) {
    if (encoded.isEmpty) return null;
    final value = jsonDecode(encoded);
    return PublicPort(value['wanted'] as int, value['open'] as int?);
  }
}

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
  final Future<PublicPortChange> Function(int port) save;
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
    if (port != null) _controller.text = port.wanted.toString();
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
    var outcome = PublicPortChange.Failed;
    try {
      outcome = await widget.save(port);
    } catch (error) {
      debugPrint('The public port was not changed: $error');
    }
    if (!mounted) return;
    final isSaved = outcome != PublicPortChange.Denied &&
        outcome != PublicPortChange.Failed;
    setState(() {
      _busy = false;
      if (isSaved) _port = PublicPort(port, null);
      _failed = !isSaved ||
          outcome == PublicPortChange.Taken ||
          outcome == PublicPortChange.Refused;
      _message = _messageOf(outcome).replaceAll('{}', port.toString());
    });
  }

  String _messageOf(PublicPortChange outcome) {
    final translate = widget.translate;
    return switch (outcome) {
      PublicPortChange.Open => translate(
          'Port {} is open. Viewers have to add it to the address, unless it is 21118.'),
      PublicPortChange.Taken => translate(
          'Saved, but another program uses port {}. The former port stays open until that program gives it up.'),
      PublicPortChange.Refused => translate(
          'Saved, but the system does not open port {}. The former port stays open.'),
      PublicPortChange.NoPassword =>
        translate('Saved. The port opens as soon as a password is set.'),
      PublicPortChange.Saved =>
        translate('Saved. The service uses port {} within a few seconds.'),
      PublicPortChange.Denied =>
        '${translate('Only an administrator can change the port.')} ${widget.howToBecomeAdministrator}'
            .trim(),
      PublicPortChange.Failed => translate('The port could not be changed.'),
    };
  }

  @override
  Widget build(BuildContext context) {
    final port = parsePort(_controller.text);
    final canSave = !_busy && _port != null && port != null && port != _port!.wanted;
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
          Text(widget.translate('The service does not answer.')),
        if (_message.isNotEmpty)
          Text(_message,
              style: _failed
                  ? TextStyle(color: Theme.of(context).colorScheme.error)
                  : null),
      ],
    );
  }
}
