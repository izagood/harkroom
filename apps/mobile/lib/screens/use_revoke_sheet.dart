import 'dart:async';

import 'package:flutter/material.dart';

import '../api/use_grants.dart';
import '../i18n/i18n.dart';
import '../state/app_scope.dart';
import '../state/app_state.dart';
import '../ui/tokens.dart';
import 'use_grants_screen.dart';

/// 거두기 창의 끝. 닫기만 했으면 null 이다.
sealed class UseRevokeEnd {}

class UseRevoked extends UseRevokeEnd {
  UseRevoked(this.who, {this.stopping = 0, this.unreachable = const [], this.gone = false});
  final String who;
  final int stopping;
  final List<String> unreachable;

  /// 누르기 전에 이미 거둬져 있었다.
  final bool gone;

  String text(Strings t) => gone
      ? t.useGone
      : stopping == 0
          ? t.useDoneRevoked(who)
          : unreachable.isEmpty
              ? t.useDoneStopping(who, '$stopping')
              : t.useDoneLost(who, '$stopping', unreachable.join(', '));
}

class UseRevokeFailed extends UseRevokeEnd {
  UseRevokeFailed(this.failure);
  final UseFailure failure;
}

/// 다시 읽은 줄. 읽었는데(`read`) 줄이 없으면 이미 거둬진 것이다.
typedef UseRecheck = Future<({UseGrant? grant, bool read})> Function();

Future<UseRevokeEnd?> showUseRevokeSheet(
  BuildContext context, {
  required String agentId,
  required UseGrant grant,
  required bool owner,
  required int generation,
  required UseRecheck recheck,
}) =>
    showModalBottomSheet<UseRevokeEnd>(
      context: context,
      useRootNavigator: true,
      isScrollControlled: true,
      useSafeArea: true,
      enableDrag: false,
      builder: (_) => UseRevokeSheet(agentId: agentId, grant: grant, owner: owner, generation: generation, recheck: recheck),
    );

/// 늘어나는 것을 단계·항목·기한 차례로. 정지된 비밀은 따로 적는다.
List<String> _growthLines(UseGrowth g, Strings t) {
  final live = useItemLabels(UseItems(secrets: [for (final x in g.items.secrets) if (!x.paused) x], apis: g.items.apis, memory: g.items.memory, mcp: g.items.mcp), t);
  final paused = [for (final x in g.items.secrets) if (x.paused) t.useItemSecret(x.name)];
  return [
    if (g.up case final up?) t.useGrowStage(t.useStageShort('$up')),
    if (live.isNotEmpty) t.useGrowItems(live.join(', ')),
    if (paused.isNotEmpty) t.useGrowItemsPaused(paused.join(', ')),
    if (g.expiryLater) g.expiryNone ? t.useGrowExpiryNone : t.useGrowExpiryLater,
  ];
}

/// 창 머리의 한 문장. 늘어나는 것이 없고 단계도 내려가면 적지 않는다.
String? _headline(UseGrowth g, Strings t, {required bool refused}) {
  String wrap(String what) => refused ? t.useRevokeHeadNow(what) : t.useRevokeHead(what);
  final lines = _growthLines(g, t);
  final items = useItemLabels(g.items, t);
  if (g.revives != null && !refused) return t.useRevokeRevives;
  if (g.up case final up?) return wrap(items.isEmpty ? lines.first : t.useGrowStageItems(t.useStageShort('$up'), items.join(', ')));
  if (items.isNotEmpty && g.expiryLater && g.top != null) return t.useRevokeRemainsWider(t.useStageShort('${g.top}'));
  if (lines.isNotEmpty) return wrap(lines.join(' · '));
  return g.top != null && g.stays ? t.useRevokeRemains(t.useStageShort('${g.top}')) : null;
}

String _itemKind(UseItems i, Strings t) {
  final has = [
    if (i.secrets.isNotEmpty) t.useItemKindSecret,
    if (i.apis.isNotEmpty) t.useItemKindApi,
    if (i.memory) t.useItemKindMemory,
    if (i.mcp.isNotEmpty) t.useItemKindMcp,
  ];
  return has.length == 1 ? has.single : t.useItemKindMixed;
}

/// 거두기 전에 묻는 창. 앞날은 서버가 셈해 준 것만 그리고, 거둘 때 **본 것을 그대로 돌려보낸다**. 그 사이 늘었으면 서버가
/// 거두지 않고 새 앞날을 주고, 창은 그것을 보이고 다시 묻는다.
class UseRevokeSheet extends StatefulWidget {
  const UseRevokeSheet({super.key, required this.agentId, required this.grant, required this.owner, required this.generation, required this.recheck});

  final String agentId;
  final UseGrant grant;
  final bool owner;
  final int generation;
  final UseRecheck recheck;

