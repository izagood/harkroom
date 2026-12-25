import 'dart:async';

import 'package:flutter/material.dart';

import '../api/api_error.dart';
import '../api/models.dart';
import '../api/owner_ask.dart';
import '../i18n/i18n.dart';
import '../state/app_scope.dart';
import '../state/app_state.dart';
import '../ui/tokens.dart';

String _name(AppState app, Strings t, String? id) {
  final a = app.accounts[id];
  if (a == null) return t.systemAccountUnknown;
  return a.displayName.isNotEmpty ? a.displayName : a.handle;
}

/// 본문 — 서버가 쓴 한국어 글 대신 앱 언어로.
String ownerAskBody(OwnerAsk ask, AppState app, Strings t) {
  final asker = _name(app, t, ask.askerId);
  final owner = _name(app, t, ask.ownerId);
  return ask.secret ? t.ownerAskBodySecret(asker, owner) : t.ownerAskBodyApi(asker, owner);
}

/// 소유자 확인 카드. 소유자의 화면만 내용을 따로 받아 그리고, 이 위젯 밖에 두지 않는다.
/// 허락은 **보인 내용의 해시**와 함께만 보내고, 내용이 보인 뒤 0.5초 지나야 눌린다. 거절은 언제나 된다.
class OwnerAskCard extends StatefulWidget {
  const OwnerAskCard({super.key, required this.message, required this.ask});

  final MessageRow message;
  final OwnerAsk ask;

  @override
  State<OwnerAskCard> createState() => _OwnerAskCardState();
}

class _OwnerAskCardState extends State<OwnerAskCard> {
  static const _unlockAfter = Duration(milliseconds: 500);

  OwnerApprovalView? _view;
  Object? _failed;
  bool _gone = false;
  bool _unlocked = false;
  bool _busy = false;
  String? _note;
  Timer? _timer;

