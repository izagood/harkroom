/// 권한 카드(W4 위임장) — 서버가 카드 meta `permissionRequest`(원본) 또는 `permissionMirror`(거울)에 적는 칸을 읽는다.
/// 계약은 shared `permissionCard.ts`. 값은 언제나 서버가 쓴다 — 화면은 읽어 그리기만 한다.
library;

/// 선택지 id(shared `PERMISSION_CARD_OPTION`).
const String permOptApproveMandate = 'approve_mandate';
const String permOptApproveNewMandate = 'approve_new_mandate';
const String permOptApproveOnce = 'approve_once';
/// t1: tool 카드의 [이번 턴만](위임장이 있을 때만 서버가 싣는다).
const String permOptApproveTurn = 'approve_turn';
const String permOptDeny = 'deny';
/// 명령 카드의 [이 명령만 7일 허락] — 명령 카드의 `approve` 는 [이번 한 번]이라 따로 둔다.
const String permOptApproveWeek = 'approve_exact_7d';

/// 7일 단추가 없는 까닭 — 아는 것만.
const permissionNoWeek = ['unread', 'piped', 'not_listed', 'reads_files', 'asker_unknown', 'place_unknown', 'moves_folder'];

String? _noWeek(Object? raw) => permissionNoWeek.contains(raw) ? raw as String : null;

/// 7일 허락이 통하는 저장소와 그 안의 위치(`permissionRequest.place`). 서버가 실을 때만 있다.
class GrantPlace {
  const GrantPlace({required this.repo, required this.path});

  /// `owner/name`. 저장소를 모르면 비고, 그때 [path] 는 절대 경로다.
  final String repo;
  final String path;

  bool get inRepo => repo.isNotEmpty;
  bool get isRepoTop => inRepo && path == '.';

  static GrantPlace? read(Object? raw) {
    if (raw is! Map || raw['repo'] is! String || raw['path'] is! String || (raw['path'] as String).isEmpty) return null;
    return GrantPlace(repo: raw['repo'] as String, path: raw['path'] as String);
  }
}

/// 명령 카드의 7일 칸(`permissionRequest.approval`). 서버가 실을 때만 있다.
class CommandApproval {
  const CommandApproval({required this.week, this.noWeek, this.runsFileCode = false, this.byPrincipal = false, this.filesUnchecked = false, this.someFilesUnchecked = false, this.chartUnchecked = false});
  final bool week;
  final String? noWeek;
  final bool runsFileCode;
  final bool byPrincipal;
  /// 승인이 명령이 읽는 파일의 내용에 묶이지 않는다.
  final bool filesUnchecked;
  /// 그중 내용에 묶인 파일도 있다 — `reads_file` 경고는 묶은 파일이 있을 때만 온다.
  final bool someFilesUnchecked;
  /// 묶이지 않은 것 가운데 helm 차트가 있다.
  final bool chartUnchecked;

  static CommandApproval? read(Map<Object?, Object?> pr) {
    final a = pr['approval'];
    final warnings = pr['warnings'];
    if (pr['kind'] != 'command' || a is! Map) return null;
    return CommandApproval(
      week: a['week'] == true,
      noWeek: _noWeek(a['noWeek']),
      runsFileCode: a['runsFileCode'] == true,
      byPrincipal: a['byPrincipal'] == true,
      filesUnchecked: a['filesUnchecked'] == true,
      someFilesUnchecked: a['filesUnchecked'] == true && warnings is List && warnings.contains('reads_file'),
      chartUnchecked: a['filesUnchecked'] == true && a['chartUnchecked'] == true,
    );
  }
}

/// 머지 카드의 [이 일의 스레드에 더하기] — 카드를 세운 턴의 일이 시작된 스레드의 위임장에 줄을 더한다.
const String permOptApproveWork = 'approve_work';

class PermissionCardMandate {
  const PermissionCardMandate({required this.id, required this.name, this.ownerId, this.startedAt, this.ended = false});
  final String id;

  /// 빈 문자열이면 이름 없는 칩(「🔑 위임장 · 소유자 · 시작일」).
  final String name;
  final String? ownerId;
  final String? startedAt;
  final bool ended;

  static PermissionCardMandate? read(Object? raw) {
    if (raw is! Map || raw['id'] is! String) return null;
    return PermissionCardMandate(
      id: raw['id'] as String,
      name: raw['name'] is String ? raw['name'] as String : '',
      ownerId: raw['ownerId'] as String?,
      startedAt: raw['startedAt'] as String?,
      ended: raw['endedAt'] is String || raw['ended'] == true,
    );
  }
}

