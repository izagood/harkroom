/// 승인 카드의 단추를 고르는 값과 그 까닭 문구(데스크톱 `useCardDecision` 과 같다). 줄 카드와 머지 카드가 같이 쓴다.
/// 단추는 안내일 뿐이고 판정은 누를 때 서버가 다시 한다.
library;

import 'dart:async';

import 'package:flutter/material.dart';

import '../api/permission_card.dart';
import '../i18n/i18n.dart';
import '../state/app_state.dart';
import '../ui/tokens.dart';

/// 거절된 뒤 단추가 당겨져 다른 단추가 그 자리에 온다 — 이만큼 잠갔다 푼다.
const refusedLock = Duration(milliseconds: 500);

typedef Refused = ({String text, bool unread, bool named});

/// 이 카드에서 이 사람이 정할 수 있는 범위. [card] 는 소유자·옛 서버면 null 이고 화면은 지금까지 그대로다.
class CardDecisionView {
  const CardDecisionView({this.check, this.card, this.hold});
  final DecideCheck? check;
  final CardDecide? card;

  /// 답이 아직 없다(`loading`·`failed`) — 단추를 짐작해서 보이지 않는다.
  final DecideLoad? hold;

  bool may(String option) => hold == null && (card == null || card!.options.contains(option));
}

String _level(CardDecide c, Strings t) => c.why == 'stage' && c.stage != null ? ' ${t.permDecideLevel(c.stage!)}' : '';
String _ownerDecides(String? owner, Strings t) => owner == null ? t.permDecideByOwnerUnnamed : t.permDecideOwner(owner);

/// 7일 단추를 뺀 자리의 까닭. [left] 는 여기서 허락할 다른 길이 남았나.
(String, String) noWeekParts(CardDecide c, String? owner, bool left, Strings t) {
  final who = owner == null ? t.permDecideOnlyOwnerUnnamed : t.permDecideOnlyOwner(owner);
  return left
      ? (t.permNoWeekHead, t.permDecideNoWeek(who) + _level(c, t))
      : (t.permDecideWeekOnlyHead, t.permDecideWeekOnlyWhy(who) + _level(c, t));
}

/// 아무것도 정할 수 없는 사람에게 — 누가 정하고, 왜 나는 아닌가.
String cannotDecideText(CardDecide c, String? owner, Strings t) =>
    _ownerDecides(owner, t) +
    switch (c.why) {
      'not_asker' => ' ${t.permDecideNotAsker}',
      'asker_unknown' => ' ${t.permDecideAskerUnknown}',
      _ => _level(c, t),
    };

/// 누름이 거절된 뒤의 한 줄. [approvals] 는 이 카드에 실린 허락 선택지(거절 말고)다.
Refused refusedText(CardDecide? before, CardDecide now, String? owner, List<String> approvals, Strings t) {
  Refused line(String why, bool named) => (text: t.permDecideRefused(why), unread: false, named: named);
  final decides = _ownerDecides(owner, t);
  final left = approvals.any(now.options.contains);
  // 이 카드에서 누를 수 있는 것이 그대로면 「바뀌었다」고 하지 않는다 — 다른 까닭으로 거절된 것이다.
  if ([...approvals, 'deny'].every((o) => (before == null || before.options.contains(o)) == now.options.contains(o))) {
    return line(t.permDecideNotAccepted, false);
  }
  if (before != null && before.stage != now.stage && now.why == 'stage') {
    if (now.upTo == 'none') return line('${now.stage == null ? t.permDecideEnded : t.permDecideMoved(now.stage!)}. $decides', true);
    if (now.upTo == 'once' && now.stage != null) {
      return line('${t.permDecideMovedNoWeek(now.stage!)}. ${left ? t.permDecideOnceLeft : decides}', !left);
    }
  }
  return line(t.permDecideChanged, false);
}

typedef _Asked = ({AppState app, String agentId, String channelId, String requestId, CardDecide? card, String? owner, List<String> approvals});

