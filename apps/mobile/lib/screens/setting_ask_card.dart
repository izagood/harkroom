import 'dart:async';

import 'package:flutter/material.dart';

import '../api/api_error.dart';
import '../api/models.dart';
import '../api/setting_ask.dart';
import '../i18n/i18n.dart';
import '../state/app_scope.dart';
import '../state/app_state.dart';
import '../ui/tokens.dart';
import 'automation_trigger_text.dart';

String _name(AppState app, Strings t, String? id) {
  final a = app.accounts[id];
  if (a == null) return t.systemAccountUnknown;
  return a.displayName.isNotEmpty ? a.displayName : a.handle;
}

/// 모르는 종류는 서버가 준 이름 그대로 보인다.
String _why(Strings t, String code) => switch (code) {
      'delete' => t.settingAskWhyDelete,
      'self_change' => t.settingAskWhySelfChange,
      'other_delegate' => t.settingAskWhyOtherDelegate,
      'pool_crosses' => t.settingAskWhyPoolCrosses,
      'model_crosses' => t.settingAskWhyModelCrosses,
      'admin_agent' => t.settingAskWhyAdminAgent,
      'skill_tools' => t.settingAskWhySkillTools,
      'skill_flagged' => t.settingAskWhySkillFlagged,
      'not_asked' => t.settingAskWhyNotAsked,
      'others_spoke' => t.settingAskWhyOthersSpoke,
      _ => code,
    };

String _action(Strings t, String action) => switch (action) {
      'agent.created' => t.settingAskActionAgentCreated,
      'agent.updated' => t.settingAskActionAgentUpdated,
      'agent.deleted' => t.settingAskActionAgentDeleted,
      'automation.created' => t.settingAskActionAutomationCreated,
      'automation.updated' => t.settingAskActionAutomationUpdated,
      'automation.deleted' => t.settingAskActionAutomationDeleted,
      'skill.created' => t.settingAskActionSkillCreated,
      'skill.updated' => t.settingAskActionSkillUpdated,
      'skill.deleted' => t.settingAskActionSkillDeleted,
      'channel.member.added' => t.settingAskActionChannelMemberAdded,
      'channel.member.removed' => t.settingAskActionChannelMemberRemoved,
      _ => action,
    };

String _field(Strings t, String name) => switch (name) {
      'handle' => t.settingAskFieldHandle,
      'displayName' => t.settingAskFieldDisplayName,
      'instructions' => t.settingAskFieldInstructions,
      'model' => t.settingAskFieldModel,
      'pool' => t.settingAskFieldPool,
      'channels' => t.settingAskFieldChannels,
      'name' => t.settingAskFieldName,
      'body' => t.settingAskFieldBody,
      'trigger' => t.settingAskFieldTrigger,
      'channelId' => t.settingAskFieldChannelId,
      'debounceSec' => t.settingAskFieldDebounceSec,
      'enabled' => t.settingAskFieldEnabled,
      _ => name,
    };

/// 설정 변경 승인 카드. 정하는 사람의 화면만 내용을 따로 받아 그리고, 이 위젯 밖에 두지 않는다.
/// 승인은 **보인 내용의 해시**와 함께만 보내고, 내용이 보인 뒤 0.5초 지나야 눌린다. 거절은 언제나 된다.
class SettingAskCard extends StatefulWidget {
  const SettingAskCard({super.key, required this.message, required this.ask});

  final MessageRow message;
  final SettingAsk ask;

  @override
  State<SettingAskCard> createState() => _SettingAskCardState();
}

class _SettingAskCardState extends State<SettingAskCard> {
  static const _unlockAfter = Duration(milliseconds: 500);
  static const _settled = {'already_decided', 'already_answered', 'request_expired', 'superseded'};

  SettingApprovalView? _view;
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
  void didUpdateWidget(SettingAskCard old) {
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
    app.settingApproval(id).then((v) {
      if (!mounted || _asked != id) return;
      setState(() => _view = v);
      _timer = Timer(_unlockAfter, () {
        if (mounted) setState(() => _unlocked = true);
      });
    }, onError: (Object e) {
      if (!mounted || _asked != id) return;
      setState(() {
        if (e is ApiError && e.status == 403) {
          _gone = true;
        } else {
          _failed = e;
        }
      });
    });
  }