class PermissionCardLimits {
  const PermissionCardLimits({this.untilMs, this.uses, this.pr, this.head, this.ciOverride = false, this.turn = false});
  final int? untilMs;
  /// t1: 이 카드 답이 깨우는 턴 하나에서만(「이 턴 끝까지」).
  final bool turn;
  final int? uses;
  final int? pr;
  final String? head;
  final bool ciOverride;

  static PermissionCardLimits read(Object? raw) {
    if (raw is! Map) return const PermissionCardLimits();
    int? n(Object? v) => v is num ? v.toInt() : null;
    return PermissionCardLimits(
      untilMs: n(raw['untilMs']),
      uses: n(raw['uses']),
      pr: n(raw['pr']),
      head: raw['head'] as String?,
      ciOverride: raw['ciOverride'] == true,
      turn: raw['turn'] == true,
    );
  }
}

class PermissionCardLine {
  const PermissionCardLine({required this.cap, required this.scope, required this.limits});
  final String cap;
  final String scope;
  final Map<String, PermissionCardLimits> limits;

  static PermissionCardLine? read(Object? raw) {
    if (raw is! Map || raw['cap'] is! String || raw['scope'] is! String) return null;
    final l = raw['limits'];
    return PermissionCardLine(
      cap: raw['cap'] as String,
      scope: raw['scope'] as String,
      limits: {
        if (l is Map)
          for (final e in l.entries)
            if (e.key is String) e.key as String: PermissionCardLimits.read(e.value),
      },
    );
  }
}

class PermissionCardOnce {
  const PermissionCardOnce({required this.number, required this.headSha, this.reason});
  final int number;
  final String headSha;
  final String? reason;
  bool get ci => reason == 'ci_not_green';

  static PermissionCardOnce? read(Object? raw) {
    if (raw is! Map || raw['number'] is! int || raw['headSha'] is! String) return null;
    return PermissionCardOnce(number: raw['number'] as int, headSha: raw['headSha'] as String, reason: raw['reason'] as String?);
  }
}

/// 카드 하나의 권한 칸. 원본(`permissionRequest`)과 진짜 거울(`permissionMirror`, neutral=false)은 같은 카드를 그린다.
/// 중립 거울은 [neutral] 이고 [rootId] 링크만 있다.
class PermissionCardInfo {
  const PermissionCardInfo({
    required this.kind,
    this.mandate,
    this.line,
    this.once,
    this.status,
    this.ownerId,
    this.agentId,
    this.requestChannelId,
    this.decidedViaChat = false,
    this.ghUserUsed,
    this.mirrorRootId,
    this.neutral = false,
    this.supersededByMessageId,
    this.bodyTargetLine,
    this.warnings = const [],
    this.bodyWarningLine,
    this.grantedWithoutLine = false,
    this.grantExpiresAt,
    this.approval,
    this.hasAsker = false,
    this.askerId,
    this.requestId,
    this.work = false,
    this.workClosed = false,
    this.workEveryone = false,
    this.decidedBy,
    this.lineRevoked = false,
    this.alsoThreads = const [],
    this.place,
    this.toolNoWeek,
  });

  /// 7일 허락이 묶이는 곳. 옛 서버와 위치를 따지지 않는 명령은 null 이다.
  final GrantPlace? place;

  /// 도구 카드에 7일이 없는 까닭(명령 카드는 [CommandApproval.noWeek]).
  final String? toolNoWeek;

  /// 위치가 적힌 도구 카드 — 7일은 위임장이 아니라 이 명령·이 위치의 허락으로 남는다.
  bool get placedTool => kind == 'tool' && place != null;

  /// 도구 카드 가운데 「이번 실행만」으로 부르는 것 — 위치가 적혔거나 7일이 없는 까닭이 실렸다.
  bool get byRunTool => placedTool || (kind == 'tool' && toolNoWeek != null);

  /// 「이번 턴만」이 아니라 「이번 실행만」으로 부르는 카드. 원 카드와 묶음 줄이 이 판정 하나를 쓴다.
  bool get byRun => approval != null || byRunTool;

  final CommandApproval? approval;

  /// 서버가 시킨 사람을 실었는가. 실었는데 [askerId] 가 null 이면 모름이다.
  final bool hasAsker;
  final String? askerId;

  final String? kind;
  final PermissionCardMandate? mandate;
  final PermissionCardLine? line;
  final PermissionCardOnce? once;

  /// 원본의 `status`(pending·granted·approved_once·denied·expired·superseded·obsolete). 거울은 없다 — 답·닫힘은 ask 칸에서 읽는다.
  final String? status;