  /// 새 내용이 뜬 뒤 이만큼은 거두기 단추를 잠근다 — 두 번 누르다가 못 보고 넘어가지 않게.
  static const lock = Duration(milliseconds: 500);

  @override
  State<UseRevokeSheet> createState() => _UseRevokeSheetState();
}

class _UseRevokeSheetState extends State<UseRevokeSheet> {
  late UseGrant _grant = widget.grant;
  late UseAfter _after = widget.grant.after;

  /// 창을 열 때 보인 앞날 — 그 사이 늘어 다시 물을 때만 든다.
  UseAfter? _prev;
  bool _refused = false;
  bool _busy = false;
  bool _locked = false;
  bool _recheckFailed = false;
  Timer? _timer;

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  void _lock() {
    _locked = true;
    _timer?.cancel();
    _timer = Timer(UseRevokeSheet.lock, () {
      if (mounted) setState(() => _locked = false);
    });
  }

  Future<void> _send(String who, UseAfter shown) async {
    final AppState app = AppScope.read(context);
    final nav = Navigator.of(context);
    // 그 사이 커뮤니티가 바뀌었다 — 옛 id 를 새 서버로 보내지 않는다.
    if (_busy || _locked || app.sessionGeneration != widget.generation) return;
    setState(() {
      _busy = true;
      _recheckFailed = false;
    });
    UseRevokeEnd? end;
    try {
      final r = await app.revokeUseGrant(widget.agentId, _grant.id, shown);
      if (!mounted) return;
      switch (r.outcome) {
        case UseOutcome.revoked:
          end = UseRevoked(who, stopping: r.stopping, unreachable: r.unreachable);
        case UseOutcome.gone:
          end = UseRevoked(who, gone: true);
        case UseOutcome.unsure:
          end = UseRevokeFailed(UseFailure.unsure);
        case UseOutcome.ownerOnly:
          _after = r.after;
          _refused = true;
        case UseOutcome.moreRemains:
          _prev = _after;
          _after = r.after;
          _lock();
        case UseOutcome.unknown:
          _prev = null;
          _after = const UseAfter.unknown();
          _lock();
      }
    } on Object catch (e) {
      if (!mounted) return;
      end = UseRevokeFailed(UseFailure.of(e));
    }
    setState(() => _busy = false);
    if (end != null) nav.pop(end);
  }

