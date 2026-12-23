import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/generated_bridge.dart'
    if (dart.library.html) 'package:flutter_hbb/web/bridge.dart' show ProxyChoice;
import 'package:flutter_hbb/models/platform_model.dart';
import 'package:flutter_rust_bridge/flutter_rust_bridge.dart' show FfiException;

const kDirectConnection = 'Without a proxy';
const _enterPasswordAgain =
    'Enter the password again. Without one, press OK once more.';
const _schemes = {'SOCKS5': 'socks5://', 'HTTP CONNECT': 'http://'};

/// Which proxy the connections of this viewer take. Only the user chooses one, here.
class ProxyDialog extends StatefulWidget {
  const ProxyDialog({
    super.key,
    required this.current,
    required this.save,
    required this.close,
    this.translateText,
  });

  final ProxyChoice current;

  /// Without a password, the saved one stays.
  final Future<void> Function(String address, String user, String? password) save;
  final DialogClose close;
  final String Function(String text)? translateText;

  @override
  State<ProxyDialog> createState() => _ProxyDialogState();
}

class _ProxyDialogState extends State<ProxyDialog> {
  String? _kind;
  final _address = TextEditingController();
  late final _user = TextEditingController(text: widget.current.user);
  final _password = TextEditingController();
  bool _saving = false;

  /// The saved password is only for the former address and user name. If these
  /// change once more, they may be the former ones again.
  bool _wasAskedForPassword = false;
  void _forgetQuestion([_]) => _wasAskedForPassword = false;
  String _failure = '';

  String _translate(String text) =>
      widget.translateText?.call(text) ?? translate(text);

  @override
  void initState() {
    super.initState();
    for (final MapEntry(key: name, value: scheme) in _schemes.entries) {
      if (widget.current.address.startsWith(scheme)) {
        _kind = name;
        _address.text = widget.current.address.substring(scheme.length);
      }
    }
  }

  @override
  void dispose() {
    _address.dispose();
    _user.dispose();
    _password.dispose();
    super.dispose();
  }

  Future<void> _save() async {
    if (_saving) return;
    setState(() {
      _saving = true;
      _failure = '';
    });
    final address = _kind == null ? '' : '${_schemes[_kind]}${_address.text.trim()}';
    final user = _user.text.trim();
    // An empty field leaves the saved one, unless there is no user any more who could have one.
    final password =
        _password.text.isEmpty && user.isNotEmpty && !_wasAskedForPassword
            ? null
            : _password.text;
    try {
      await widget.save(address, user, password);
      if (mounted) widget.close();
    } catch (error) {
      if (!mounted) return;
      setState(() {
        _saving = false;
        _failure = error is FfiException ? error.message.split('\n').first : 'Failed';
        _wasAskedForPassword = _failure == _enterPasswordAgain;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final small = Theme.of(context).textTheme.bodySmall;
    return CustomAlertDialog(
      title: Text(_translate('Proxy')),
      content: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          for (final name in [null, ..._schemes.keys])
            RadioListTile<String?>(
              contentPadding: EdgeInsets.zero,
              dense: true,
              title: Text(_translate(name ?? kDirectConnection)),
              value: name,
              groupValue: _kind,
              onChanged: _saving
                  ? null
                  : (kind) => setState(() {
                        _kind = kind;
                        _forgetQuestion();
                      }),
            ),
          if (_kind != null) ...[
            TextField(
              controller: _address,
              onChanged: _forgetQuestion,
              decoration: InputDecoration(
                  labelText: _translate('Address of the proxy'),
                  hintText: _kind == 'SOCKS5' ? 'proxy.example:1080' : 'proxy.example:3128'),
            ),
            TextField(
              controller: _user,
              onChanged: _forgetQuestion,
              decoration: InputDecoration(
                  labelText: _translate('User name, if the proxy wants one')),
            ),
            TextField(
              controller: _password,
              obscureText: true,
              enableSuggestions: false,
              autocorrect: false,
              decoration: InputDecoration(
                  labelText: _translate('Password'),
                  helperText: widget.current.hasPassword
                      ? _translate('Leave it empty to keep the saved one')
                      : null),
            ),
            const SizedBox(height: 8),
            Text(
                _translate(
                    'All connections from here to other computers go through the proxy, also those in your own network. If it does not work, there is no connection. It sees the addresses, but nothing of the sessions. The user name and password for it are sent to it unencrypted. In a foreign network, somebody can pose as the proxy and gets them, also when RustDesk looks for a computer again by itself.'),
                style: small),
          ],
          if (_failure.isNotEmpty)
            Text(_translate(_failure),
                style: TextStyle(color: Theme.of(context).colorScheme.error)),
        ],
      ),
      actions: [
        dialogButton('Cancel',
            onPressed: _saving ? null : () => widget.close(),
            isOutline: true,
            translateText: _translate),
        dialogButton('OK',
            onPressed: _saving ? null : _save, translateText: _translate),
      ],
      onSubmit: _saving ? null : _save,
      onCancel: _saving ? null : () => widget.close(),
    );
  }
}

/// The present choice, and a way to change it.
class ProxySetting extends StatefulWidget {
  const ProxySetting({super.key});

  @override
  State<ProxySetting> createState() => _ProxySettingState();
}

class _ProxySettingState extends State<ProxySetting> {
  late Future<ProxyChoice> _choice = bind.mainGetProxy();

  Future<void> _change(ProxyChoice current) async {
    await gFFI.dialogManager.show((setState, close, context) => ProxyDialog(
          current: current,
          save: (address, user, password) => bind.mainSetProxy(
              address: address, user: user, password: password),
          close: close,
        ));
    if (mounted) setState(() => _choice = bind.mainGetProxy());
  }

  @override
  Widget build(BuildContext context) => FutureBuilder<ProxyChoice>(
      future: _choice,
      builder: (context, snapshot) {
        final error = snapshot.error;
        final choice = snapshot.data ??
            (error == null
                ? null
                : const ProxyChoice(address: '', user: '', hasPassword: false));
        if (choice == null) return const SizedBox(height: 40);
        return Row(children: [
          Expanded(
              child: Text(error is FfiException
                  ? translate(error.message.split('\n').first)
                  : choice.address.isEmpty
                      ? translate(kDirectConnection)
                      : choice.address)),
          OutlinedButton(
              onPressed: () => _change(choice),
              child: Text(translate('Change'))),
        ]);
      });
}

/// A tunnel is open, but the proxy refuses the login, or its settings cannot be
/// used. Every connection of a program reports it, and one message is enough.
void showProxyRefusal(
    SessionID sessionId, String reason, OverlayDialogManager dialogManager) {
  final tag = 'proxy-refusal-$sessionId';
  if (dialogManager.existing(tag)) return;
  dialogManager.show(
      (setState, close, context) => CustomAlertDialog(
            title: Text(translate('Proxy')),
            content: SelectableText(translate(reason)),
            actions: [
              dialogButton('Close', onPressed: close, isOutline: true),
              dialogButton('Try again', onPressed: () {
                if (close()) bind.mainTryProxyAgain();
              }),
            ],
            onCancel: close.call,
          ),
      tag: tag);
}