  /// 이미 받은 카드 — 같은 카드를 다시 그릴 때 또 묻지 않는다.
  String? _asked;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _start();
  }

  @override
  void didUpdateWidget(OwnerAskCard old) {
    super.didUpdateWidget(old);
    _start();
  }

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  void _start() {
    final app = AppScope.read(context);
    if (app.me?.id != widget.ask.ownerId || _asked == widget.message.id) return;
    _load(app);
  }

  void _load(AppState app) {
    final id = _asked = widget.message.id;
    _timer?.cancel();
    _view = null;
    _failed = null;
    _gone = false;
    _unlocked = false;
    app.ownerApproval(id).then((v) {
      if (!mounted || _asked != id) return;
      setState(() => _view = v);
      _timer = Timer(_unlockAfter, () {
        if (mounted) setState(() => _unlocked = true);
      });
    }, onError: (Object e) {
      if (!mounted || _asked != id) return;
      setState(() => e is ApiError && e.status == 403 ? _gone = true : _failed = e);
    });
  }

  String _why(Strings t, Object e) {
    if (e is! ApiError) return t.ownerAskWhyOffline;
    return e.status == 0 || (e.status >= 502 && e.status <= 504) ? t.ownerAskWhyServer : t.ownerAskWhyUnknown(e.code);
  }

  Future<void> _press(Future<void> Function(AppState app) send) async {
    final app = AppScope.read(context);
    final t = I18n.of(context);
    setState(() {
      _busy = true;
      _note = null;
    });
    try {
      await send(app);
    } on Object catch (e) {
      if (!mounted) return;
      setState(() {
        final code = e is ApiError ? e.code : null;
        if (code == 'content_changed') {
          _note = t.ownerAskContentChanged;
          _load(app);
        } else if (code == 'owner_changed' || (e is ApiError && e.status == 403)) {
          _gone = true;
        } else {
          _note = t.ownerAskSendFailed(_why(t, e));
        }
      });
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  String _result(BuildContext context, Strings t, String who) {
    final ask = widget.ask;
    String at(DateTime? d) => d == null
        ? ''
        : MaterialLocalizations.of(context).formatTimeOfDay(TimeOfDay.fromDateTime(d.toLocal()), alwaysUse24HourFormat: true);
    if (ask.status == 'denied') return ask.secret ? t.ownerAskDeniedSecret : t.ownerAskDeniedApi;
    if (ask.status != 'granted') return t.ownerAskExpired;
    if (ask.usedAt != null) {
      final used = ask.secret ? t.ownerAskUsedSecret(at(ask.usedAt)) : t.ownerAskUsedApi(at(ask.usedAt));
      return '✓ ${t.ownerAskAllowedUsed(who, at(ask.decidedAt))} · $used';
    }
    final until = ask.grantExpiresAt;
    if (until != null && !until.isAfter(DateTime.now())) return t.ownerAskRanOut;
    return '✓ ${t.ownerAskAllowed(who, at(ask.decidedAt), at(until))}';
  }

  InlineSpan _address(OwnerApprovalView v, Strings t) {
    final m = RegExp(r'^([a-z]+://)([^/]*)(.*)$', caseSensitive: false).firstMatch(v.url ?? '');
    final query = v.query.isEmpty ? '' : '?${v.query.map((q) => '${q ?? t.ownerAskUnnamed}=•••').join('&')}';
    return TextSpan(children: [
      TextSpan(text: '${v.method ?? ''} ${m?[1] ?? ''}'),
      TextSpan(text: m?[2] ?? v.url ?? '', style: const TextStyle(fontWeight: FontWeight.w700)),
      TextSpan(text: '${m?[3] ?? ''}$query'),
    ]);
  }

  @override
  Widget build(BuildContext context) {
    final app = AppScope.of(context);
    final t = I18n.of(context);
    final tok = context.tokens;
    final theme = Theme.of(context);
    final ask = widget.ask;
    final id = widget.message.id;
    final isOwner = app.me?.id == ask.ownerId;
    final agent = _name(app, t, ask.agentId);
    final owner = _name(app, t, ask.ownerId);
    final small = theme.textTheme.bodySmall;
    final muted = small?.copyWith(color: tok.fgMuted);
    final v = _view;

    Widget row(String label, InlineSpan value) => Padding(
          padding: const EdgeInsets.only(top: 6),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [Text(label, style: muted), Text.rich(value, style: theme.textTheme.bodyMedium)],
          ),
        );
    final slot = TextSpan(text: _failed == null && !_gone ? t.commonLoading : '—');
    final title = isOwner
        ? (ask.secret ? t.ownerAskOwnerTitleSecret(agent) : t.ownerAskOwnerTitleApi(agent))
        : (ask.secret ? t.ownerAskTitleSecret(agent, owner) : t.ownerAskTitleApi(agent));
    final canAllow = !_busy && v != null && _unlocked;

    return Container(
      key: Key('owner-ask-$id'),
      width: double.infinity,
      margin: const EdgeInsets.only(top: 6),
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: tok.surface,
        borderRadius: BorderRadius.circular(8),
        border: Border.all(color: theme.dividerColor),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(title, style: theme.textTheme.titleSmall),
          if (ask.pending) Text('🔒 ${t.ownerAskBadge(owner)}', style: muted),
          row(t.ownerAskAskedBy, TextSpan(text: _name(app, t, ask.askerId))),
          if (isOwner) ...[
            row(ask.secret ? t.ownerAskSecret : t.ownerAskConnection, v == null ? slot : TextSpan(text: v.name)),
            if (!ask.secret) row(t.ownerAskAddress, v == null ? slot : _address(v, t)),
            if (ask.pending) row(t.ownerAskLimit, TextSpan(text: t.ownerAskLimitOnce)),
            if (v != null && v.query.isNotEmpty) Text(t.ownerAskHidden(v.query.length), style: muted),
            if (v != null) Text(ask.secret ? t.ownerAskPrivateSecret : t.ownerAskPrivateApi, style: muted),
            if (_failed case final e?) ...[
              const SizedBox(height: 6),
              Text(
                '⚠ ${ask.secret ? t.ownerAskLoadFailedSecret : t.ownerAskLoadFailedApi} · ${_why(t, e)}',
                key: Key('owner-ask-failed-$id'),
                style: small,
              ),
              TextButton(
                key: Key('owner-ask-retry-$id'),
                style: TextButton.styleFrom(padding: EdgeInsets.zero, minimumSize: const Size(0, 44)),
                onPressed: () => setState(() => _load(app)),
                child: Text(t.commonRetry),
              ),
            ],
            if (ask.pending && _gone) ...[
              const SizedBox(height: 6),
              Text(t.ownerAskChangedHands, key: Key('owner-ask-gone-$id'), style: small),
            ],
            if (ask.pending && !_gone) ...[
              if (ask.secret) ...[const SizedBox(height: 6), Text('⚠ ${t.ownerAskWarnSecret}', style: small)],
              const SizedBox(height: 10),
              if (v == null) ...[
                Text(ask.secret ? t.ownerAskLockedSecret : t.ownerAskLockedApi, style: muted),
                const SizedBox(height: 4),
              ],
              SizedBox(
                width: double.infinity,
                height: 44,
                child: FilledButton(
                  key: Key('owner-ask-allow-$id'),
                  onPressed: canAllow
                      ? () => _press((app) => app.approveOwnerApproval(id, v.digest))
                      : null,
                  child: Text(t.ownerAskAllow),
                ),
              ),
              const SizedBox(height: 6),
              SizedBox(
                width: double.infinity,
                height: 44,
                child: OutlinedButton(
                  key: Key('owner-ask-deny-$id'),
                  onPressed: _busy ? null : () => _press((app) => app.answerAsk(widget.message.channelId, id, 'deny')),
                  child: Text(t.ownerAskDeny),
                ),
              ),
            ],
            if (_note case final n?) ...[
              const SizedBox(height: 6),
              Text('ⓘ $n', key: Key('owner-ask-note-$id'), style: small),
            ],
          ] else if (ask.pending) ...[
            const SizedBox(height: 6),
            Text(t.ownerAskWaiting(owner), key: Key('owner-ask-waiting-$id'), style: muted),
          ],
          if (!ask.pending) ...[
            const SizedBox(height: 6),
            Text(_result(context, t, _name(app, t, ask.decidedBy)), key: Key('owner-ask-result-$id'), style: small),
          ],
        ],
      ),
    );
  }
}