  Future<void> _recheck(String who) async {
    setState(() {
      _busy = true;
      _recheckFailed = false;
    });
    final got = await widget.recheck();
    if (!mounted) return;
    setState(() {
      _busy = false;
      _recheckFailed = !got.read;
      if (got.grant case final g?) {
        _grant = g;
        _after = g.after;
        _prev = null;
        _lock();
      }
    });
    if (got.read && got.grant == null) Navigator.of(context).pop(UseRevoked(who, gone: true));
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final app = context.app;
    final who = useSubjectName(app, _grant, t);
    final agent = accountName(app, widget.agentId, t);
    final ownerName = app.accounts[app.accounts[widget.agentId]?.ownerAccountId]?.handle ?? '?';
    final unknown = _after.unknown;
    final prev = _prev;
    final owner = widget.owner;
    // 다시 물을 때는 창을 열 때와 견줘 늘어난 것을 단추에 적는다.
    final growth = growthOf(_after, seen: prev);
    final plain = growthOf(_after);
    final head = _headline(plain, t, refused: _refused);
    String short(int s) => t.useStageShort('$s');
    final kind = _itemKind(growth.items, t);
    final more = !growth.items.isEmpty;
    final up = growth.up;

    final title = _refused
        ? t.useRevokeRefusedTitle(who)
        : prev != null
            ? t.useRevokeChangedTitle(who)
            : _grant.expired
                ? t.useRevokeTitleExpired(who)
                : t.useRevokeTitle(who);
    final String confirm;
    if (prev != null) {
      confirm = up != null ? t.useRevokeDoRemains(short(up)) : more ? t.useRevokeDoMoreItems(kind) : growth.expiryLater ? t.useRevokeDoMoreExpiry : t.useRevokeDo;
    } else if (growth.revives != null) {
      confirm = t.useRevokeDoRevive(short(growth.revives!));
    } else if (growth.rises != null) {
      confirm = t.useRevokeDoRise(short(growth.rises!));
    } else if (more) {
      confirm = t.useRevokeDoItems(kind);
    } else if (growth.expiryLater) {
      confirm = growth.expiryNone ? t.useRevokeDoExpiryNone : t.useRevokeDoExpiryLater;
    } else {
      confirm = head != null ? t.useRevokeDoOne(who) : t.useRevokeDo;
    }
    // 남거나 늘어나는 것이 있을 때, 거두지 않고 낮게 두는 길 — 폰에서는 데스크톱을 가리킨다.
    final lower = !owner || unknown || _refused || (head == null && prev == null) || plain.top == null
        ? null
        : [if (plain.top == 3) t.useRevokeHigh, t.useLowerDesktop].join(' ');
    final muted = TextStyle(fontSize: 13, height: 1.45, color: k.fgMuted);
    final askOwner = _refused || (unknown && !owner);

    return PopScope(
      canPop: !_busy,
      child: SafeArea(
        top: false,
        child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
          Flexible(
            child: SingleChildScrollView(
              key: const Key('use-revoke-sheet'),
              padding: const EdgeInsets.fromLTRB(16, 20, 16, 4),
              child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
                Semantics(header: true, child: Text(title, style: TextStyle(fontSize: 17, height: 1.35, fontWeight: FontWeight.w600, color: k.fg))),
                const SizedBox(height: 10),
                if (_refused) ...[
                  if (head != null) UseNote(key: const Key('use-revoke-head'), tone: UseTone.warn, text: head),
                ] else if (unknown)
                  UseNote(key: const Key('use-revoke-unknown'), tone: UseTone.unsure, text: t.useRevokeUnknownHead, detail: owner ? t.useRevokeUnknownOwner : t.useRevokeUnknownAdmin(ownerName))
                else if (prev != null)
                  UseNote(key: const Key('use-revoke-changed'), tone: UseTone.warn, text: t.useRevokeChangedHead)
                else if (head != null)
                  UseNote(key: const Key('use-revoke-head'), tone: UseTone.warn, text: head),
                const SizedBox(height: 10),
                if (prev != null && !_refused)
                  for (final (row, was) in grownRows(prev, _after)) _ChangeCard(title: t.useRevokeOpenedNow(usePlaceName(app, row.place, t)), was: was, now: row.after, why: _why(app, row, t, revives: false))
                else
                  UseAfterCards(grant: _grant, after: _after),
                if (_refused) Text(t.useRevokeRefusedOwner, style: muted),
                if (askOwner) Text(t.useOwnerOnlyHow(ownerName, who, agent), style: muted),
                if (lower != null) Text(lower, style: muted),
                if (!askOwner && !unknown && !_grant.expired) ...[const SizedBox(height: 6), Text(t.useStopsSoon, style: muted)],
                if (_recheckFailed) ...[const SizedBox(height: 8), UseNote(tone: UseTone.warn, text: t.useRecheckFailed)],
              ]),
            ),
          ),
          // 단추는 글이 길어도 늘 보인다.
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 8, 16, 16),
            child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
              if (!_refused && unknown)
                OutlinedButton(key: const Key('use-revoke-recheck'), onPressed: _busy ? null : () => _recheck(who), child: Text(t.useRevokeRecheck, textAlign: TextAlign.center)),
              if (!askOwner)
                FilledButton(
                  key: Key(unknown ? 'use-revoke-blind' : 'use-revoke-do'),
                  style: FilledButton.styleFrom(backgroundColor: k.danger, foregroundColor: k.surface, minimumSize: const Size(0, HarkroomSize.row)),
                  onPressed: _busy || _locked ? null : () => _send(who, _after),
                  child: Text(_busy ? t.useRevoking : unknown ? t.useRevokeBlind : confirm, textAlign: TextAlign.center),
                ),
              TextButton(
                key: const Key('use-revoke-keep'),
                style: TextButton.styleFrom(minimumSize: const Size(0, HarkroomSize.row)),
                onPressed: _busy ? null : () => Navigator.of(context).pop(),
                child: Text(_refused ? t.useClose : t.useKeep),
              ),
            ]),
          ),
        ]),
      ),
    );
  }
}

String _why(AppState app, UseAfterRow r, Strings t, {required bool revives}) => switch (r.whyKind) {
      'none' => t.useWhyNone,
      'group' => (revives ? t.useWhyGroupAgain : t.useWhyGroup)(useGroupName(app, r.whyGroupId, t)),
      'channel_members' => t.useWhyChannelMembers,
      'anyone' => t.useWhyAnyone,
      _ => t.useWhyPerson,
    };

/// 거둔 뒤의 앞날 — 자리마다 카드 하나.
class UseAfterCards extends StatelessWidget {
  const UseAfterCards({super.key, required this.grant, required this.after});

  final UseGrant grant;
  final UseAfter after;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final app = context.app;
    return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
      for (final r in after.rows ?? const <UseAfterRow>[])
        _ChangeCard(
          title: usePlaceName(app, r.place, t),
          was: r.before,
          now: r.after,
          gains: r.gains,
          ended: grant.expired && r.before == null ? grant.level.expiresAt : null,
          why: _why(app, r, t, revives: r.before == null && r.after != null),
        ),
    ]);
  }
}

