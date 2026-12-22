import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/common/widgets/custom_password.dart';
import 'package:flutter_hbb/common/widgets/password_text_field.dart';
import 'package:flutter_hbb/generated_bridge.dart'
    if (dart.library.html) 'package:flutter_hbb/web/bridge.dart'
    show PasswordMutationOutcome;
import 'package:get/get.dart';

typedef PermanentPasswordWriter = Future<PasswordMutationOutcome> Function(
    String password);

class PermanentPasswordMutation {
  PermanentPasswordMutation._({
    required this.result,
  });

  final Future<PasswordMutationOutcome> result;
  Object? _dialogOwner;

  void _claim(Object dialogOwner) {
    _dialogOwner = dialogOwner;
  }

  void _release(Object dialogOwner) {
    if (identical(_dialogOwner, dialogOwner)) {
      _dialogOwner = null;
    }
  }

  bool _isOwnedBy(Object dialogOwner) => identical(_dialogOwner, dialogOwner);
}

/// Retains the one native password write across dialog/Activity replacement.
/// A replacement dialog observes that exact write instead of starting another
/// one; the coordinator retains only the operation future, never the password
/// itself.
class PermanentPasswordMutationCoordinator {
  PermanentPasswordMutation? _active;

  PermanentPasswordMutation? claimActive(Object dialogOwner) {
    final active = _active;
    active?._claim(dialogOwner);
    return active;
  }

  PermanentPasswordMutation begin({
    required Object dialogOwner,
    required String password,
    required PermanentPasswordWriter writePassword,
  }) {
    final active = _active;
    if (active != null) {
      active._claim(dialogOwner);
      return active;
    }

    final mutation = PermanentPasswordMutation._(
      result:
          Future<PasswordMutationOutcome>.sync(() => writePassword(password)),
    );
    mutation._claim(dialogOwner);
    _active = mutation;
    return mutation;
  }

  void release(
    PermanentPasswordMutation mutation,
    Object dialogOwner,
  ) {
    mutation._release(dialogOwner);
  }

  bool consume(
    PermanentPasswordMutation mutation,
    Object dialogOwner,
  ) {
    if (!identical(_active, mutation) || !mutation._isOwnedBy(dialogOwner)) {
      return false;
    }
    mutation._release(dialogOwner);
    _active = null;
    return true;
  }

  bool isOwnedBy(
    PermanentPasswordMutation mutation,
    Object dialogOwner,
  ) =>
      mutation._isOwnedBy(dialogOwner);
}

class _PasswordRule {
  const _PasswordRule(this.validate, this.label);

  final bool Function(String value) validate;
  final String label;
}

/// Owns one permanent-password mutation from validated input through durable
/// completion. While that mutation is in flight every competing dialog action
/// is closed, and a completion from a retired dialog cannot start a service or
/// mutate disposed UI state.
class PermanentPasswordDialog extends StatefulWidget {
  const PermanentPasswordDialog({
    super.key,
    required this.passwordSet,
    required this.maxLength,
    required this.writePassword,
    required this.mutationCoordinator,
    required this.close,
    this.weakness,
    this.suggestPassword,
    this.statusTip = '',
    this.compactSpacing = false,
    this.compactActions = false,
    this.translateText,
  });

  final bool passwordSet;
  final int maxLength;
  final PermanentPasswordWriter writePassword;
  final PermanentPasswordMutationCoordinator mutationCoordinator;
  final VoidCallback close;

  /// Why a password is easy to guess, in one sentence, or an empty text.
  final String Function(String password)? weakness;
  final String Function()? suggestPassword;
  final String statusTip;
  final bool compactSpacing;
  final bool compactActions;
  final String Function(String text)? translateText;

  @override
  State<PermanentPasswordDialog> createState() =>
      _PermanentPasswordDialogState();
}

class _PermanentPasswordDialogState extends State<PermanentPasswordDialog> {
  final Object _dialogOwner = Object();
  final _password = TextEditingController();
  final _confirmation = TextEditingController();
  final RxString _passwordStrength = ''.obs;
  late final List<_PasswordRule> _rules;

  String _passwordError = '';
  String _confirmationError = '';
  String _suggested = '';
  bool _canSubmit = false;
  bool _submitting = false;
  PermanentPasswordMutation? _mutation;

  String _translate(String text) =>
      widget.translateText?.call(text) ?? translate(text);

  @override
  void initState() {
    super.initState();
    // A long one is good without them, for example a sentence.
    bool Function(String) ifShort(ValidationRule rule) =>
        (value) => value.length >= 16 || rule.validate(value);
    _rules = [
      _PasswordRule(
        ifShort(DigitValidationRule()),
        _translate('digit'),
      ),
      _PasswordRule(
        ifShort(UppercaseValidationRule()),
        _translate('uppercase'),
      ),
      _PasswordRule(
        ifShort(LowercaseValidationRule()),
        _translate('lowercase'),
      ),
      _PasswordRule(
        MinCharactersValidationRule(8).validate,
        _translate('length>=8'),
      ),
    ];
    final active = widget.mutationCoordinator.claimActive(_dialogOwner);
    if (active != null) {
      _mutation = active;
      _submitting = true;
      unawaited(_finishMutation(active));
    }
  }