  /// 정할 수 있는 사람(원본의 `ownerAccountId`, 거울은 위임장 소유자). 모르면 null — 서버가 판정한다.
  final String? ownerId;

  /// 요청한 에이전트(원본만). 누가 정하나(`decide-check`)를 묻는 데 쓴다 — 거울은 null(소유자만 꼴 그대로).
  final String? agentId;

  /// 요청이 선 채널(원본만). 결정권은 이 채널로 묻는다 — 거울·묶음 채널이 아니다.
  final String? requestChannelId;
  final bool decidedViaChat;

  /// 이번 한 번 머지에 실제로 쓴 gh 계정(서버가 알려 줄 때만).
  final String? ghUserUsed;
  final String? mirrorRootId;
  final bool neutral;
  final String? supersededByMessageId;

  /// r5: 본문 속 서버가 쓴 대상 줄(줄 카드만). 줄 상자를 그리는 화면은 본문에서 이 줄 하나만 뺀다.
  final String? bodyTargetLine;

  /// H4: 경고 코드 — 알려진 것만, 위험한 것부터(`permissionWarningOrder`).
  final List<String> warnings;

  /// H4: 본문 속 서버가 쓴 경고 줄(`⚠ …`). 경고를 줄 상자에 그리는 화면은 본문에서 이 줄 하나만 뺀다.
  final String? bodyWarningLine;

  /// S2: 승인됐지만 위임장 줄 없이 7일 허락만 남은 카드(위임장을 못 세워 7일로 다시 한 경우 등). 서버는 카드 선택지로만 답을 적어
  /// `answeredWith` 가 「위임장 만들고 더하기」여도, 이 값이 참이면 결과 머리를 「7일 허락함」으로 그린다. 원본만 안다(거울은 거짓).
  final bool grantedWithoutLine;

  /// 서버가 적은 7일 기한(원본만) — 「{date}까지 허락함」에 쓴다(#1713 designer nit 1).
  final String? grantExpiresAt;

  /// 요청 id(원본만) — 어느 일인지 묻는 데 쓴다.
  final String? requestId;

  /// 머지 판정이 일을 볼 때 선 카드인가(서버 표지 `permissionRequest.work`).
  final bool work;

  /// 그 표지가 「더할 수 있는 일이 없다」인가.
  final bool workClosed;

  /// 더한 허락을 그 일을 맡은 에이전트 모두가 쓰나(더한 뒤에만 적힌다). 더하기 전의 값은 [CardWork.everyone] 이다.
  final bool workEveryone;
  final String? decidedBy;

  /// 이 카드로 더한 줄을 주인이 뺐나.
  final bool lineRevoked;

  /// 같은 요청이 이 카드의 답을 함께 기다리는 다른 스레드들(원본만) — 허락과 거절이 거기까지 미친다.
  final List<String> alsoThreads;

  bool get isMirror => mirrorRootId != null;

  /// 카드에 그릴 경고. 일부 파일만 묶인 카드에서는 「파일을 읽는다」를 뺀다 — 「파일이 바뀌면 다시 묻는다」가 맞지 않다.
  List<String> get shownWarnings =>
      approval?.someFilesUnchecked == true ? [for (final w in warnings) if (w != 'reads_file') w] : warnings;

  /// 거울에서 읽은 원본으로 다시 그린다 — 답·닫힘은 거울의 ask 칸에서 읽으므로 상태는 싣지 않는다.
  /// 이 사람 화면에만 그려지므로 원본을 못 보는 사람에게 새지 않는다. 버튼은 그대로 거울 글로 답한다(`via: mirror`).
  PermissionCardInfo revealedFromRoot(String rootId) => PermissionCardInfo(
        kind: kind, mandate: mandate, line: line, once: once, ownerId: ownerId, agentId: agentId, requestChannelId: requestChannelId,
        mirrorRootId: rootId, bodyTargetLine: bodyTargetLine, warnings: warnings, bodyWarningLine: bodyWarningLine,
        approval: approval, hasAsker: hasAsker, askerId: askerId, place: place, toolNoWeek: toolNoWeek,
      );

