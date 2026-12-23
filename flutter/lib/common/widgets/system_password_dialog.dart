import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/common/widgets/dialog.dart' show PasswordWidget;
import 'package:flutter_hbb/desktop/widgets/viewer_file_card.dart'
    show viewerFileState;
import 'package:flutter_hbb/models/platform_model.dart';
import 'package:flutter_rust_bridge/flutter_rust_bridge.dart' show FfiException;

/// Never the password: no error of ours contains it.
String _reasonOf(Object error) =>
    error is FfiException ? error.message.split('\n').first : 'Failed';

/// Types the password of an account on the remote computer, once or also saved for the next click.
class SystemPasswordDialog extends StatefulWidget {
  const SystemPasswordDialog({
    super.key,
    required this.isSaved,
    required this.type,
    required this.delete,
    required this.close,
    this.reason = '',
    this.canSave = true,
    this.translateText,
  });

  final Future<bool> Function() isSaved;
  final Future<void> Function(String password, bool save) type;
  final Future<void> Function() delete;
  final DialogClose close;

  /// Why the saved one was not typed.
  final String reason;

  /// The viewer in a single file saves none.
  final bool canSave;
  final String Function(String text)? translateText;

  @override
  State<SystemPasswordDialog> createState() => _SystemPasswordDialogState();
}

class _SystemPasswordDialogState extends State<SystemPasswordDialog> {
  final _password = TextEditingController();
  bool _save = false;
  bool _isSaved = false;
  bool _working = false;
  late String _failure = widget.reason;

  String _translate(String text) =>
      widget.translateText?.call(text) ?? translate(text);

  @override
  void initState() {
    super.initState();
    _look();
  }

  @override
  void dispose() {
    _password.dispose();
    super.dispose();
  }

  Future<void> _look() async {
    try {
      final isSaved = await widget.isSaved();
      if (mounted) setState(() => _isSaved = isSaved);
    } catch (_) {
      // Without the settings of the computer, one can still be typed.
    }
  }

  Future<void> _do(Future<void> Function() action) async {
    if (_working) return;
    setState(() {
      _working = true;
      _failure = '';
    });
    try {
      await action();
      if (mounted) widget.close();
    } catch (error) {
      if (!mounted) return;
      setState(() {
        _working = false;
        _failure = _reasonOf(error);
      });
    }
  }

  void _submit() {
    if (_password.text.isNotEmpty) {
      _do(() => widget.type(_password.text, _save));
    }
  }

  @override
  Widget build(BuildContext context) {
    final small = Theme.of(context).textTheme.bodySmall;
    return CustomAlertDialog(
      title: Text(_translate('Password of the remote system')),
      content: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(_translate(
              'It is typed where the cursor is on the remote computer. Click into the field for the password there first, and press Enter yourself.')),
          const SizedBox(height: 12),
          PasswordWidget(
            controller: _password,
            translateText: widget.translateText,
            onSubmitted: _working ? null : (_) => _submit(),
          ),
          if (widget.canSave)
            CheckboxListTile(
            contentPadding: EdgeInsets.zero,
            dense: true,
            controlAffinity: ListTileControlAffinity.leading,
            title: Text(_translate('Save it, and type it with one click from now on')),
            subtitle: Text(
                _translate(
                    'It lies encrypted on this computer, but every program that runs under your account here can read it.'),
                style: small),
            value: _save,
            onChanged:
                _working ? null : (save) => setState(() => _save = save ?? false),
          ),
          if (_isSaved)
            Row(children: [
              Expanded(
                  child: Text(
                      _translate('One is saved for this computer.'),
                      style: small)),
              TextButton(
                  onPressed: _working ? null : () => _do(widget.delete),
                  child: Text(_translate('Delete'))),
            ]),
          if (_failure.isNotEmpty)
            Text(_translate(_failure),
                style: TextStyle(color: Theme.of(context).colorScheme.error)),
        ],
      ),
      actions: [
        dialogButton('Cancel',
            onPressed: _working ? null : () => widget.close(),
            isOutline: true,
            translateText: _translate),
        dialogButton('Type it',
            onPressed: _working ? null : _submit, translateText: _translate),
      ],
      onSubmit: _working ? null : _submit,
      onCancel: _working ? null : () => widget.close(),
    );
  }
}

void showSystemPasswordDialog(
    SessionID sessionId, OverlayDialogManager dialogManager,
    {String reason = ''}) {
  dialogManager.show(
      (setState, close, context) => SystemPasswordDialog(
            isSaved: () => bind.sessionHasSystemPassword(sessionId: sessionId),
            type: (password, save) => bind.sessionTypeSystemPassword(
                sessionId: sessionId, password: password, save: save),
            delete: () => bind.sessionDeleteSystemPassword(sessionId: sessionId),
            close: close,
            reason: reason,
            canSave: isWeb || viewerFileState().isEmpty,
          ),
      tag: 'system-password-$sessionId');
}

/// The click that types the saved one. Without one, it asks.
Future<void> typeSystemPassword(
    SessionID sessionId, OverlayDialogManager dialogManager) async {
  var reason = '';
  try {
    if (await bind.sessionTypeSavedSystemPassword(sessionId: sessionId)) return;
  } catch (error) {
    reason = _reasonOf(error);
  }
  showSystemPasswordDialog(sessionId, dialogManager, reason: reason);
}