/// 카드 한 장의 화면 상태 — 거절된 까닭, 잠깐 잠금, 앱으로 돌아왔을 때 다시 묻기.
mixin CardDecisionState<T extends StatefulWidget> on State<T> {
  Refused? refused;
  bool decideLocked = false;
  Timer? _unlock;
  _Asked? _asked;
  AppLifecycleListener? _life;

  @override
  void initState() {
    super.initState();
    _life = AppLifecycleListener(onResume: () {
      final a = _asked;
      if (a != null) a.app.refreshDecide(a.agentId, a.channelId, a.requestId);
    });
  }

  @override
  void dispose() {
    _unlock?.cancel();
    _life?.dispose();
    super.dispose();
  }

  /// 그릴 때 부른다. [requestId] 는 열린 카드에만 준다. [approvals] 는 이 카드에 실린 허락 선택지(거절 말고)다.
  CardDecisionView readDecision(AppState app,
      {required String? agentId, required String channelId, required String? requestId, required bool isOwner, required String? owner, required List<String> approvals}) {
    if (agentId == null) {
      _asked = null;
      return const CardDecisionView();
    }
    final check = app.decideCheckFor(agentId, channelId, requestId: requestId);
    // 다시 읽지 못했다고 적은 뒤 새 답이 왔다(앱으로 돌아옴·카드 바뀜) — 단추가 돌아왔으니 그 줄도 지운다.
    if ((refused?.unread ?? false) && app.decideFresh(agentId, channelId, requestId: requestId)) refused = null;
    final card = isOwner ? null : check?.card;
    final load = check != null || isOwner || requestId == null ? null : app.decideLoadFor(agentId, channelId, requestId: requestId);
    _asked = requestId == null || isOwner
        ? null
        : (app: app, agentId: agentId, channelId: channelId, requestId: requestId, card: card, owner: owner, approvals: approvals);
    return CardDecisionView(check: check, card: card, hold: load == DecideLoad.loading || load == DecideLoad.failed ? load : null);
  }

  /// 카드가 바뀌었다 — 열린 카드면 다시 묻는다.
  void cardChanged() {
    final a = _asked;
    if (a != null) scheduleMicrotask(() => unawaited(a.app.recheckDecide(a.agentId, a.channelId, requestId: a.requestId)));
  }

  /// 누름이 `forbidden` 으로 거절됐다 — 다시 읽고 그 답으로 단추와 문구를 같이 바꾼다. 문구를 정했으면 참.
  Future<bool> onForbidden() async {
    final a = _asked;
    if (a == null) return false;
    setState(() => decideLocked = true);
    final next = await a.app.recheckDecide(a.agentId, a.channelId, requestId: a.requestId, doubt: true);
    if (!mounted) return true;
    _unlock?.cancel();
    _unlock = Timer(refusedLock, () {
      if (mounted) setState(() => decideLocked = false);
    });
    final t = context.t;
    final now = next?.card;
    if (now != null) {
      setState(() => refused = refusedText(a.card, now, a.owner, a.approvals, t));
      return true;
    }
    if (next == null && a.card != null) {
      setState(() => refused = (text: t.permDecideRefused(t.permDecideMaybeChanged), unread: true, named: false));
      return true;
    }
    return false;
  }

  Future<void> retryDecide() async {
    final a = _asked;
    if (a == null) return;
    final got = await a.app.recheckDecide(a.agentId, a.channelId, requestId: a.requestId);
    if (got != null && mounted && (refused?.unread ?? false)) setState(() => refused = null);
  }

  /// 정할 수 없는 사람의 한 줄 — 확인하는 중 · 확인하지 못함 · 누가 정하고 왜 나는 아닌가. 새 값이 없으면 null(부르는 쪽이 지금 문구를 쓴다).
  Widget? decideWaiting(CardDecisionView v, String? owner) {
    if (v.hold == null && v.card == null) return null;
    if ((refused?.unread ?? false) || ((refused?.named ?? false) && v.hold == null)) return const SizedBox.shrink();
    final t = context.t;
    final k = context.tokens;
    if (v.hold == DecideLoad.failed) {
      return _line(k, '! ', t.permDecideCheckFailed, const Key('card-decide-failed'), k.fg, action: (t.commonRetry, const Key('card-decide-retry')));
    }
    if (v.hold == DecideLoad.loading) return _line(k, '◌ ', t.permDecideChecking, const Key('card-decide-loading'), k.fgMuted);
    return _line(k, '', cannotDecideText(v.card!, owner, t), const Key('card-decide-owner'), k.fgMuted);
  }

  /// 거절된 까닭 — 사라지는 알림이 아니라 카드 안에 남긴다.
  Widget? refusedLine(CardDecisionView v) {
    final r = refused;
    if (r == null) return null;
    final k = context.tokens;
    return _line(k, '! ', r.text, const Key('card-decide-refused'), k.warning,
        busy: v.hold == DecideLoad.loading,
        action: r.unread ? (v.hold == DecideLoad.loading ? context.t.permDecideChecking : context.t.permDecideRecheck, const Key('card-decide-recheck')) : null);
  }

  Widget _line(HarkroomTokens k, String mark, String text, Key key, Color color, {(String, Key)? action, bool busy = false}) => Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text.rich(
            TextSpan(children: [if (mark.isNotEmpty) TextSpan(text: mark, style: const TextStyle(fontWeight: FontWeight.w600)), TextSpan(text: text)]),
            key: key,
            style: Theme.of(context).textTheme.bodySmall?.copyWith(color: color),
          ),
          if (action != null)
            TextButton(
              key: action.$2,
              style: TextButton.styleFrom(padding: EdgeInsets.zero, minimumSize: const Size(0, 44)),
              onPressed: busy ? null : () => unawaited(retryDecide()),
              child: Text(action.$1),
            ),
        ],
      );
}