  static PermissionCardInfo? read(Map<String, Object?> meta) {
    final pr = meta['permissionRequest'];
    if (pr is Map) {
      final via = pr['decidedVia'];
      final approvedOnce = pr['approvedOnce'];
      final gh = pr['ghUserUsed'] is String
          ? pr['ghUserUsed'] as String
          : (approvedOnce is Map && approvedOnce['ghUser'] is String ? approvedOnce['ghUser'] as String : null);
      return PermissionCardInfo(
        kind: pr['kind'] as String?,
        mandate: PermissionCardMandate.read(pr['mandate']),
        line: PermissionCardLine.read(pr['line']),
        once: PermissionCardOnce.read(pr['once']),
        status: pr['status'] as String?,
        ownerId: pr['ownerAccountId'] as String?,
        agentId: pr['agentId'] is String ? pr['agentId'] as String : null,
        requestChannelId: pr['channelId'] is String ? pr['channelId'] as String : null,
        decidedViaChat: via is Map && via['kind'] == 'chat',
        ghUserUsed: gh,
        supersededByMessageId: pr['supersededByMessageId'] is String ? pr['supersededByMessageId'] as String : null,
        bodyTargetLine: pr['bodyTargetLine'] is String ? pr['bodyTargetLine'] as String : null,
        warnings: orderedPermissionWarnings(pr['warnings']),
        bodyWarningLine: pr['bodyWarningLine'] is String ? pr['bodyWarningLine'] as String : null,
        grantedWithoutLine: pr['status'] == 'granted' && pr['kind'] != 'command' && pr['lineId'] == null && pr['grantExpiresAt'] is String,
        grantExpiresAt: pr['grantExpiresAt'] is String ? pr['grantExpiresAt'] as String : null,
        approval: CommandApproval.read(pr),
        hasAsker: pr.containsKey('askerAccountId') && (pr['askerAccountId'] == null || pr['askerAccountId'] is String),
        askerId: pr['askerAccountId'] is String ? pr['askerAccountId'] as String : null,
        requestId: pr['requestId'] is String ? pr['requestId'] as String : null,
        work: pr['work'] is Map,
        workClosed: pr['work'] is Map && (pr['work'] as Map)['closed'] == true,
        workEveryone: pr['work'] is Map && (pr['work'] as Map)['everyone'] == true,
        decidedBy: pr['decidedBy'] is String ? pr['decidedBy'] as String : null,
        lineRevoked: pr['lineRevokedAt'] is String,
        alsoThreads: [if (pr['alsoThreads'] case final List<Object?> ids) ...ids.whereType<String>()],
        place: GrantPlace.read(pr['place']),
        toolNoWeek: pr['kind'] == 'tool' ? _noWeek(pr['noWeek']) : null,
      );
    }
    final mi = meta['permissionMirror'];
    if (mi is Map && mi['rootId'] is String) {
      if (mi['neutral'] == true) {
        return PermissionCardInfo(kind: null, mirrorRootId: mi['rootId'] as String, neutral: true);
      }
      final mandate = PermissionCardMandate.read(mi['mandate']);
      return PermissionCardInfo(
        kind: mi['kind'] as String?,
        mandate: mandate,
        line: PermissionCardLine.read(mi['line']),
        once: PermissionCardOnce.read(mi['once']),
        // 정할 사람 — 서버가 원본 요청 행에서 채운 칸이 먼저, 없으면(옛 서버) 위임장 칩.
        ownerId: mi['ownerAccountId'] is String ? mi['ownerAccountId'] as String : mandate?.ownerId,
        ghUserUsed: mi['ghUserUsed'] is String ? mi['ghUserUsed'] as String : null,
        mirrorRootId: mi['rootId'] as String,
        bodyTargetLine: mi['bodyTargetLine'] is String ? mi['bodyTargetLine'] as String : null,
        warnings: orderedPermissionWarnings(mi['warnings']),
        bodyWarningLine: mi['bodyWarningLine'] is String ? mi['bodyWarningLine'] as String : null,
        approval: CommandApproval.read(mi),
        hasAsker: mi.containsKey('askerAccountId') && (mi['askerAccountId'] == null || mi['askerAccountId'] is String),
        askerId: mi['askerAccountId'] is String ? mi['askerAccountId'] as String : null,
        place: GrantPlace.read(mi['place']),
        toolNoWeek: mi['kind'] == 'tool' ? _noWeek(mi['noWeek']) : null,
      );
    }
    return null;
  }
}

/// H4(designer 시안 v1): 카드가 경고를 그리는 순서 — 위험한 것부터. shared `TOOL_RULE_WARNING_ORDER` 와 같다.
const permissionWarningOrder = [
  'runs_arbitrary', 'executes_in_workload', 'mutates_remote', 'unclassified', 'reads_file', 'short_prefix', 'uses_github_account',
];

/// 알려진 경고만, 그리는 순서대로.
List<String> orderedPermissionWarnings(Object? raw) {
  if (raw is! List) return const [];
  final seen = raw.whereType<String>().toSet();
  return [for (final w in permissionWarningOrder) if (seen.contains(w)) w];
}