  String _failWhy(Strings t, Object e) {
    if (e is! ApiError || e.status == 0 || (e.status >= 502 && e.status <= 504)) return t.settingAskFailServer;
    return e.code == 'setting_change_off' ? t.settingAskFailOff : t.settingAskFailUnknown(e.code);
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
          _note = t.settingAskContentChanged;
          _load(app);
        } else if (code == 'settings_changed') {
          _note = t.settingAskClosedChanged;
        } else if (code == 'not_delegate') {
          _note = t.settingAskClosedRevoked;
        } else if (e is ApiError && e.status == 403) {
          _gone = true;
        } else if (_settled.contains(code)) {
          // 끝난 카드다 — 상태가 곧 바뀌어 온다.
        } else if (e is! ApiError || e.status == 0 || e.status >= 500) {
          // 답을 못 받았으면 서버는 끝까지 적용했을 수 있다.
          _note = t.settingAskSendUnsure(_failWhy(t, e));
        } else {
          _note = t.settingAskSendFailed(_failWhy(t, e));
        }
      });
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  String _result(BuildContext context, Strings t, String who, {required bool deleted}) {
    final ask = widget.ask;
    final d = ask.decidedAt;
    final time = d == null
        ? ''
        : MaterialLocalizations.of(context).formatTimeOfDay(TimeOfDay.fromDateTime(d.toLocal()), alwaysUse24HourFormat: true);
    return switch (ask.status) {
      'granted' => '✓ ${deleted ? t.settingAskApprovedDelete(who, time) : t.settingAskApproved(who, time)}',
      'denied' => '✗ ${t.settingAskDenied(who, time)}',
      'obsolete' => '▲ ${ask.closeReason == 'revoked' ? t.settingAskClosedRevoked : t.settingAskClosedChanged}',
      _ => '▲ ${t.settingAskExpired}',
    };
  }

  String _value(AppState app, Strings t, SettingField f, Object? v) {
    if (v == null || v == '' || (v is List && v.isEmpty)) return t.settingAskEmpty;
    if (f.name == 'channels' && v is List) {
      return v.map((id) {
        final c = app.channels.where((c) => c.id == id).firstOrNull;
        return c == null ? t.settingAskUnknownChannel : '#${c.name}';
      }).join(', ');
    }
    String channel(Object? id) {
      final c = app.channels.where((c) => c.id == id).firstOrNull;
      return c == null ? t.settingAskUnknownChannel : '#${c.name}';
    }

    if (f.name == 'channelId') return channel(v);
    if (f.name == 'enabled') return v == true ? t.settingAskOn : t.settingAskOff;
    if (f.name == 'trigger' && v is Map) return describeTrigger(t, v, channel);
    if (f.name == 'pool' && v is List) return v.whereType<Map<String, dynamic>>().map((l) => _line(t, l, tiered: _sharesTier(f.before) || _sharesTier(f.after))).join('\n');
    return '$v';
  }

  /// 한 묶음에 줄이 둘 이상인가 — 그러면 번호가 되풀이되므로 단계로 적는다.
  static bool _sharesTier(Object? v) => v is List && v.whereType<Map<String, dynamic>>().map((l) => l['order']).toSet().length < v.length;

  /// 쓰는 차례의 한 줄. `anyDevice` 는 기기를 정하지 않은 로그인 줄이고, 그 밖의 줄에 `side` 칸이 없으면 표시를 모르는 것이다.
  String _line(Strings t, Map<String, dynamic> l, {required bool tiered}) {
    final anyDevice = l['anyDevice'] == true;
    final side = switch (l['side']) {
      'company' => t.settingAskSideCompany,
      'personal' => t.settingAskSidePersonal,
      _ => l.containsKey('side') || anyDevice ? t.settingAskSideNone : t.settingAskSideUnknown,
    };
    final pool = l['pool'];
    final name = anyDevice
        ? t.settingAskAnyDevice
        : l['kind'] == 'local'
            ? t.settingAskDeviceLogin('${l['name']}')
            : pool == null
                ? '${l['name']}'
                : '$pool (${l['name']})';
    final order = l['order'];
    return '${tiered && order is int ? '${t.settingAskTier(order)} ·' : '$order.'} $name · $side';
  }

  Widget _fieldRow(BuildContext context, AppState app, Strings t, SettingField f, {required bool skill}) {
    final tok = context.tokens;
    final theme = Theme.of(context);
    final muted = theme.textTheme.bodySmall?.copyWith(color: tok.fgMuted);
    final pool = f.name == 'pool';
    final long = f.name == 'instructions' || f.name == 'body' || !pool && '${f.before ?? ''}${f.after ?? ''}'.contains('\n');
    final diff = changedLines('${f.before ?? ''}', '${f.after ?? ''}', t.settingAskSameLines);
    return Padding(
      padding: const EdgeInsets.only(top: 6),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(skill && f.name == 'body' ? t.settingAskFieldSkillBody : _field(t, f.name), style: muted),
          if (long) ...[
            if (f.beforeWithheld) Text('− ${t.settingAskWithheld}', style: muted),
            Text(diff.total > 0 ? t.settingAskDiffCount(diff.total, diff.added, diff.removed) : t.settingAskDiffNew(diff.added), style: muted),
            Container(
              width: double.infinity,
              constraints: const BoxConstraints(maxHeight: 240),
              decoration: BoxDecoration(color: tok.surfaceSunken, borderRadius: BorderRadius.circular(HarkroomRadius.sm)),
              child: SingleChildScrollView(
                primary: false,
                padding: const EdgeInsets.all(8),
                child: Text(
                  diff.lines.join('\n'),
                  style: theme.textTheme.bodySmall?.copyWith(fontFamily: 'Menlo', fontFamilyFallback: const ['Courier']),
                ),
              ),
            ),
          ] else if (pool) ...[
            Text(t.settingAskNow, style: muted),
            Text(f.beforeWithheld ? t.settingAskWithheld : _value(app, t, f, f.before), style: theme.textTheme.bodyMedium),
            const SizedBox(height: 4),
            Text(t.settingAskNext, style: muted),
            Text(_value(app, t, f, f.after), style: theme.textTheme.bodyMedium?.copyWith(fontWeight: FontWeight.w700)),
          ] else
            Text.rich(
              TextSpan(children: [
                TextSpan(text: f.beforeWithheld ? t.settingAskWithheld : _value(app, t, f, f.before)),
                const TextSpan(text: ' → '),
                TextSpan(text: _value(app, t, f, f.after), style: const TextStyle(fontWeight: FontWeight.w700)),
              ]),
              style: theme.textTheme.bodyMedium,
            ),
        ],
      ),
    );
  }

  Widget _losses(BuildContext context, Strings t, SettingLosses l) {
    final tok = context.tokens;
    final theme = Theme.of(context);
    String n(int? v) => v == null ? t.settingAskUnknown : t.settingAskCount(v);
    final names = l.automations;
    final automations = names == null
        ? t.settingAskUnknown
        : names.isEmpty && l.others == 0
            ? n(0)
            : [...names, if (l.others > 0) t.settingAskOthersAutomations(l.others)].join(', ');
    return Container(
      key: Key('setting-ask-losses-${widget.message.id}'),
      width: double.infinity,
      margin: const EdgeInsets.only(top: 8),
      padding: const EdgeInsets.all(8),
      decoration: BoxDecoration(border: Border.all(color: tok.warningBorder), borderRadius: BorderRadius.circular(HarkroomRadius.sm)),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text('▲ ${t.settingAskIrreversible}', style: theme.textTheme.bodyMedium?.copyWith(fontWeight: FontWeight.w600)),
          for (final (label, value) in [
            (t.settingAskLossMemories, n(l.memories)),
            (t.settingAskLossTokens, n(l.tokens)),
            (t.settingAskLossSecretGrants, n(l.secretGrants)),
            (t.settingAskLossReservations, n(l.reservations)),
            (t.settingAskLossAutomations, automations),
          ])
            Text('$label · $value', style: theme.textTheme.bodyMedium),
          Text(t.settingAskAutomationNote, style: theme.textTheme.bodySmall?.copyWith(color: tok.fgMuted)),
          if (widget.ask.pending) Text(t.settingAskDeleteNote, style: theme.textTheme.bodySmall?.copyWith(color: tok.fgMuted)),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final app = AppScope.of(context);
    final t = I18n.of(context);
    final tok = context.tokens;
    final theme = Theme.of(context);
    final ask = widget.ask;
    final id = widget.message.id;
    final decides = app.me?.id == ask.ownerId && !_gone;
    final owner = _name(app, t, ask.ownerId);
    final small = theme.textTheme.bodySmall;
    final muted = small?.copyWith(color: tok.fgMuted);
    final v = _view;
    // 지우는 카드면 지울 것의 이름. 정하는 사람의 화면만 안다.
    final gone = decides ? v?.changes.where((c) => c.deletes).firstOrNull : null;
    final deletes = gone?.name;
    final agent = _name(app, t, ask.agentId);
    final canApprove = !_busy && v != null && _unlocked;

    return Container(
      key: Key('setting-ask-$id'),
      width: double.infinity,
      margin: const EdgeInsets.only(top: 6),
      decoration: BoxDecoration(
        color: tok.surfaceRaised,
        borderRadius: BorderRadius.circular(HarkroomRadius.row),
        border: Border.all(color: tok.warningBorder),
      ),
      clipBehavior: Clip.antiAlias,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          // 서버 승인 카드의 봉인 머리와 배지 — 에이전트가 그린 카드와 가르는 표시다(`OwnerAskCard` 와 같은 꼴).
          Container(
            key: const Key('card-seal-header'),
            color: tok.warningSurface,
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
            child: Text(t.cardSealHeader, style: TextStyle(color: tok.warning, fontWeight: FontWeight.w600)),
          ),
          Padding(
            padding: const EdgeInsets.all(10),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Wrap(
                  spacing: 6,
                  runSpacing: 2,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  children: [
                    Container(
                      key: const Key('card-grade-badge'),
                      padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
                      decoration: BoxDecoration(color: tok.surfaceSunken, borderRadius: BorderRadius.circular(HarkroomRadius.sm)),
                      child: Text(t.cardGradeGrant, style: TextStyle(fontSize: 12, color: tok.fgMuted)),
                    ),
                    Text(t.settingAskCaption(owner), key: const Key('card-caption'), style: TextStyle(fontSize: 12, color: tok.fgMuted)),
                  ],
                ),
                const SizedBox(height: 8),
                Text(
                    deletes == null
                        ? t.settingAskTitle(agent)
                        : gone!.deletesAutomation
                            ? t.settingAskTitleDeleteAutomation(agent, deletes)
                            : gone.deletesSkill
                                ? t.settingAskTitleDeleteSkill(agent, deletes)
                                : t.settingAskTitleDelete(agent, deletes),
                    style: theme.textTheme.titleSmall),
                if (decides) ...[
                  if (v == null && _failed == null) Text(t.settingAskLoading, style: muted),
                  if (_failed case final e?) ...[
                    const SizedBox(height: 6),
                    Text('▲ ${t.settingAskLoadFailed} · ${_failWhy(t, e)}', key: Key('setting-ask-failed-$id'), style: small),
                    TextButton(
                      key: Key('setting-ask-retry-$id'),
                      style: TextButton.styleFrom(padding: EdgeInsets.zero, minimumSize: const Size(0, 44)),
                      onPressed: () => setState(() => _load(app)),
                      child: Text(t.commonRetry),
                    ),
                  ],
                  if (v != null) ...[
                    Text('${t.settingAskWhyLabel} · ${v.why.map((w) => _why(t, w)).join(' · ')}', key: Key('setting-ask-why-$id'), style: muted),
                    for (final c in v.changes) ...[
                      const SizedBox(height: 8),
                      Text('${c.name} · ${_action(t, c.action)}', style: theme.textTheme.bodyMedium?.copyWith(fontWeight: FontWeight.w600)),
                      if (!c.deletes)
                        for (final f in c.fields) _fieldRow(context, app, t, f, skill: c.isSkill),
                      if (ask.pending && c.speaksAsMe) Text('▲ ${t.settingAskSpeaksAsMe}', key: Key('setting-ask-speaks-$id'), style: small),
                      if (ask.pending && c.confirmsSkill) Text('▲ ${t.settingAskConfirmsSkill}', key: Key('setting-ask-confirms-$id'), style: small),
                      if (ask.pending && c.deletesSkill) Text(t.settingAskSkillDeleteNote, style: muted),
                      if (ask.pending && c.deletesAutomation) Text(t.settingAskAutomationDeleteNote, style: muted),
                    ],
                    if (v.losses case final l?) _losses(context, t, l),
                    if (ask.pending && v.paused > 0) ...[const SizedBox(height: 6), Text('▲ ${t.settingAskPauses(v.paused)}', style: small)],
                  ],
                  if (ask.pending) ...[
                    const SizedBox(height: 10),
                    if (v == null) ...[Text(t.settingAskLocked, style: muted), const SizedBox(height: 4)],
                    SizedBox(
                      width: double.infinity,
                      height: 44,
                      child: FilledButton(
                        key: Key('setting-ask-approve-$id'),
                        onPressed: canApprove ? () => _press((app) => app.approveSettingApproval(id, v.digest)) : null,
                        child: Text(_busy
                            ? t.settingAskSending
                            : deletes != null
                                ? t.settingAskApproveDelete
                                : t.settingAskApprove),
                      ),
                    ),
                    const SizedBox(height: 6),
                    SizedBox(
                      width: double.infinity,
                      height: 44,
                      child: OutlinedButton(
                        key: Key('setting-ask-deny-$id'),
                        onPressed: _busy ? null : () => _press((app) => app.answerAsk(widget.message.channelId, id, 'deny')),
                        child: Text(t.settingAskDeny),
                      ),
                    ),
                  ],
                  if (_note case final n? when ask.pending) ...[
                    const SizedBox(height: 6),
                    Text('▲ $n', key: Key('setting-ask-note-$id'), style: small),
                  ],
                ] else if (ask.pending) ...[
                  const SizedBox(height: 6),
                  Text(_gone ? t.settingAskChangedHands : t.settingAskWaiting(owner), key: Key('setting-ask-waiting-$id'), style: muted),
                ],
                if (!ask.pending) ...[
                  const SizedBox(height: 6),
                  Text(_result(context, t, _name(app, t, ask.decidedBy), deleted: deletes != null), key: Key('setting-ask-result-$id'), style: small),
                ],
              ],
            ),
          ),
        ],
      ),
    );
  }
}