  @override
  void dispose() {
    final mutation = _mutation;
    if (mutation != null) {
      widget.mutationCoordinator.release(mutation, _dialogOwner);
    }
    _password.dispose();
    _confirmation.dispose();
    _passwordStrength.close();
    super.dispose();
  }

  void _passwordChanged(String value) {
    _passwordStrength.value = value.trim();
    setState(() {
      _passwordError = '';
      _updateCanSubmit();
    });
  }

  void _confirmationChanged(String value) {
    setState(() {
      _confirmationError = '';
      _updateCanSubmit();
    });
  }

  void _updateCanSubmit() {
    _canSubmit = _password.text.trim().isNotEmpty ||
        _confirmation.text.trim().isNotEmpty;
  }

  void _suggest(String Function() suggestPassword) {
    final password = suggestPassword();
    _password.text = password;
    _confirmation.text = password;
    _passwordChanged(password);
    setState(() {
      _confirmationError = '';
      _suggested = password;
    });
  }

  /// The person needs the suggested password on another device, so it can be read and copied.
  Widget _buildSuggestion(String Function() suggestPassword) {
    final shown = _suggested.isNotEmpty && _password.text == _suggested;
    return Wrap(
      crossAxisAlignment: WrapCrossAlignment.center,
      spacing: 8,
      children: [
        TextButton.icon(
          key: const ValueKey('permanent-password-suggest'),
          onPressed: _submitting ? null : () => _suggest(suggestPassword),
          icon: const Icon(Icons.casino_outlined, size: 18),
          label: Text(_translate('Suggest a good password')),
        ),
        if (shown)
          SelectableText(
            _suggested,
            style: const TextStyle(fontFamily: 'monospace', fontSize: 16),
          ),
        if (shown)
          IconButton(
            tooltip: _translate('Copy'),
            icon: const Icon(Icons.copy, size: 18),
            onPressed: () {
              Clipboard.setData(ClipboardData(text: _suggested));
              showToast(_translate('Copied'));
            },
          ),
        if (shown)
          Text(_translate('Keep it now. It is not shown again.')),
      ],
    );
  }

  Future<void> _submit() async {
    if (!_canSubmit || _submitting) {
      return;
    }
    final password = _password.text.trim();
    if (password.isNotEmpty) {
      final violations =
          _rules.where((rule) => !rule.validate(password)).toList();
      if (violations.isNotEmpty) {
        setState(() {
          _passwordError =
              '${_translate('A password with fewer than 16 characters also needs:')} ${violations.map((rule) => rule.label).join(', ')}';
          _confirmationError = '';
        });
        return;
      }
      final weakness = widget.weakness?.call(password) ?? '';
      if (weakness.isNotEmpty) {
        setState(() {
          _passwordError =
              '${_translate('This password is easy to guess.')} ${_translate(weakness)}';
          _confirmationError = '';
        });
        return;
      }
    }
    if (_confirmation.text.trim() != password) {
      setState(() {
        _passwordError = '';
        _confirmationError =
            '${_translate('Prompt')}: ${_translate("The confirmation is not identical.")}';
      });
      return;
    }
    // Another app could make a person set a password that it knows. Removing one needs no question.
    if (isAndroid && (!await mayGrantAfterTouch() || !mounted)) {
      return;
    }
    await _write(password);
  }

  Future<void> _remove() => _write('');

  Future<void> _write(String password) async {
    if (_submitting) {
      return;
    }
    setState(() {
      _submitting = true;
      _passwordError = '';
      _confirmationError = '';
    });

    final mutation = widget.mutationCoordinator.begin(
      dialogOwner: _dialogOwner,
      password: password,
      writePassword: widget.writePassword,
    );
    _mutation = mutation;
    await _finishMutation(mutation);
  }

  Future<void> _finishMutation(PermanentPasswordMutation mutation) async {
    var outcome = PasswordMutationOutcome.Uncertain;
    try {
      outcome = await mutation.result;
    } catch (error) {
      debugPrint(
        'Permanent password mutation result unavailable: ${error.runtimeType}',
      );
    }
    if (!mounted ||
        !widget.mutationCoordinator.isOwnedBy(mutation, _dialogOwner)) {
      return;
    }
    if (!widget.mutationCoordinator.consume(mutation, _dialogOwner)) {
      return;
    }
    if (identical(_mutation, mutation)) {
      _mutation = null;
    }
    final message = switch (outcome) {
      PasswordMutationOutcome.Applied => null,
      PasswordMutationOutcome.Denied => 'Password change was denied.',
      PasswordMutationOutcome.Failed => 'Failed',
      PasswordMutationOutcome.Uncertain =>
        'The password change could not be confirmed. It may have been applied.',
    };
    if (message == null) {
      widget.close();
      return;
    }
    setState(() {
      _submitting = false;
      _passwordError = '${_translate('Prompt')}: ${_translate(message)}';
    });
  }