/// `GET /agents/:id/decide-check` 응답(P1) — (에이전트, 채널)마다 같다. 보는 사람마다 다르므로 카드 meta 가 아니라 따로 받는다.
class DecideCheck {
  const DecideCheck({required this.viewerCanDecide, required this.asOwner, this.decideScope, this.ownerAccountId, this.mergeByWork = false, this.card});

  final bool viewerCanDecide;
  final bool asOwner;

  /// `owner`·`list`·`channel`·`community`·`switchOff`. 모르면 null(화면은 소유자만 꼴로 그린다).
  final String? decideScope;
  final String? ownerAccountId;

  /// 머지 판정이 일을 본다 — 표지 없는 옛 머지 카드의 오래 가는 허락은 서버가 거절한다.
  final bool mergeByWork;

  /// 카드 하나를 두고 물었을 때만 온다. 이 칸을 모르는 서버면 null 이고 화면은 이 칸이 생기기 전 그대로다.
  final CardDecide? card;

  static DecideCheck fromJson(Map<String, Object?> j) => DecideCheck(
        viewerCanDecide: j['viewerCanDecide'] == true,
        asOwner: j['asOwner'] == true,
        decideScope: j['decideScope'] is String ? j['decideScope'] as String : null,
        ownerAccountId: j['ownerAccountId'] is String ? j['ownerAccountId'] as String : null,
        mergeByWork: j['mergeByWork'] == true,
        card: CardDecide.read(j['card']),
      );
}

/// 이 카드에서 이 사람이 정할 수 있는 범위(데스크톱 `readDecideCard` 와 같다). 단추는 [options] 만 보고 고르고 나머지는 문구를 고르는 값이다.
class CardDecide {
  const CardDecide({required this.upTo, required this.options, this.why, this.stage});

  /// `none`·`once`·`week`.
  final String upTo;
  final List<String> options;

  /// 더 넓게 정할 수 없는 까닭 — `stage`·`not_asker`·`asker_unknown`.
  final String? why;

  /// 묻는 본인의 단계. 허용이 없으면 null.
  final int? stage;

  static CardDecide? read(Object? raw) {
    if (raw is! Map || raw['options'] is! List) return null;
    final upTo = raw['upTo'];
    if (upTo != 'none' && upTo != 'once' && upTo != 'week') return null;
    final why = raw['why'];
    final stage = raw['stage'];
    return CardDecide(
      upTo: upTo as String,
      options: upTo == 'none' ? const [] : [for (final o in raw['options'] as List) if (o is String) o],
      why: why == 'stage' || why == 'not_asker' || why == 'asker_unknown' ? why as String : null,
      stage: stage == 1 || stage == 2 || stage == 3 ? stage as int : null,
    );
  }
}

/// `none` 은 물을 것이 없거나 서버에 이 길이 없는 것(404)이다.
enum DecideLoad { none, loading, failed, ready }

/// `GET /agents/:id/permission-requests/:requestId/work` 응답 — 이 카드가 어느 일에 더하는지, 이 사람이 더할 수 있는지.
/// [visible] 이 거짓이면 그 일의 자리를 볼 수 없는 사람이다(이름·링크·버튼 없음). [why] 는 더할 수 없는 까닭
/// (`closed`·`not_requester`·`not_pending`·`cannot_decide`)이다. 판정은 누를 때 서버가 다시 한다.
class CardWork {
  const CardWork({required this.visible, required this.canAdd, this.everyone = false, this.canRevoke = false, this.why, this.name, this.answer, this.messageId});

  final bool visible;
  final bool canAdd;

  /// 더하면 그 일을 맡은 에이전트 모두가 쓰나. 거짓이면 청한 에이전트만이다.
  final bool everyone;

  /// 이 카드로 더한 허락을 이 사람이 뺄 수 있나(위임장 주인). 모바일에는 빼는 버튼이 없어 데스크톱으로 안내한다.
  final bool canRevoke;
  final String? why;
  final String? name;

  /// 카드에 답해 선 일이면 고른 선택지나 직접 쓴 글. 글로 시킨 일이면 null 이다.
  final String? answer;
  final String? messageId;

  static CardWork fromJson(Map<String, Object?> j) => CardWork(
        visible: j['visible'] == true,
        canAdd: j['canAdd'] == true,
        everyone: j['everyone'] == true,
        canRevoke: j['canRevoke'] == true,
        why: j['why'] is String ? j['why'] as String : null,
        name: j['name'] is String ? j['name'] as String : null,
        answer: j['answer'] is String ? j['answer'] as String : null,
        messageId: j['messageId'] is String ? j['messageId'] as String : null,
      );
}