/// 한 자리의 앞뒤. 늘어나는 줄은 바탕색과 ▲ 를 함께 쓴다 — 색만으로 가르지 않는다.
class _ChangeCard extends StatelessWidget {
  const _ChangeCard({required this.title, required this.was, required this.now, required this.why, this.gains, this.ended});

  final String title;
  final UseLevel? was;
  final UseLevel? now;
  final UseGains? gains;
  final DateTime? ended;
  final String why;

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final k = context.tokens;
    final was = this.was;
    final now = this.now;
    final c = now == null ? null : levelChange(was, now, gains: gains, ended: ended != null);
    final muted = TextStyle(fontSize: HarkroomType.meta, height: 1.4, color: k.fgMuted);
    final plain = TextStyle(fontSize: 13, height: 1.4, color: k.fg);
    final bold = plain.copyWith(fontWeight: FontWeight.w700);
    final arrow = Text('→', style: plain);

    List<Widget> names(UseItems i, {bool plus = false}) => [
          for (final x in i.secrets) x.paused ? t.useChangePaused(t.useItemSecret(x.name)) : t.useItemSecret(x.name),
          ...useItemLabels(UseItems(apis: i.apis, memory: i.memory, mcp: i.mcp), t),
        ].map((x) => Text(plus ? '+ $x' : x, style: plus ? bold : plain)).toList();

    Widget line(String label, UseMark mark, String word, List<Widget> children) => Container(
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
          decoration: BoxDecoration(color: mark == UseMark.up ? k.warningSurface : null, border: Border(top: BorderSide(color: k.border))),
          child: Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
            SizedBox(width: MediaQuery.textScalerOf(context).scale(44), child: Text(label, style: muted)),
            Expanded(
              child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                Wrap(spacing: 6, runSpacing: 4, crossAxisAlignment: WrapCrossAlignment.center, children: children),
                Text(
                  '${switch (mark) { UseMark.up => '▲', UseMark.same => '＝', UseMark.down => '▼' }} $word',
                  style: mark == UseMark.up ? muted.copyWith(color: k.warning, fontWeight: FontWeight.w700) : muted,
                ),
              ]),
            ),
          ]),
        );

    final stage = c?.stage ?? (was == null ? UseMark.same : UseMark.down);
    final had = was?.items.count ?? 0;
    return Container(
      margin: const EdgeInsets.only(bottom: 10),
      clipBehavior: Clip.antiAlias,
      decoration: BoxDecoration(border: Border.all(color: k.border), borderRadius: BorderRadius.circular(HarkroomRadius.row)),
      child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        Padding(padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6), child: Text(title, style: bold)),
        line(t.useChangeStage, stage, switch (stage) { UseMark.up => t.useChangeUp, UseMark.same => t.useChangeSame, UseMark.down => t.useChangeDown },
            [UseStageChip(stage: was?.stage), arrow, UseStageChip(stage: now?.stage)]),
        if (now != null && c != null && !c.still) ...[
          line(
            t.useChangeItems,
            c.items,
            c.itemsOff ? t.useChangeItemsOff : switch (c.items) { UseMark.up => t.useChangeItemsUp, UseMark.same => t.useChangeSame, UseMark.down => t.useChangeItemsDown },
            c.items == UseMark.same
                ? (had > 0 ? names(now.items) : [Text(t.useChangeNone, style: plain)])
                : [
                    if (had == 0) Text(t.useChangeNone, style: plain) else if (c.items == UseMark.up) ...names(was!.items) else Text(t.useChangeCount('$had'), style: plain),
                    arrow,
                    ...names(c.kept),
                    ...names(c.gained, plus: true),
                    if (c.itemsOff) Text(t.useChangeNone, style: bold),
                  ],
          ),
          line(
            t.useChangeExpiry,
            c.expiry,
            c.expiryNew ? t.useChangeExpiryNew : switch (c.expiry) { UseMark.up => t.useChangeExpiryUp, UseMark.same => t.useChangeSame, UseMark.down => t.useChangeExpiryDown },
            c.expiry == UseMark.same
                ? [Text(useUntil(now.expiresAt, t), style: plain)]
                : [
                    Text(was != null ? useUntil(was.expiresAt, t) : ended != null ? t.useChangeEnded(useDayOf(ended!, t)) : '—', style: plain),
                    arrow,
                    Text(useUntil(now.expiresAt, t), style: bold),
                  ],
          ),
        ],
        Container(
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
          decoration: BoxDecoration(border: Border(top: BorderSide(color: k.border))),
          child: Text(c != null && c.still ? t.useChangeNothing : why, style: muted),
        ),
      ]),
    );
  }
}