  @override
  Widget build(BuildContext context) {
    return CustomAlertDialog(
      title: Row(
        mainAxisAlignment: MainAxisAlignment.center,
        children: [
          Icon(Icons.key, color: MyTheme.accent),
          Text(_translate('Set Password')).paddingOnly(left: 10),
        ],
      ),
      content: ConstrainedBox(
        constraints: const BoxConstraints(minWidth: 500),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            SizedBox(height: widget.compactSpacing ? 0 : 6),
            Row(
              children: [
                Expanded(
                  child: PasswordTextField(
                    enabled: !_submitting,
                    decoration: InputDecoration(
                      labelText: _translate('Password'),
                      errorText:
                          _passwordError.isNotEmpty ? _passwordError : null,
                      errorMaxLines: 3,
                    ),
                    controller: _password,
                    autofocus: true,
                    onChanged: _passwordChanged,
                    maxLength: widget.maxLength,
                  ),
                ),
              ],
            ),
            Row(
              children: [
                Expanded(
                  child: PasswordStrengthIndicator(
                    password: _passwordStrength,
                    translateText: widget.translateText,
                  ),
                ),
              ],
            ).marginOnly(
              top: 2,
              bottom: widget.compactSpacing ? 2 : 8,
            ),
            SizedBox(height: widget.compactSpacing ? 0 : 8),
            Row(
              children: [
                Expanded(
                  child: PasswordTextField(
                    enabled: !_submitting,
                    decoration: InputDecoration(
                      labelText: _translate('Confirmation'),
                      errorText: _confirmationError.isNotEmpty
                          ? _confirmationError
                          : null,
                    ),
                    controller: _confirmation,
                    onChanged: _confirmationChanged,
                    maxLength: widget.maxLength,
                  ),
                ),
              ],
            ),
            if (widget.suggestPassword != null)
              _buildSuggestion(widget.suggestPassword!),
            if (widget.statusTip.isNotEmpty)
              Row(
                children: [
                  Icon(Icons.info, color: Colors.amber, size: 18)
                      .marginOnly(right: 6),
                  Expanded(
                    child: Text(
                      widget.statusTip,
                      style: const TextStyle(fontSize: 13, height: 1.1),
                    ),
                  ),
                ],
              ).marginOnly(top: 6, bottom: 2),
            SizedBox(height: widget.compactSpacing ? 0 : 8),
            Obx(
              () => Wrap(
                runSpacing: widget.compactSpacing ? 2 : 8,
                spacing: 4,
                children: _rules.map((rule) {
                  final checked = rule.validate(_passwordStrength.value.trim());
                  return Chip(
                    label: Text(
                      rule.label,
                      style: TextStyle(
                        color: checked
                            ? const Color(0xFF0A9471)
                            : const Color.fromARGB(255, 198, 86, 157),
                      ),
                    ),
                    backgroundColor: checked
                        ? const Color(0xFFD0F7ED)
                        : const Color.fromARGB(255, 247, 205, 232),
                  );
                }).toList(),
              ),
            ),
            if (_submitting)
              Semantics(
                label: _translate('Waiting'),
                liveRegion: true,
                child: const LinearProgressIndicator(
                  key: ValueKey('permanent-password-progress'),
                ),
              ).marginOnly(top: widget.compactSpacing ? 2 : 8),
          ],
        ),
      ),
      actions: _buildActions(),
      onSubmit: _canSubmit && !_submitting ? _submit : null,
      onCancel: _submitting ? null : widget.close,
    );
  }

  List<Widget> _buildActions() {
    final cancelButton = dialogButton(
      'Cancel',
      icon: const Icon(Icons.close_rounded),
      onPressed: _submitting ? null : widget.close,
      isOutline: true,
      translateText: _translate,
    );
    final removeButton = dialogButton(
      'Remove',
      icon: const Icon(Icons.delete_outline_rounded),
      onPressed: _submitting ? null : _remove,
      buttonStyle: const ButtonStyle(
        backgroundColor: MaterialStatePropertyAll(Colors.red),
      ),
      translateText: _translate,
    );
    final okButton = dialogButton(
      'OK',
      icon: const Icon(Icons.done_rounded),
      onPressed: _canSubmit && !_submitting ? _submit : null,
      translateText: _translate,
    );
    if (widget.compactActions && widget.passwordSet) {
      return [
        Align(
          alignment: Alignment.centerRight,
          child: FittedBox(
            fit: BoxFit.scaleDown,
            alignment: Alignment.centerRight,
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                cancelButton,
                const SizedBox(width: 4),
                removeButton,
                const SizedBox(width: 4),
                okButton,
              ],
            ),
          ),
        ),
      ];
    }
    return [
      cancelButton,
      if (widget.passwordSet) removeButton,
      okButton,
    ];
  }
}
